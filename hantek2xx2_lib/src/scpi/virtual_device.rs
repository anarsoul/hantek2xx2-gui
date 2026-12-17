//! A device made in the program that speaks SCPI as hantek2xx2-fw does:
//! what is written to it are lines, what is read from it the replies. For
//! trying what is built on [`super::Scpi`] without a device, and for tests.
//!
//! The commands, what each takes and refuses, the errors and the form of
//! the replies are those of `src/scpi.rs` of the firmware, command by
//! command; where `docs/scpi.md` says something else, the code was
//! followed. Keep it in step with the firmware.
//!
//! What it is not: the screen, and most of the keys. `SYST:KEY` takes the
//! names of all, and does what there is a command for: `Run/Stop`, `Auto`,
//! `Scope`, `DMM` and `AWG`, and `Channel`, which chooses the channel of
//! the cursors. `DISP:DATA?` gives a picture of the right size with a grid
//! on it, without the cursors that `CURS:...` sets. Nothing is saved, and the debug console says nothing with
//! `SYST:LOG ON`.
//!
//! It runs only when it is written to or read from: it has no thread. What
//! the firmware takes its time for, this takes the same time for, unless
//! [`VirtualScpi::set_quick`] says otherwise: a reply that is not due yet
//! is not there to be read.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use super::syntax::*;
use super::virtual_fft::{self as fft, Axis, Window};
use super::virtual_measure::{Measured, measure};
use super::virtual_reduce::{Mode, Reduction};
use super::virtual_scope::{
    Capture, Coupling, DEPTH, Generator, Input, LEVEL_LIMIT, MIDDLE, Output, POSITION_LIMIT,
    PROBES, Parameter, RateLimit, SCALE_MV, SCALES, Scope, Settings, Slope, State, Sweep,
    TEST_PARAMETERS, VERTICAL_LIMIT, View, Wave, timebase,
};
use crate::models::VirtualSignal;

/// What `*IDN?` says of the firmware.
const FIRMWARE_VERSION: &str = "0.1.0";
/// What `SYST:CAP?` has after `DATA`.
const MORE: &str = ",CODES=25,TIMEBASE=5e-9..500,\
    VDIV=0.01;0.02;0.05;0.1;0.2;0.5;1;2;5;10,PROBE=1;10;100;1000,\
    COUP=DC;AC;GND,BWL=20M,SLOPE=POS;NEG;RFAL,\
    ROLL=MODE;0.1,REM=1,TRIGREC=FIXED";
const SERIAL: &str = "VIRTUAL000000000-70";
/// The longest `SYST:KEY` holds a key, in ms.
const KEY_HOLD_MS: i64 = 10_000;
/// What SCPI has for a reading that is more than the range holds.
const OVERLOAD: &str = "9.9e+37";
/// The multimeter chip sends about three readings a second.
const FRAME_PERIOD: Duration = Duration::from_millis(333);
/// How long `READ?` waits for a new reading.
const READ_WAIT: Duration = Duration::from_secs(2);
/// What the firmware takes its time for.
const FUNCTION_TIME: Duration = Duration::from_millis(500);
const AUTO_SET_TIME: Duration = Duration::from_millis(1500);
/// The zero calibration: a pass of one channel alone, with the halves of
/// the ADC measured at each sample rate, and one of both channels. With
/// one channel on, one of each, 26 s on a 2C72; how the 26 s divide
/// between the two is a guess.
const ZERO_ALONE_TIME: Duration = Duration::from_secs(19);
const ZERO_BOTH_TIME: Duration = Duration::from_secs(7);
/// The sample rates that the halves of the ADC are measured at.
const RATES: usize = RateLimit::ALL.len();
const SCREEN_TIME: Duration = Duration::from_secs(1);
/// The screen: pixels, and the header of the BMP file it is sent as.
const SCREEN: (u32, u32) = (320, 240);
const BMP_HEADER: usize = 66;
/// How long a read waits for a reply before it gives up, as a serial port
/// does.
const READ_TIMEOUT: Duration = Duration::from_millis(50);
/// How long `WAV:FRAM?`, `WAV:ENV?` and a query after `WAV:SNAP` wait for
/// another capture, besides the time one takes, and how often they look
/// for it.
const FRESH_PATIENCE: Duration = Duration::from_secs(1);
const FRESH_PERIOD: Duration = Duration::from_millis(2);
/// What `WAV:POIN` takes besides 0, and `WAV:ENV?`, and what `WAV:ENV?`
/// has without a number.
const POINTS: std::ops::RangeInclusive<i64> = 100..=524_288;
const ENVELOPE_POINTS: usize = 1500;
/// How often `*OPC?` and `*WAI` look whether the single sweep is over
/// while it has no trigger.
const WAIT_PERIOD: Duration = Duration::from_millis(5);
/// The keys, by the names on the front panel.
const KEYS: [&str; 19] = [
    "F4", "F3", "F2", "F1", "Menu", "AWG", "DMM", "Scope", "Enter", "Up", "Left", "Multi", "Auto",
    "Right", "Down", "Trig", "Run/Stop", "Time", "Channel",
];
/// The times of the persistence in ms: off, a time, or for good.
const PERSISTENCE: [Option<Option<i64>>; 4] =
    [None, Some(Some(1000)), Some(Some(5000)), Some(None)];

/// What the keys of the scope act on, as far as that matters here.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Channel,
    /// The cursors and the measurements, after `Multi`.
    Measure,
    /// The time base or the trigger.
    Other,
}

/// What the cursors can be, as `CURS:MODE` takes it: off, those of the
/// time, those of the voltage, or all.
const CURSOR_MODES: [&str; 4] = ["OFF", "TIME", "VOLTage", "BOTH"];

/// The cursors. They are kept as places on the screen, 25 to a division,
/// as the trigger level is.
#[derive(Clone, Copy)]
struct Cursors {
    /// Which of `CURSOR_MODES`.
    mode: usize,
    /// A and B of the time: columns right of the middle.
    x: [i16; 2],
    /// A and B of the voltage: counts above the middle.
    y: [i16; 2],
}

impl Cursors {
    const START: Self = Self {
        mode: 0,
        x: [-50, 50],
        y: [50, -50],
    };
    /// The screen: 300 columns and 200 rows.
    const COLUMNS: std::ops::RangeInclusive<i64> = -150..=149;
    const ROWS: std::ops::RangeInclusive<i64> = -99..=100;

    /// The times of A and B after the trigger in ps.
    fn times(&self, settings: &Settings) -> [i64; 2] {
        let division = timebase::per_division(settings.timebase) as i64;
        self.x
            .map(|x| (i64::from(x) - i64::from(settings.position)) * division * 1000 / 25)
    }

    /// The column nearest to a time in ps, if it is on the screen.
    fn column(ps: i64, settings: &Settings) -> Result<i16, i16> {
        let division = timebase::per_division(settings.timebase) as i64;
        let columns = div_round(ps.checked_mul(25).ok_or(OUT_OF_RANGE)?, division * 1000);
        Self::place(columns, i64::from(settings.position), Self::COLUMNS)
    }

    /// The voltages of A and B in uV, of a channel at the tip of its
    /// probe.
    fn voltages(&self, input: &Input) -> [i64; 2] {
        self.y.map(|y| {
            (i64::from(y) - i64::from(input.position)) * i64::from(input.division_mv()) * 1000 / 25
        })
    }

    /// The count nearest to a voltage in uV, if it is on the screen.
    fn row(uv: i64, input: &Input) -> Result<i16, i16> {
        let counts = div_round(
            uv.checked_mul(25).ok_or(OUT_OF_RANGE)?,
            i64::from(input.division_mv()) * 1000,
        );
        Self::place(counts, i64::from(input.position), Self::ROWS)
    }

    /// With the spectrum: the frequencies of A and B in mHz, those of
    /// the left edge of their columns.
    fn frequencies(&self, axis: &Axis) -> [i64; 2] {
        self.x
            .map(|x| axis.mhz((i64::from(x) - Self::COLUMNS.start()) as u32) as i64)
    }

    /// The column that a frequency in mHz is in, if it is on the screen.
    fn frequency_column(mhz: i64, axis: &Axis) -> Result<i16, i16> {
        let column = u64::try_from(mhz)
            .ok()
            .and_then(|mhz| axis.column(mhz))
            .ok_or(OUT_OF_RANGE)?;
        Ok((i64::from(column) + Self::COLUMNS.start()) as i16)
    }

    /// And their levels in hundredths of a dBV: `top` that of the top of
    /// the grid, `count` the hundredths of a dB of a row.
    fn levels(&self, (top, count): (i32, i32)) -> [i64; 2] {
        let top_row = *Self::ROWS.end();
        self.y
            .map(|y| i64::from(top) - i64::from(count) * (top_row - i64::from(y)))
    }

    /// The row nearest to a level in hundredths of a dBV, if it is on the
    /// screen.
    fn level_row(cdb: i64, (top, count): (i32, i32)) -> Result<i16, i16> {
        let below = div_round(i64::from(top) - cdb, i64::from(count));
        Self::place(-below, *Self::ROWS.end(), Self::ROWS)
    }

    fn place(steps: i64, from: i64, on: std::ops::RangeInclusive<i64>) -> Result<i16, i16> {
        let place = steps.checked_add(from).ok_or(OUT_OF_RANGE)?;
        if !on.contains(&place) {
            return Err(OUT_OF_RANGE);
        }
        Ok(place as i16)
    }
}

/// What was measured of a channel, and what a count and a sample of it
/// are.
struct Measurement {
    of: Measured,
    /// The count that is 0 V.
    zero: i32,
    division_mv: i32,
    sample_ps: u64,
}

impl Measurement {
    fn or_nan(number: Option<Sci>) -> String {
        number.map_or("NAN".to_string(), |number| number.to_string())
    }

    /// A difference of tenths of a count in V: 25 counts to a division, so
    /// a tenth is 4 uV for every mV/div.
    fn volts(&self, tenths: i32) -> String {
        Sci(i64::from(tenths) * i64::from(self.division_mv) * 4, -6).to_string()
    }

    /// A level in tenths of a count, in V from 0 V.
    fn level(&self, tenths: i32) -> String {
        self.volts(tenths - 10 * self.zero)
    }

    fn min(&self) -> i32 {
        10 * i32::from(self.of.min)
    }

    fn max(&self) -> i32 {
        10 * i32::from(self.of.max)
    }

    /// Hundredths of a sample in ps.
    fn ps(&self, samples: u32) -> u64 {
        u64::from(samples) * self.sample_ps / 100
    }

    /// Hundredths of a sample in s.
    fn time(&self, samples: Option<u32>) -> String {
        Self::or_nan(samples.map(|s| Sci(self.ps(s) as i64, -12)))
    }

    /// In Hz.
    fn frequency(&self) -> String {
        let ps = self.of.period.map(|s| self.ps(s)).filter(|&ps| ps > 0);
        Self::or_nan(ps.map(|ps| Sci((1_000_000_000_000_000_000 / ps) as i64, -6)))
    }

    /// The duty cycle in percent.
    fn duty(&self) -> String {
        Self::or_nan(self.of.duty.map(|d| Sci(i64::from(d), -1)))
    }

    /// As `WAV:MEAS?` tells it, which is as OpenOSC does: frequency, peak
    /// to peak, RMS, period, mean, minimum, maximum, RMS without the mean,
    /// duty cycle, rising edges, a field kept free, the counter, amplitude,
    /// top and base, which the firmware does not measure, whether a sample
    /// is at the end of the range, and where the frequency is from.
    fn all(&self) -> String {
        [
            self.frequency(),
            self.volts(self.max() - self.min()),
            self.volts(self.of.rms as i32),
            self.time(self.of.period),
            self.level(self.of.mean),
            self.level(self.min()),
            self.level(self.max()),
            self.volts(self.of.ac_rms as i32),
            self.duty(),
            self.of.edges.to_string(),
            "NAN,NAN,NAN,NAN,NAN".to_string(),
            u8::from(self.of.clipped).to_string(),
            if self.of.period.is_some() {
                "EDGE"
            } else {
                "NONE"
            }
            .to_string(),
        ]
        .join(",")
    }

    /// An item of `MEAS:ITEM?`, as a Rigol DS1000Z names them.
    fn item(&self, name: &str) -> Option<String> {
        let is = |item: &str| keyword(item, name).is_some();
        Some(if is("VMAX") {
            self.level(self.max())
        } else if is("VMIN") {
            self.level(self.min())
        } else if is("VPP") {
            self.volts(self.max() - self.min())
        } else if is("VAVG") {
            self.level(self.of.mean)
        } else if is("VRMS") {
            self.volts(self.of.rms as i32)
        } else if is("FREQuency") {
            self.frequency()
        } else if is("PERiod") {
            self.time(self.of.period)
        } else if is("RTIMe") {
            self.time(self.of.rise)
        } else if is("FTIMe") {
            self.time(self.of.fall)
        } else if is("PDUTy") {
            self.duty()
        } else {
            return None;
        })
    }
}

/// The functions of the multimeter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Function {
    DcV,
    AcV,
    DcMv,
    Resistance,
    Continuity,
    Diode,
    Capacitance,
    DcA,
    AcA,
    DcMa,
    AcMa,
}

impl Function {
    /// As `FUNC?` names it: the header of its `CONF` command, in the
    /// short form.
    fn name(self) -> &'static str {
        match self {
            Self::DcV => "VOLT:DC",
            Self::AcV => "VOLT:AC",
            Self::DcMv => "MVOL:DC",
            Self::Resistance => "RES",
            Self::Continuity => "CONT",
            Self::Diode => "DIOD",
            Self::Capacitance => "CAP",
            Self::DcA => "CURR:DC",
            Self::AcA => "CURR:AC",
            Self::DcMa => "MCUR:DC",
            Self::AcMa => "MCUR:AC",
        }
    }

    /// The number OpenOSC has for it, in `SYST:DMM:RES?`.
    fn number(self) -> u8 {
        match self {
            Self::DcV => 0,
            Self::AcV => 1,
            Self::Resistance => 2,
            Self::Continuity => 3,
            Self::Diode => 4,
            Self::Capacitance => 5,
            Self::DcA => 6,
            Self::AcA => 7,
            Self::DcMv => 8,
            Self::DcMa => 10,
            Self::AcMa => 11,
        }
    }

    /// The unit of the reading, as `SYST:DMM:READ?` names it.
    fn unit(self) -> &'static str {
        match self {
            Self::DcV | Self::AcV | Self::DcMv | Self::Diode => "V",
            Self::Resistance | Self::Continuity => "Ohm",
            Self::Capacitance => "F",
            Self::DcA | Self::AcA | Self::DcMa | Self::AcMa => "A",
        }
    }

    /// What the virtual multimeter shows in this function, always the
    /// same.
    fn display(self) -> Shown {
        const VOLT: (usize, u8) = (12, 2);
        const AMPERE: (usize, u8) = (12, 3);
        const OHM: (usize, u8) = (11, 2);
        const FARAD: (usize, u8) = (11, 3);
        const AC: Option<(usize, u8)> = Some((0, 3));
        const DC: Option<(usize, u8)> = Some((0, 2));
        let shown = |digits, decimals, prefix, unit, current| Shown {
            digits,
            decimals,
            prefix,
            unit,
            current,
        };
        match self {
            Self::DcV => shown(Some(3300), 3, 0, VOLT, DC),
            Self::AcV => shown(Some(707), 3, 0, VOLT, AC),
            Self::DcMv => shown(Some(1250), 1, -3, VOLT, DC),
            Self::Resistance => shown(Some(1000), 3, 3, OHM, None),
            Self::Continuity => shown(None, 1, 0, OHM, None),
            Self::Diode => shown(None, 3, 0, VOLT, None),
            Self::Capacitance => shown(Some(4700), 2, -9, FARAD, None),
            Self::DcA => shown(Some(125), 3, 0, AMPERE, DC),
            Self::AcA => shown(Some(250), 3, 0, AMPERE, AC),
            Self::DcMa => shown(Some(1250), 2, -3, AMPERE, DC),
            Self::AcMa => shown(Some(2500), 2, -3, AMPERE, AC),
        }
    }

    /// The reading as a whole number of a power of ten of the unit
    /// without a prefix; `None` if it is more than the range holds.
    fn value(self) -> Option<(i32, i32)> {
        let shown = self.display();
        Some((
            i32::from(shown.digits?),
            i32::from(shown.prefix) - i32::from(shown.decimals),
        ))
    }
}

/// What the display of the multimeter shows.
struct Shown {
    /// The four digits as a number; `None` for `0L`, with nothing
    /// between the leads.
    digits: Option<u16>,
    /// How many of the digits are behind the decimal point.
    decimals: u8,
    /// The power of ten of the prefix of the unit.
    prefix: i8,
    /// Where the unit, and AC or DC if there is one, are in the frame of
    /// the chip: byte and bit.
    unit: (usize, u8),
    current: Option<(usize, u8)>,
}

/// The segments of the digits 0 to 9 and of `L` in a frame of the chip.
const SEGMENTS: [u8; 10] = [0xd7, 0x50, 0xb5, 0xf1, 0x72, 0xe3, 0xe7, 0x51, 0xf7, 0xf3];
const SEGMENTS_L: u8 = 0x86;

struct Meter {
    on: bool,
    function: Function,
    /// From when the chip sends readings of the function.
    since: Instant,
    /// While the reading is held: the frames there were when that began.
    hold: Option<u32>,
    /// Frames that came while a reading was held, before this hold.
    skipped: u32,
    /// Readings from before the function was set.
    before: u32,
    /// Readings of the function that are not in the statistics.
    uncounted: u32,
    /// The relative mode: readings are the difference to the one there
    /// was when it was turned on. That one never changes here, so the
    /// difference is 0.
    relative: bool,
    /// The readings there were when the relative mode was changed last, and
    /// whether the last of them is a difference: it stays as it is until
    /// the next one comes. Seen on a device.
    changed: (u32, bool),
}

impl Meter {
    /// Frames since the function was set.
    fn frames(&self, now: Instant) -> u32 {
        if !self.on {
            return 0;
        }
        let elapsed = now.saturating_duration_since(self.since);
        (elapsed.as_millis() / FRAME_PERIOD.as_millis()) as u32
    }

    /// Frames that were taken for the reading since the function was set:
    /// all but those that came during a hold.
    fn taken(&self, now: Instant) -> u32 {
        let frames = self.hold.unwrap_or_else(|| self.frames(now));
        frames.saturating_sub(self.skipped)
    }

    /// The number of the last reading, of all since the device is on.
    fn sequence(&self, now: Instant) -> u32 {
        self.before.wrapping_add(self.taken(now))
    }

    /// Readings in the statistics: none of those over the range.
    fn counted(&self, now: Instant) -> u32 {
        match self.reading(now) {
            Some(Some(_)) => self.taken(now).saturating_sub(self.uncounted),
            _ => 0,
        }
    }

    /// Holds the reading, or releases it.
    fn set_hold(&mut self, now: Instant, hold: bool) {
        match (self.hold, hold) {
            (None, true) => self.hold = Some(self.frames(now)),
            (Some(frames), false) => {
                self.skipped += self.frames(now).saturating_sub(frames);
                self.hold = None;
            }
            _ => {}
        }
    }

    /// Drops the reading, and with it the hold, the relative mode and the
    /// statistics.
    fn forget(&mut self, now: Instant) {
        self.before = self.sequence(now);
        self.since = now;
        self.hold = None;
        self.relative = false;
        self.changed = (0, false);
        self.skipped = 0;
        self.uncounted = 0;
    }

    /// Whether the last reading is a difference.
    fn is_difference(&self, now: Instant) -> bool {
        let (before, was) = self.changed;
        if self.taken(now) > before {
            self.relative
        } else {
            was
        }
    }

    /// Turns the relative mode on or off, which starts the statistics anew.
    fn set_relative(&mut self, now: Instant, relative: bool) {
        // The readings before and after are not to be compared.
        if self.relative != relative {
            self.changed = (self.taken(now), self.is_difference(now));
            self.relative = relative;
            self.uncounted = self.taken(now);
        }
    }

    /// The reading as it is shown, if there is one: `None` inside for
    /// more than the range holds.
    fn reading(&self, now: Instant) -> Option<Option<(i32, i32)>> {
        (self.taken(now) > 0).then(|| {
            let (value, exponent) = self.function.value()?;
            Some((if self.is_difference(now) { 0 } else { value }, exponent))
        })
    }

    /// The frame of the chip: 14 bytes, the number of each in its high
    /// nibble, the segments of the display in the low ones.
    fn frame(&self) -> [u8; 14] {
        let Shown {
            digits,
            decimals,
            prefix,
            unit,
            current,
        } = self.function.display();
        let mut frame = [0u8; 14];
        for (n, byte) in frame.iter_mut().enumerate() {
            *byte = (n as u8 + 1) << 4;
        }
        let mut set = |(byte, bit): (usize, u8)| frame[byte] |= 1 << bit;
        // The chip chooses the range.
        set((0, 1));
        if let Some(current) = current {
            set(current);
        }
        set(unit);
        match prefix {
            -9 => set((9, 2)),
            -6 => set((9, 3)),
            -3 => set((10, 3)),
            3 => set((9, 1)),
            6 => set((10, 1)),
            _ => {}
        }
        match self.function {
            Function::Diode => set((9, 0)),
            Function::Continuity => set((10, 0)),
            _ => {}
        }
        // `0L` with the digits before and after it blank, or the number
        // with its leading zeros.
        let segments: [u8; 4] = match digits {
            None => [0, SEGMENTS[0], SEGMENTS_L, 0],
            Some(digits) => {
                [1000, 100, 10, 1].map(|place| SEGMENTS[usize::from(digits / place % 10)])
            }
        };
        for (n, segments) in segments.into_iter().enumerate() {
            frame[1 + 2 * n] |= segments & 7;
            frame[2 + 2 * n] |= segments >> 4;
            // The point is before the digit that has it.
            if n != 0 && 4 - n == usize::from(decimals) {
                frame[1 + 2 * n] |= 8;
            }
        }
        frame
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cmd {
    Idn,
    Rst,
    Cls,
    Esr,
    Ese,
    Stb,
    Opc,
    Wai,
    Error,
    Log,
    Run,
    Stop,
    Single,
    TriggerState,
    Display,
    Coupling,
    Scale,
    Offset,
    Probe,
    Limit,
    TriggerForce,
    Shown,
    Result,
    Capabilities,
    RemoteMode,
    TimeScale,
    TimeOffset,
    SampleRate,
    Depth,
    RateLimit,
    /// One channel alone sampled by both halves of the ADC.
    Interleave,
    FrequencyScale,
    FftWindow,
    FftAverage,
    FftReference,
    FftScale,
    MaxRate,
    RawData,
    Roll,
    TimeMode,
    Sweep,
    Source,
    Slope,
    Level,
    WaveSource,
    WaveMode,
    WaveFormat,
    WaveStart,
    WaveStop,
    WavePoints,
    WavePointsMode,
    Envelope,
    /// The spectrum that is shown.
    Spectrum,
    TriggerPosition,
    Preamble,
    Data,
    Frame,
    Sequence,
    Snap,
    WaveMeasure,
    Item,
    Frequency,
    Key,
    Screen,
    Brightness,
    Beeper,
    Zero,
    ZeroClear,
    ZeroInterleave,
    AutoScale,
    Storage,
    Stack,
    Persistence,
    CursorMode,
    /// The time of cursor A, 0, or B, 1.
    CursorX(usize),
    /// Its voltage.
    CursorY(usize),
    CursorDeltaX,
    CursorDeltaY,
    CursorSource,
    Mode,
    Configure(Function),
    Function,
    Measure,
    Read,
    Packet,
    Hold,
    Relative,
    Statistics,
    StatisticsReset,
    Wave,
    Generator(Parameter),
    Output,
    Present,
    Force,
}

/// The headers, in the order of the firmware: the first that fits is
/// taken. The capitals are the short form; `#` is where the number of a
/// channel goes.
const COMMANDS: [(&str, Cmd); 126] = [
    ("*IDN", Cmd::Idn),
    ("*RST", Cmd::Rst),
    ("*CLS", Cmd::Cls),
    ("*ESR", Cmd::Esr),
    ("*ESE", Cmd::Ese),
    ("*STB", Cmd::Stb),
    ("*OPC", Cmd::Opc),
    ("*WAI", Cmd::Wai),
    ("SYSTem:ERRor", Cmd::Error),
    ("SYSTem:ERRor:NEXT", Cmd::Error),
    ("SYSTem:LOG", Cmd::Log),
    ("RUN", Cmd::Run),
    ("STOP", Cmd::Stop),
    ("SINGle", Cmd::Single),
    ("TRIGger:STATus", Cmd::TriggerState),
    ("CHANnel#:DISPlay", Cmd::Display),
    ("CHANnel#:COUPling", Cmd::Coupling),
    ("CHANnel#:SCALe", Cmd::Scale),
    ("CHANnel#:OFFSet", Cmd::Offset),
    ("CHANnel#:PROBe", Cmd::Probe),
    ("CHANnel#:BWLimit", Cmd::Limit),
    ("TFORce", Cmd::TriggerForce),
    ("TRIGger:FORCe", Cmd::TriggerForce),
    ("SYSTem:DMM:READing", Cmd::Shown),
    ("SYSTem:DMM:RESult", Cmd::Result),
    ("SYSTem:CAPabilities", Cmd::Capabilities),
    ("SYSTem:REMote", Cmd::RemoteMode),
    ("TIMebase:SCALe", Cmd::TimeScale),
    ("TIMebase:MAIN:SCALe", Cmd::TimeScale),
    ("TIMebase:OFFSet", Cmd::TimeOffset),
    ("TIMebase:MAIN:OFFSet", Cmd::TimeOffset),
    ("TRIGger:POSition", Cmd::TriggerPosition),
    ("ACQuire:SRATe", Cmd::SampleRate),
    ("ACQuire:SRATe:LIMit", Cmd::RateLimit),
    ("ACQuire:INTerleave", Cmd::Interleave),
    ("ACQuire:SRATe:MAXimum", Cmd::MaxRate),
    ("ACQuire:MDEPth", Cmd::Depth),
    ("ACQuire:ROLL", Cmd::Roll),
    ("TIMebase:MODE", Cmd::TimeMode),
    ("TRIGger:SWEep", Cmd::Sweep),
    ("TRIGger:EDGE:SOURce", Cmd::Source),
    ("TRIGger:EDGE:SLOPe", Cmd::Slope),
    ("TRIGger:EDGE:LEVel", Cmd::Level),
    ("WAVeform:SOURce", Cmd::WaveSource),
    ("WAVeform:MODE", Cmd::WaveMode),
    ("WAVeform:FORMat", Cmd::WaveFormat),
    ("WAVeform:STARt", Cmd::WaveStart),
    ("WAVeform:STOP", Cmd::WaveStop),
    ("WAVeform:POINts", Cmd::WavePoints),
    ("WAVeform:POINts:MODE", Cmd::WavePointsMode),
    ("WAVeform:PREamble", Cmd::Preamble),
    ("WAVeform:DATA", Cmd::Data),
    ("WAVeform:RAW", Cmd::RawData),
    ("WAVeform:FRAMe", Cmd::Frame),
    ("WAVeform:ENVelope", Cmd::Envelope),
    ("WAVeform:SPECtrum", Cmd::Spectrum),
    ("WAVeform:SEQuence", Cmd::Sequence),
    ("WAVeform:SNAPshot", Cmd::Snap),
    ("WAVeform:MEASure", Cmd::WaveMeasure),
    ("MEASure:ITEM", Cmd::Item),
    ("MEASurement:ITEM", Cmd::Item),
    ("SOURce:FREQuency", Cmd::Frequency),
    ("SOURce1:FREQuency", Cmd::Frequency),
    ("FREQuency", Cmd::Frequency),
    ("SYSTem:ERRor:ALL", Cmd::Error),
    ("SYSTem:KEY", Cmd::Key),
    ("DISPlay:DATA", Cmd::Screen),
    ("DISPlay:BRIGhtness", Cmd::Brightness),
    ("DISPlay:PERSistence", Cmd::Persistence),
    ("DISPlay:FFT:FREQuency", Cmd::FrequencyScale),
    ("DISPlay:FFT:WINDow", Cmd::FftWindow),
    ("DISPlay:FFT:AVERage", Cmd::FftAverage),
    ("DISPlay:FFT:REFerence", Cmd::FftReference),
    ("DISPlay:FFT:SCALe", Cmd::FftScale),
    ("CURSor:MODE", Cmd::CursorMode),
    ("CURSor:XA", Cmd::CursorX(0)),
    ("CURSor:XB", Cmd::CursorX(1)),
    ("CURSor:YA", Cmd::CursorY(0)),
    ("CURSor:YB", Cmd::CursorY(1)),
    ("CURSor:XDELta", Cmd::CursorDeltaX),
    ("CURSor:YDELta", Cmd::CursorDeltaY),
    ("CURSor:SOURce", Cmd::CursorSource),
    ("SYSTem:BEEPer:STATe", Cmd::Beeper),
    ("SYSTem:BEEPer", Cmd::Beeper),
    ("CALibrate:ZERO", Cmd::Zero),
    ("SYSTem:STORage", Cmd::Storage),
    ("SYSTem:STACk", Cmd::Stack),
    ("CALibrate:ZERO:CLEar", Cmd::ZeroClear),
    ("CALibrate:ZERO:INTerleave", Cmd::ZeroInterleave),
    ("AUToscale", Cmd::AutoScale),
    ("SYSTem:MODE", Cmd::Mode),
    ("CONFigure:VOLTage:DC", Cmd::Configure(Function::DcV)),
    ("CONFigure:VOLTage:AC", Cmd::Configure(Function::AcV)),
    ("CONFigure:MVOLtage:DC", Cmd::Configure(Function::DcMv)),
    ("CONFigure:MVOLtage", Cmd::Configure(Function::DcMv)),
    ("CONFigure:RESistance", Cmd::Configure(Function::Resistance)),
    ("CONFigure:CONTinuity", Cmd::Configure(Function::Continuity)),
    ("CONFigure:DIODe", Cmd::Configure(Function::Diode)),
    (
        "CONFigure:CAPacitance",
        Cmd::Configure(Function::Capacitance),
    ),
    ("CONFigure:CURRent:DC", Cmd::Configure(Function::DcA)),
    ("CONFigure:CURRent:AC", Cmd::Configure(Function::AcA)),
    ("CONFigure:MCURrent:DC", Cmd::Configure(Function::DcMa)),
    ("CONFigure:MCURrent:AC", Cmd::Configure(Function::AcMa)),
    ("FUNCtion", Cmd::Function),
    ("MEASure", Cmd::Measure),
    ("FETCh", Cmd::Measure),
    ("READ", Cmd::Read),
    ("SYSTem:DMM:PACKet", Cmd::Packet),
    ("SYSTem:DMM:HOLD", Cmd::Hold),
    ("SYSTem:DMM:RELative", Cmd::Relative),
    ("SYSTem:DMM:STATistics", Cmd::Statistics),
    ("SYSTem:DMM:STATistics:RESet", Cmd::StatisticsReset),
    ("SOURce:FUNCtion", Cmd::Wave),
    ("SOURce:VOLTage", Cmd::Generator(Parameter::Amplitude)),
    ("SOURce:VOLTage:OFFSet", Cmd::Generator(Parameter::Offset)),
    ("SOURce:PULSe:DCYCle", Cmd::Generator(Parameter::Duty)),
    (
        "SOURce:FUNCtion:RAMP:SYMMetry",
        Cmd::Generator(Parameter::Symmetry),
    ),
    ("SOURce:TRAPezoid:RISE", Cmd::Generator(Parameter::Rise)),
    ("SOURce:TRAPezoid:HIGH", Cmd::Generator(Parameter::High)),
    ("SOURce:TRAPezoid:FALL", Cmd::Generator(Parameter::Fall)),
    ("OUTPut", Cmd::Output),
    ("OUTPut:STATe", Cmd::Output),
    ("SYSTem:AWG:PRESent", Cmd::Present),
    ("SYSTem:AWG:FORCe", Cmd::Force),
    ("SYSTem:GENerator:PRESent", Cmd::Present),
    ("SYSTem:GENerator:FORCe", Cmd::Force),
];

/// The wave types of the generator as `SOUR:FUNC` names them.
const WAVES: [(&str, Wave); 4] = [
    ("SQUare", Wave::Square),
    ("RAMP", Wave::Ramp),
    ("SINusoid", Wave::Sine),
    ("TRAPezoid", Wave::Trapezoid),
];

/// What the generator is asked.
enum GeneratorSet {
    Force(bool),
    Reset,
    /// Its screen.
    Mode(bool),
    Output(bool),
    Wave(Wave),
    Value(Parameter, i32),
}

/// What a command comes to: what it answers, if anything, or its error.
type Reply = Result<Option<Vec<u8>>, i16>;

/// What a command waits for before the next one is executed.
enum Wait {
    Until(Instant),
    /// A single sweep to be over, or with `heard`, something to be
    /// sent meanwhile.
    Sweep {
        heard: bool,
    },
    /// The next reading of the multimeter, or the time to be up.
    Reading {
        frames: u32,
        until: Instant,
    },
    /// A capture other than the one numbered `than`, or the time to be
    /// up.
    Fresh {
        than: Option<u32>,
        until: Instant,
    },
    /// A spectrum of a capture after the one numbered `snap`, or the time
    /// to be up.
    Spectrum {
        snap: u32,
        until: Instant,
    },
}

/// What a capture is waited for.
enum Fresh {
    Frame,
    /// The least and the greatest samples of so many buckets.
    Envelope(usize),
    /// A command that is executed then.
    Unit(String),
}

/// What is done when the wait is over.
enum Then {
    Nothing,
    /// The reply of the command, or its error.
    Finish(Reply),
    OperationComplete,
    Reading,
    /// With the capture that was waited for: its frame, or the query
    /// that follows a `WAV:SNAP`.
    Fresh {
        than: Option<u32>,
        what: Fresh,
    },
    /// With the spectrum that was waited for, `WAV:SPEC?` after a
    /// `WAV:SNAP`.
    Spectrum {
        snap: u32,
    },
}

/// A device made in the program, of the open firmware: a 2D72, or with
/// [`Self::without_generator`] a 2C72.
pub struct VirtualScpi {
    /// What was written and is no whole line yet.
    line: Vec<u8>,
    too_long: bool,
    /// The commands of the lines that are not executed yet, and after
    /// the last of each line `None`.
    units: VecDeque<Option<String>>,
    /// A reply was written for the line that is executed.
    replied: bool,
    /// Of each line in `units`, whether its reply is to be lost.
    losing: VecDeque<bool>,
    /// What a line has in it whose reply is to be lost, once each.
    lose: Vec<String>,
    waiting: Option<(Wait, Then, bool)>,
    /// What is there to be read.
    replies: VecDeque<u8>,
    read_timeout: Duration,
    quick: bool,
    /// Since when the signals run.
    born: Instant,

    /// The oldest first.
    errors: Vec<i16>,
    esr: u8,
    /// What `*ESE` set. It is only kept: `*STB?` does not depend on it.
    ese: u8,
    wave_source: usize,
    wave_start: usize,
    wave_stop: usize,
    /// How many points these are made into at the most, 0 for all of
    /// them as they are, and how.
    wave_points: usize,
    wave_points_mode: Mode,
    /// The number of the capture `WAV:FRAM?` sent last.
    frame_sent: Option<u32>,
    /// That of the capture there was at `WAV:SNAP`, until a query waited
    /// for another.
    snapped: Option<u32>,
    logging: bool,
    beeper: bool,
    /// 1 to 10.
    backlight: u8,
    persistence: usize,
    cursors: Cursors,
    /// The channel the keys act on, which the cursors of the voltage are
    /// of.
    keys_channel: usize,
    focus: Focus,

    scope: Scope,
    generator: Generator,
    has_generator: bool,
    forced: bool,
    /// The screen of the generator is on: the scope stands still.
    generator_mode: bool,
    meter: Meter,
    /// What the zero calibration found of the interleaved sampling, in
    /// tenths of a count: for each channel, what is added to the even and
    /// to the odd samples at each sample rate of `RateLimit::ALL`. The
    /// firmware keeps them by V/div as well; here they are the same at
    /// every V/div, the halves of the virtual ADC being alike.
    interleave: [Option<[[i16; 2]; RATES]>; 2],
}

impl Default for VirtualScpi {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualScpi {
    /// A 2D72: with a generator.
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            line: Vec::new(),
            too_long: false,
            units: VecDeque::new(),
            replied: false,
            losing: VecDeque::new(),
            lose: Vec::new(),
            waiting: None,
            replies: VecDeque::new(),
            read_timeout: READ_TIMEOUT,
            quick: false,
            born: now,
            errors: Vec::new(),
            esr: 0,
            ese: 0,
            wave_source: 0,
            wave_start: 1,
            wave_stop: DEPTH,
            frame_sent: None,
            wave_points: 0,
            wave_points_mode: Mode::Stride,
            snapped: None,
            logging: false,
            beeper: true,
            backlight: 10,
            persistence: 0,
            cursors: Cursors::START,
            keys_channel: 0,
            focus: Focus::Channel,
            scope: Scope::new(0.0),
            generator: Generator::START,
            has_generator: true,
            forced: false,
            generator_mode: false,
            meter: Meter {
                on: false,
                function: Function::DcV,
                since: now,
                hold: None,
                skipped: 0,
                before: 0,
                uncounted: 0,
                relative: false,
                changed: (0, false),
            },
            interleave: [None; 2],
        }
    }

    /// A 2C72: without a generator, with the test signal in its place.
    pub fn without_generator() -> Self {
        let mut device = Self::new();
        device.has_generator = false;
        device.generator.limit();
        device
    }

    /// Whether the device answers at once where the firmware takes its
    /// time: the auto set, the zero calibration, a function of the
    /// multimeter, the screen, a key that is held. Captures take their
    /// time in any case.
    pub fn set_quick(&mut self, quick: bool) {
        self.quick = quick;
    }

    /// Loses the reply of the next line that has `text` in it, as a
    /// serial line may: the line is executed, but nothing of what it
    /// answers is read, and the program waiting for it times out. For
    /// tests of what a program does then.
    pub fn lose_reply(&mut self, text: &str) {
        self.lose.push(text.to_string());
    }

    /// How long a read waits for a reply that is not there yet.
    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.read_timeout = timeout;
    }

    /// What a channel gets, `channel_no` 1 or 2.
    pub fn signal(&self, channel_no: usize) -> Option<VirtualSignal> {
        self.scope.signals.get(channel_no.wrapping_sub(1)).copied()
    }

    /// Gives a channel another signal. `false` if there is no such
    /// channel.
    pub fn set_signal(&mut self, channel_no: usize, signal: VirtualSignal) -> bool {
        // What was captured until now is of the signal that was.
        self.advance(Instant::now());
        match self.scope.signals.get_mut(channel_no.wrapping_sub(1)) {
            Some(of_channel) => {
                *of_channel = signal;
                true
            }
            None => false,
        }
    }

    /// What closing the port and opening it again does to the firmware:
    /// the line that was not complete, the commands that were not
    /// executed and the replies that were not read are gone, and a
    /// command that waits, as `*OPC?` without a trigger, waits no more.
    pub fn reopen(&mut self) {
        self.line.clear();
        self.too_long = false;
        self.units.clear();
        self.losing.clear();
        self.waiting = None;
        self.replies.clear();
        self.replied = false;
        // Closing the port ends the remote mode.
        self.scope.remote = false;
        self.begin_session();
    }

    /// Forgets what a program that opens the port may not know of.
    fn begin_session(&mut self) {
        self.wave_points = 0;
        self.wave_points_mode = Mode::Stride;
        self.snapped = None;
    }

    /// Seconds of the signals at `now`.
    fn secs(&self, now: Instant) -> f64 {
        now.saturating_duration_since(self.born).as_secs_f64()
    }

    fn at(&self, secs: f64) -> Instant {
        self.born + Duration::from_secs_f64(secs.max(0.0))
    }

    /// The model: D with a generator, not with one that `SYST:AWG:FORC`
    /// made up, and 4 or 7 for 40 MHz or 70 MHz, which only the end of
    /// the serial number tells, `-40` or `-70`; `x` if there is none.
    fn model(&self) -> String {
        let letter = if self.has_generator { 'D' } else { 'C' };
        let digit = match SERIAL.rsplit_once('-') {
            Some((_, "40")) => '4',
            Some((_, "70")) => '7',
            _ => 'x',
        };
        format!("2{letter}{digit}2")
    }

    /// Whether the device is taken for one with a generator.
    fn present(&self) -> bool {
        self.has_generator || self.forced
    }

    fn output(&self) -> Output {
        Output {
            generator: self.generator,
            real: self.has_generator,
        }
    }

    /// The scope stands still while the multimeter or the generator is on
    /// the screen.
    fn suspended(&self) -> bool {
        self.meter.on || self.generator_mode
    }

    /// How long something takes that the firmware takes `time` for.
    fn takes(&self, time: Duration) -> Duration {
        if self.quick { Duration::ZERO } else { time }
    }

    fn error(&mut self, code: i16) {
        self.esr |= match code {
            -199..=-100 => ESR_COMMAND_ERROR,
            -299..=-200 => ESR_EXECUTION_ERROR,
            _ => ESR_DEVICE_ERROR,
        };
        if self.errors.len() < ERRORS {
            self.errors.push(code);
        } else {
            self.errors[ERRORS - 1] = QUEUE_OVERFLOW;
        }
    }

    /// Writes a reply: after a `;` if it is not the first of its line.
    fn answer(&mut self, reply: &[u8]) {
        if self.losing.front() == Some(&true) {
            self.replied = false;
            return;
        }
        if self.replied {
            self.replies.push_back(b';');
        }
        self.replied = true;
        self.replies.extend(reply);
    }

    /// What a command came to: its reply if it has one, or its error, and
    /// for a query `NAN` then, so that the program that asked does not
    /// wait for nothing.
    fn finish(&mut self, result: Reply, query: bool) {
        match result {
            Ok(Some(reply)) => self.answer(&reply),
            Ok(None) => {}
            Err(code) => {
                self.error(code);
                if query {
                    self.answer(b"NAN");
                }
            }
        }
    }

    /// Brings the scope to now, unless it stands still.
    fn advance(&mut self, now: Instant) {
        if !self.suspended() {
            let output = self.output();
            self.scope.advance(self.secs(now), &output);
        }
    }

    /// Turns the multimeter or the screen of the generator on or off. The
    /// scope stands still with either, and goes on after.
    fn suspend(&mut self, now: Instant, meter: bool, generator: bool) {
        self.advance(now);
        let was = self.suspended();
        if !was && (meter || generator) {
            let output = self.output();
            self.scope.pause(self.secs(now), &output);
        }
        if self.meter.on != meter {
            self.meter.forget(now);
            self.meter.on = meter;
        }
        self.generator_mode = generator;
        if was && !self.suspended() && self.scope.running {
            self.scope.restart(self.secs(now));
        }
    }

    /// Sets a function of the multimeter. It ends the hold and the
    /// relative mode, and the chip takes a while before it sends readings
    /// of it.
    fn set_function(&mut self, now: Instant, function: Function) -> Duration {
        self.meter.forget(now);
        self.meter.function = function;
        // One that is selected in the oscilloscope mode is set when the
        // multimeter is selected.
        let takes = if self.meter.on {
            self.takes(FUNCTION_TIME)
        } else {
            Duration::ZERO
        };
        // With no time taken, the first reading is there at once.
        self.meter.since = if self.quick {
            now.checked_sub(FRAME_PERIOD).unwrap_or(now)
        } else {
            now + takes
        };
        takes
    }

    /// Selects the multimeter, if it is not: how long that takes. Its
    /// readings come anew.
    fn select_meter(&mut self, now: Instant) -> Duration {
        if self.meter.on {
            return Duration::ZERO;
        }
        self.suspend(now, true, false);
        self.set_function(now, self.meter.function)
    }

    /// What a key does that does what a command does, or chooses the
    /// channel of the cursors. The others act on what is on the screen,
    /// and do nothing here. A key that cannot do what it is for now puts
    /// no error into the queue.
    fn press(&mut self, now: Instant, key: &str) {
        match key {
            "DMM" => {
                self.select_meter(now);
            }
            "Scope" => self.suspend(now, false, false),
            "AWG" => self.suspend(now, false, true),
            "Run/Stop" if self.meter.on => {
                let hold = self.meter.hold.is_none();
                self.meter.set_hold(now, hold);
            }
            "Run/Stop" if self.generator_mode => {
                if self.present() {
                    self.generator.output = !self.generator.output;
                }
            }
            // The other keys are of the scope.
            _ if self.suspended() => {}
            "Run/Stop" => {
                let run = !self.scope.running;
                // A change of nothing is not refused.
                let _ = self.set_scope(now, Some(run), |_| Ok(()));
            }
            "Auto" => {
                let (secs, output) = (self.secs(now), self.output());
                self.scope.auto_set(secs, &output);
            }
            // `Channel` again is the other channel.
            "Channel" if self.focus != Focus::Channel => self.focus = Focus::Channel,
            "Channel" => self.keys_channel = 1 - self.keys_channel,
            "F3" if self.focus == Focus::Measure => self.keys_channel = 1 - self.keys_channel,
            "Multi" => self.focus = Focus::Measure,
            "Time" | "Trig" => self.focus = Focus::Other,
            _ => {}
        }
    }

    fn ask_generator(&mut self, now: Instant, set: GeneratorSet) -> Result<(), i16> {
        let was = self.present();
        match set {
            GeneratorSet::Force(force) => self.forced = force,
            GeneratorSet::Reset => self.generator = Generator::START,
            GeneratorSet::Mode(mode) => self.suspend(now, self.meter.on && !mode, mode),
            // Without a generator only what the test signal has: its
            // frequency and its duty cycle. What it is anyway is not
            // refused.
            GeneratorSet::Value(parameter, _) if !was && !TEST_PARAMETERS.contains(&parameter) => {
                return Err(HARDWARE_MISSING);
            }
            GeneratorSet::Output(true) | GeneratorSet::Wave(Wave::Square) if !was => {}
            GeneratorSet::Output(_) | GeneratorSet::Wave(_) if !was => {
                return Err(HARDWARE_MISSING);
            }
            GeneratorSet::Output(output) => self.generator.output = output,
            GeneratorSet::Wave(wave) => self.generator.set_wave(wave),
            GeneratorSet::Value(parameter, value) => self
                .generator
                .set(parameter, value)
                .map_err(|()| OUT_OF_RANGE)?,
        }
        if !self.present() {
            self.generator.limit();
        }
        Ok(())
    }

    /// Sets the scope as `change` says, and runs or stops it if `run`
    /// says so: a setting changed while it runs starts the acquisition
    /// anew, one changed while it is stopped is in force at the next run.
    fn set_scope(
        &mut self,
        now: Instant,
        run: Option<bool>,
        change: impl FnOnce(&mut Settings) -> Result<(), i16>,
    ) -> Result<(), i16> {
        self.advance(now);
        let old = self.scope.settings;
        let mut new = old;
        change(&mut new)?;
        let (secs, output) = (self.secs(now), self.output());
        self.scope.settings = new;
        match run {
            Some(false) if self.scope.running => self.scope.stop(secs, &output),
            Some(true) if !self.scope.running => self.scope.run(secs),
            _ if new.acquisition() != old.acquisition() && self.scope.running => {
                self.scope.restart(secs)
            }
            _ => {}
        }
        Ok(())
    }

    /// The capture that the scope holds now. With the multimeter or the
    /// generator on the screen it stands still: the one it held then.
    fn capture(&mut self, now: Instant) -> Option<Capture> {
        let mut capture = if self.suspended() {
            self.scope.held()
        } else {
            let (secs, output) = (self.secs(now), self.output());
            self.scope.capture(secs, &output)
        }?;
        // With the probes as they are now, while stopped too.
        capture.show_as(&self.scope.settings);
        Some(capture)
    }

    /// The capture that is held now, if it has the channel and a point
    /// at the least.
    fn waveform(&mut self, now: Instant, channel: usize) -> Result<Capture, i16> {
        // None yet, or the channel was off when it was taken.
        let capture = self.capture(now).ok_or(NO_DATA)?;
        if !capture.settings.channels[channel].on || capture.points == 0 {
            return Err(NO_DATA);
        }
        Ok(capture)
    }

    /// Those of `points` points that `WAV:STAR` and `WAV:STOP` choose.
    fn window(&self, points: usize) -> Result<std::ops::Range<usize>, i16> {
        let range = self.wave_start - 1..self.wave_stop.min(points);
        if range.is_empty() {
            return Err(NO_DATA);
        }
        Ok(range)
    }

    /// What `WAV:DATA?` and `WAV:FRAM?` send of `points` points.
    fn reduction(&self, points: usize) -> Result<Reduction, i16> {
        let range = self.window(points)?;
        Ok(Reduction::new(
            range,
            self.wave_points,
            self.wave_points_mode,
        ))
    }

    /// Measures the points of a channel of the capture that is held: all
    /// of them, or those that `WAV:STAR` and `WAV:STOP` choose.
    fn measure(&mut self, now: Instant, channel: usize, record: bool) -> Result<Measurement, i16> {
        let capture = self.waveform(now, channel)?;
        let range = if record {
            0..capture.points
        } else {
            self.window(capture.points)?
        };
        let input = &capture.settings.channels[channel];
        let zero = MIDDLE + i32::from(input.position);
        Ok(Measurement {
            of: measure(&capture.samples[channel][range], zero),
            zero,
            division_mv: input.division_mv(),
            sample_ps: capture.settings.sample_period(),
        })
    }

    /// The preamble of what `points` gives of a channel of a capture: the
    /// fields of a Rigol DS1000Z with the type of OpenOSC. Format (always
    /// 0), type, points, count, then the time between two points, the
    /// time of the first from the trigger and the reference of the time,
    /// then the volts of a count and the offset and the reference of the
    /// counts.
    fn preamble(capture: &Capture, points: &Reduction, channel: usize) -> String {
        let period = capture.settings.sample_period() as i64;
        let first = (points.range.start as i64 - i64::from(capture.trigger)) * period;
        let input = capture.settings.channels[channel];
        // 25 counts to a division: 40 uV for every mV/div.
        let count = i64::from(input.division_mv()) * 40;
        format!(
            "0,{},{},1,{},{},0,{},{},{}",
            points.mode.kind(),
            points.count(),
            Sci(period * points.stride as i64, -12),
            Sci(first, -12),
            Sci(count, -6),
            input.position,
            MIDDLE
        )
    }

    /// Whether there is a capture other than the one numbered `than`:
    /// `None` while there may yet be one. A scope that is stopped, or
    /// stands still, has no other: the one it holds will do.
    fn fresh(&mut self, now: Instant, than: Option<u32>) -> Option<Result<(), i16>> {
        let held = self.capture(now).is_some();
        if held && Some(self.scope.sequence()) != than {
            return Some(Ok(()));
        }
        if !self.scope.running || self.suspended() {
            return Some(if held { Ok(()) } else { Err(NO_DATA) });
        }
        None
    }

    /// The capture that is held, as OpenOSC sends it: a block with a line
    /// of the number of the capture and the number of channels, a line
    /// for each channel with its name and its preamble, and then the
    /// points of each: those of `WAV:DATA?`, or of the whole capture the
    /// least and the greatest of `envelope` buckets at the most.
    fn frame(&mut self, now: Instant, envelope: Option<usize>) -> Reply {
        let capture = self.capture(now).ok_or(NO_DATA)?;
        let points = match envelope {
            _ if capture.points == 0 => return Err(NO_DATA),
            Some(buckets) => Reduction::new(0..capture.points, buckets, Mode::Peak),
            None => self.reduction(capture.points)?,
        };
        let sequence = self.scope.sequence();
        let channels: Vec<usize> = (0..2)
            .filter(|&channel| capture.settings.channels[channel].on)
            .collect();
        let mut bytes = format!("{},{}\n", sequence, channels.len()).into_bytes();
        for &channel in &channels {
            let preamble = Self::preamble(&capture, &points, channel);
            bytes.extend(format!("CHAN{},{}\n", channel + 1, preamble).bytes());
        }
        for &channel in &channels {
            bytes.extend(Self::reduced(&capture.samples[channel], &points));
        }
        self.frame_sent = Some(sequence);
        Ok(Some(Self::block(&bytes)))
    }

    /// What `points` gives of `samples`.
    fn reduced(samples: &[u8], points: &Reduction) -> Vec<u8> {
        if points.is_none() {
            return samples[points.range.clone()].to_vec();
        }
        let mut bytes = vec![0; points.bytes()];
        points.fill(samples, 0, &mut bytes);
        bytes
    }

    /// A block of IEEE 488.2: `#9`, the number of bytes in nine digits,
    /// the bytes.
    fn block(bytes: &[u8]) -> Vec<u8> {
        let mut block = format!("#9{:09}", bytes.len()).into_bytes();
        block.extend_from_slice(bytes);
        block
    }

    /// The screen as a BMP file: 16 bits a pixel, 5 of red, 6 of green
    /// and 5 of blue, the bottom row first. Of the screen it has the
    /// grid.
    fn screen() -> Vec<u8> {
        let (width, height) = SCREEN;
        let pixels = 2 * width * height;
        let mut file = vec![0u8; BMP_HEADER];
        let mut put = |at: usize, value: u32, bytes: usize| {
            file[at..at + bytes].copy_from_slice(&value.to_le_bytes()[..bytes]);
        };
        put(0, 0x4d42, 2); // "BM"
        put(2, BMP_HEADER as u32 + pixels, 4); // the size of the file
        put(10, BMP_HEADER as u32, 4); // where the pixels begin
        put(14, 40, 4); // the size of what follows, to the masks
        put(18, width, 4);
        put(22, height, 4);
        put(26, 1, 2); // planes
        put(28, 16, 2); // bits a pixel
        put(30, 3, 4); // the masks below say where the colours are
        put(34, pixels, 4);
        put(38, 2835, 4); // 72 pixels an inch, both ways
        put(42, 2835, 4);
        put(54, 0xf800, 4);
        put(58, 0x07e0, 4);
        put(62, 0x001f, 4);
        // The area of the traces: 12 by 8 divisions of 25 pixels.
        const GRID: u16 = 0x4208;
        for row in (0..height).rev() {
            for column in 0..width {
                let inside = (10..=310).contains(&column) && (16..=216).contains(&row);
                let line = inside && ((column - 10) % 25 == 0 || (row - 16) % 25 == 0);
                let pixel = if line { GRID } else { 0 };
                file.extend_from_slice(&pixel.to_le_bytes());
            }
        }
        file
    }

    /// Executes a command: what it answers, if anything, or its error.
    /// One that takes its time sets `self.waiting`.
    fn execute(&mut self, now: Instant, cmd: Cmd, n: usize, query: bool, arg: &str) -> Reply {
        // A value for every command that sets something.
        let value = || {
            if arg.is_empty() {
                Err(MISSING_PARAMETER)
            } else {
                Ok(arg)
            }
        };
        let text = |text: String| -> Reply { Ok(Some(text.into_bytes())) };
        let word = |word: &str| -> Reply { Ok(Some(word.as_bytes().to_vec())) };
        let flag = |flag: bool| -> Reply { Ok(Some(vec![b'0' + u8::from(flag)])) };
        self.advance(now);
        let settings = self.scope.settings;
        match (cmd, query) {
            (Cmd::Idn, true) => text(format!(
                "hantek2xx2-fw,{},{SERIAL},{FIRMWARE_VERSION}",
                self.model()
            )),
            // `PIN` is a square wave of which only the frequency and the
            // duty cycle can be set.
            (Cmd::Capabilities, true) => text(format!(
                "MODEL={},FW={FIRMWARE_VERSION},CHAN=2,GEN={},DATA=WAVE;ENV;FRAM;MEAS;SPEC{MORE}",
                self.model(),
                if self.present() { "AWG" } else { "PIN" }
            )),
            (Cmd::Rst, false) => {
                self.scope.remote = false;
                self.wave_source = 0;
                self.wave_start = 1;
                self.wave_stop = DEPTH;
                self.begin_session();
                self.suspend(now, false, self.generator_mode);
                let takes = self.set_function(now, Function::DcV);
                self.ask_generator(now, GeneratorSet::Mode(false))?;
                self.ask_generator(now, GeneratorSet::Reset)?;
                self.set_scope(now, Some(true), |new| {
                    *new = Settings::START;
                    Ok(())
                })?;
                self.cursors = Cursors::START;
                self.wait(Wait::Until(now + takes), Then::Nothing, query);
                Ok(None)
            }
            (Cmd::Cls, false) => {
                self.errors.clear();
                self.esr = 0;
                Ok(None)
            }
            (Cmd::Esr, true) => text(std::mem::take(&mut self.esr).to_string()),
            (Cmd::Ese, false) => {
                let ese = number(value()?, &[], 0)?;
                self.ese = u8::try_from(ese).map_err(|_| OUT_OF_RANGE)?;
                Ok(None)
            }
            (Cmd::Ese, true) => text(self.ese.to_string()),
            (Cmd::Stb, true) => {
                let errors = if self.errors.is_empty() {
                    0
                } else {
                    STB_ERRORS
                };
                let events = if self.esr != 0 { STB_EVENTS } else { 0 };
                text((errors | events).to_string())
            }
            (Cmd::Opc, _) => {
                // Something the program sends meanwhile ends the wait of
                // `*OPC?`, whose reply it waits for: the way out if no
                // trigger comes. What follows `*OPC` is what it holds
                // back.
                self.wait(Wait::Sweep { heard: query }, Then::OperationComplete, query);
                Ok(None)
            }
            (Cmd::Wai, false) => {
                self.wait(Wait::Sweep { heard: false }, Then::Nothing, query);
                Ok(None)
            }
            (Cmd::Error, true) => {
                let code = if self.errors.is_empty() {
                    0
                } else {
                    self.errors.remove(0)
                };
                text(format!("{},\"{}\"", code, message(code)))
            }
            (Cmd::Log, false) => {
                self.logging = on_off(value()?)?;
                Ok(None)
            }
            (Cmd::Log, true) => flag(self.logging),
            // Not while the multimeter or the generator is on the screen.
            (Cmd::Run | Cmd::Single | Cmd::Zero | Cmd::AutoScale, false) if self.suspended() => {
                Err(CONFLICT)
            }
            (Cmd::Run, false) => self.set_scope(now, Some(true), |_| Ok(())).map(|()| None),
            (Cmd::Stop, false) => self.set_scope(now, Some(false), |_| Ok(())).map(|()| None),
            (Cmd::Single, false) => self
                .set_scope(now, Some(true), |new| {
                    new.trigger.sweep = Sweep::Single;
                    Ok(())
                })
                .map(|()| None),
            (Cmd::TriggerState, true) => word(match self.scope.state() {
                State::Stopped => "STOP",
                State::Waiting => "WAIT",
                State::Auto => "AUTO",
                State::Triggered => "TD",
                State::Roll => "RUN",
            }),
            (Cmd::Display, false) => {
                let on = on_off(value()?)?;
                let channel = channel(n)?;
                self.set_scope(now, None, |new| {
                    // One channel is always on.
                    if !on && !new.channels[1 - channel].on {
                        return Err(CONFLICT);
                    }
                    new.channels[channel].on = on;
                    new.keep_view();
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Display, true) => flag(settings.channels[channel(n)?].on),
            (Cmd::Coupling, false) => {
                let arg = value()?;
                let coupling = Coupling::ALL
                    .into_iter()
                    .find(|c| arg.eq_ignore_ascii_case(c.name()))
                    .ok_or(ILLEGAL_VALUE)?;
                let channel = channel(n)?;
                self.set_scope(now, None, |new| {
                    new.channels[channel].coupling = coupling;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Coupling, true) => word(settings.channels[channel(n)?].coupling.name()),
            (Cmd::Scale, false) => {
                let uv = number(value()?, &VOLTS, -6)?;
                if uv <= 0 {
                    return Err(OUT_OF_RANGE);
                }
                let channel = channel(n)?;
                // At the tip of the probe, as all voltages are.
                let probe = settings.channels[channel].probe() as u64;
                let scale = nearest(uv as u64, SCALES, |i| SCALE_MV[i] as u64 * 1000 * probe) as u8;
                self.set_scope(now, None, |new| {
                    new.set_scale(channel, scale);
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Scale, true) => {
                let mv = settings.channels[channel(n)?].division_mv();
                text(Sci(i64::from(mv), -3).to_string())
            }
            // What 0 V is above the middle of the screen, as a voltage
            // of the channel's V/div: a division is 25 counts.
            (Cmd::Offset, false) => {
                let uv = number(value()?, &VOLTS, -6)?;
                let channel = channel(n)?;
                let division = i64::from(settings.channels[channel].division_mv()) * 1000;
                let limit = i64::from(VERTICAL_LIMIT);
                if uv.abs() > (limit + 1) * division / 25 {
                    return Err(OUT_OF_RANGE);
                }
                let position = div_round(uv * 25, division);
                if position.abs() > limit {
                    return Err(OUT_OF_RANGE);
                }
                self.set_scope(now, None, |new| {
                    new.set_position(channel, position as i8);
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Offset, true) => {
                let input = &settings.channels[channel(n)?];
                let uv = i64::from(input.position) * i64::from(input.division_mv()) * 40;
                text(Sci(uv, -6).to_string())
            }
            (Cmd::Probe, false) => {
                let ratio = number(value()?, &[], 0)?;
                let probe = PROBES
                    .iter()
                    .position(|&p| i64::from(p) == ratio)
                    .ok_or(ILLEGAL_VALUE)? as u8;
                let channel = channel(n)?;
                self.set_scope(now, None, |new| {
                    new.channels[channel].probe = probe;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Probe, true) => text(settings.channels[channel(n)?].probe().to_string()),
            // As a Rigol DS1000Z has it, `20M` and `OFF`, and `ON` too.
            (Cmd::Limit, false) => {
                let arg = value()?;
                let on = arg.eq_ignore_ascii_case("20M") || on_off(arg)?;
                let channel = channel(n)?;
                self.set_scope(now, None, |new| {
                    new.channels[channel].limit = on;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Limit, true) => word(if settings.channels[channel(n)?].limit {
                "20M"
            } else {
                "OFF"
            }),
            (Cmd::TriggerForce, false) => {
                self.advance(now);
                let secs = self.secs(now);
                if self.suspended() || !self.scope.force(secs) {
                    return Err(CONFLICT);
                }
                Ok(None)
            }
            (Cmd::RemoteMode, false) => {
                self.advance(now);
                self.scope.remote = on_off(value()?)?;
                Ok(None)
            }
            (Cmd::RemoteMode, true) => flag(self.scope.remote),
            // The digits, how many of them are after the decimal point,
            // the power of ten of the prefix, the unit and what else the
            // screen shows, with spaces between.
            (Cmd::Shown, true) => {
                if self.meter.reading(now).is_none() {
                    return Err(NO_DATA);
                }
                let function = self.meter.function;
                let shown = function.display();
                let digits = match shown.digits {
                    Some(_) if self.meter.is_difference(now) => "0".to_string(),
                    Some(digits) => digits.to_string(),
                    None => "OL".to_string(),
                };
                let flags = [
                    (shown.current == Some((0, 2)), "DC"),
                    (shown.current == Some((0, 3)), "AC"),
                    (true, "AUTO"),
                    (self.meter.hold.is_some(), "HOLD"),
                    (self.meter.relative, "REL"),
                    (function == Function::Diode, "DIOD"),
                    (function == Function::Continuity, "CONT"),
                ];
                let flags: Vec<&str> = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
                text(format!(
                    "{},{},{},{},{}",
                    digits,
                    shown.decimals,
                    shown.prefix,
                    function.unit(),
                    flags.join(" ")
                ))
            }
            // As OpenOSC has it: the function, the reading, how it is, a
            // second reading and its quantity and the range, which are
            // not known, auto range, hold, relative mode, the number of
            // the reading and its time in us. Not an error without one.
            (Cmd::Result, true) => {
                const OK: u8 = 0;
                const NO_READING_YET: u8 = 1;
                const OVER_RANGE: u8 = 6;
                let meter = &self.meter;
                let reading = meter.reading(now);
                let (value, status) = match reading {
                    None => ("NAN".to_string(), NO_READING_YET),
                    Some(None) => ("NAN".to_string(), OVER_RANGE),
                    Some(Some((value, exponent))) => {
                        (Sci(i64::from(value), exponent).to_string(), OK)
                    }
                };
                // The chip chooses the range of every reading here.
                let auto = if reading.is_some() { 1 } else { -1 };
                let time = reading.map_or(0, |_| {
                    let frames = meter.hold.unwrap_or_else(|| meter.frames(now));
                    (meter.since + FRAME_PERIOD * frames)
                        .saturating_duration_since(self.born)
                        .as_micros()
                });
                text(format!(
                    "{},{value},{status},NAN,0,0,{auto},{},{},{},{time}",
                    meter.function.number(),
                    u8::from(meter.hold.is_some()),
                    u8::from(meter.relative),
                    meter.sequence(now),
                ))
            }
            (Cmd::TimeScale, false) => {
                let ps = number(value()?, &TIME, -12)?;
                if ps <= 0 {
                    return Err(OUT_OF_RANGE);
                }
                let timebase = nearest(ps as u64, timebase::COUNT, |i| {
                    timebase::per_division(i as u8) * 1000
                }) as u8;
                self.set_scope(now, None, |new| {
                    new.timebase = timebase.min(timebase::SLOWEST);
                    new.keep_view();
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::TimeScale, true) => {
                let ns = timebase::per_division(settings.timebase) as i64;
                text(Sci(ns, -9).to_string())
            }
            // The time of the middle of the screen, counted from the
            // trigger: above 0 with the trigger left of the middle.
            (Cmd::TimeOffset, false) => {
                let ps = number(value()?, &TIME, -12)?;
                let column = timebase::per_division(settings.timebase) as i64 * 40;
                let limit = i64::from(POSITION_LIMIT);
                if ps.abs() > (limit + 1) * column {
                    return Err(OUT_OF_RANGE);
                }
                let position = -div_round(ps, column);
                if position.abs() > limit {
                    return Err(OUT_OF_RANGE);
                }
                self.set_scope(now, None, |new| {
                    new.position = position as i16;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::TimeOffset, true) => {
                let column = timebase::per_division(settings.timebase) as i64 * 40;
                let ps = -i64::from(settings.position) * column;
                text(Sci(ps, -12).to_string())
            }
            // In percent of ten divisions, 50 in the middle.
            (Cmd::TriggerPosition, false) => {
                let tenths = number(value()?, &PERCENT, -1)?;
                if !(0..=1000).contains(&tenths) {
                    return Err(OUT_OF_RANGE);
                }
                let position = div_round(tenths - 500, 4);
                self.set_scope(now, None, |new| {
                    new.position = position as i16;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::TriggerPosition, true) => {
                text(Sci(500 + 4 * i64::from(settings.position), -1).to_string())
            }
            (Cmd::SampleRate, true) => {
                let period = settings.sample_period().max(1) as i64;
                text(Sci(1_000_000_000_000_000_000 / period, -6).to_string())
            }
            (Cmd::Depth, true) => text(DEPTH.to_string()),
            (Cmd::RateLimit, false) => {
                let on = on_off(value()?)?;
                self.set_scope(now, None, |new| {
                    new.rate_limit = if on {
                        RateLimit::Grade100
                    } else {
                        RateLimit::Off
                    };
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::RateLimit, true) => flag(settings.rate_limit != RateLimit::Off),
            (Cmd::Interleave, false) => {
                let on = on_off(value()?)?;
                self.set_scope(now, None, |new| {
                    new.interleave = on;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Interleave, true) => flag(settings.interleave),
            (Cmd::FrequencyScale, false) => {
                let arg = value()?;
                let log = ["LINear", "LOGarithmic"]
                    .iter()
                    .position(|name| keyword(name, arg).is_some())
                    .ok_or(ILLEGAL_VALUE)?;
                self.set_scope(now, None, |new| {
                    new.log_frequency = log == 1;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::FrequencyScale, true) => {
                word(["LIN", "LOG"][usize::from(settings.log_frequency)])
            }
            (Cmd::FftWindow, false) => {
                let arg = value()?;
                let window = ["RECTangular", "HANNing", "FLATtop"]
                    .iter()
                    .position(|name| keyword(name, arg).is_some())
                    .map(|n| Window::ALL[n])
                    .ok_or(ILLEGAL_VALUE)?;
                self.set_scope(now, None, |new| {
                    new.fft_window = window;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::FftWindow, true) => word(settings.fft_window.name()),
            // `MAX` is max hold, and 1 no averaging.
            (Cmd::FftAverage, false) => {
                let arg = value()?;
                let n = if keyword("OFF", arg).is_some() {
                    1
                } else if keyword("MAXimum", arg).is_some() {
                    fft::MAX_HOLD
                } else {
                    match arg.parse::<u8>() {
                        Ok(n) if n != fft::MAX_HOLD => n,
                        _ => return Err(ILLEGAL_VALUE),
                    }
                };
                if !fft::AVERAGES.contains(&n) {
                    return Err(ILLEGAL_VALUE);
                }
                self.set_scope(now, None, |new| {
                    new.fft_average = n;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::FftAverage, true) => match settings.fft_average {
                1 => word("OFF"),
                fft::MAX_HOLD => word("MAX"),
                n => text(n.to_string()),
            },
            // In hundredths of a dBV.
            (Cmd::FftReference, false) => {
                let cdb = number(value()?, &DECIBELS, -2)?;
                let range = i64::from(fft::REFERENCE_LOWEST)..=i64::from(fft::REFERENCE_HIGHEST);
                if !range.contains(&cdb) {
                    return Err(OUT_OF_RANGE);
                }
                self.set_scope(now, None, |new| {
                    new.fft_reference = cdb as i16;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::FftReference, true) => {
                text(Sci(i64::from(settings.fft_reference), -2).to_string())
            }
            (Cmd::FftScale, false) => {
                let db = number(value()?, &DECIBELS, 0)?;
                let db = u8::try_from(db)
                    .ok()
                    .filter(|db| fft::SCALES.contains(db))
                    .ok_or(ILLEGAL_VALUE)?;
                self.set_scope(now, None, |new| {
                    new.fft_scale = db;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::FftScale, true) => text(settings.fft_scale.to_string()),
            (Cmd::MaxRate, false) => {
                // The fastest limit that is not above the rate asked for;
                // the slowest one if all are. The query's reply has seven
                // digits, cut off, which leaves it up to a millionth below
                // the rate: that much is allowed, so that the reply sent
                // back sets the same limit.
                let asked = number(value()?, &[], 0)?;
                let allowed = asked.saturating_add(asked / 1_000_000);
                let limit = RateLimit::ALL
                    .into_iter()
                    .find(|l| l.max_rate() <= allowed)
                    .unwrap_or(RateLimit::Grade40);
                self.set_scope(now, None, |new| {
                    new.rate_limit = limit;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::MaxRate, true) => text(Sci(settings.rate_limit.max_rate(), 0).to_string()),
            (Cmd::Roll, false) => {
                let on = on_off(value()?)?;
                self.set_scope(now, None, |new| set_roll(new, on))
                    .map(|()| None)
            }
            (Cmd::Roll, true) => flag(settings.roll()),
            // X-Y turns both channels on, the spectrum the one off that
            // the keys do not act on, or the other if that is off.
            (Cmd::TimeMode, false) => {
                let arg = value()?;
                let keys_channel = self.keys_channel;
                let change = if keyword("XY", arg).is_some() {
                    |new: &mut Settings, _| {
                        new.view = View::Xy;
                        new.channels[0].on = true;
                        new.channels[1].on = true;
                        Ok(())
                    }
                } else if keyword("ROLL", arg).is_some() {
                    |new: &mut Settings, _| set_roll(new, true)
                } else if keyword("FFT", arg).is_some() {
                    |new: &mut Settings, keys_channel| {
                        new.show_spectrum(keys_channel);
                        Ok(())
                    }
                } else if keyword("MAIN", arg).is_some() {
                    |new: &mut Settings, _| {
                        new.view = View::Yt;
                        Ok(())
                    }
                } else {
                    return Err(ILLEGAL_VALUE);
                };
                self.set_scope(now, None, |new| change(new, keys_channel))
                    .map(|()| None)
            }
            (Cmd::TimeMode, true) => word(match settings.view {
                View::Yt => "MAIN",
                View::Roll => "ROLL",
                View::Xy => "XY",
                View::Fft => "FFT",
            }),
            (Cmd::Sweep, false) => {
                let arg = value()?;
                let sweep = if keyword("AUTO", arg).is_some() {
                    Sweep::Auto
                } else if keyword("NORMal", arg).is_some() {
                    Sweep::Normal
                } else if keyword("SINGle", arg).is_some() {
                    Sweep::Single
                } else {
                    return Err(ILLEGAL_VALUE);
                };
                self.set_scope(now, None, |new| {
                    new.trigger.sweep = sweep;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Sweep, true) => word(match settings.trigger.sweep {
                Sweep::Auto => "AUTO",
                Sweep::Normal => "NORM",
                Sweep::Single => "SING",
            }),
            (Cmd::Source, false) => {
                let channel = channel_arg(value()?)?;
                self.set_scope(now, None, |new| {
                    if !new.channels[channel].on {
                        return Err(CONFLICT);
                    }
                    new.trigger.source = channel as u8;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Source, true) => text(format!("CHAN{}", settings.trigger_channel() + 1)),
            (Cmd::Slope, false) => {
                let arg = value()?;
                let slope = if keyword("POSitive", arg).is_some() {
                    Slope::Rising
                } else if keyword("NEGative", arg).is_some() {
                    Slope::Falling
                } else if keyword("RFALl", arg).is_some() {
                    Slope::Either
                } else {
                    return Err(ILLEGAL_VALUE);
                };
                self.set_scope(now, None, |new| {
                    new.trigger.slope = slope;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Slope, true) => word(match settings.trigger.slope {
                Slope::Rising => "POS",
                Slope::Falling => "NEG",
                Slope::Either => "RFAL",
            }),
            // 0 V is the position of the channel above the middle of the
            // screen, and a division 25 counts.
            (Cmd::Level, false) => {
                let uv = number(value()?, &VOLTS, -6)?;
                let input = &settings.channels[settings.trigger_channel()];
                let division = i64::from(input.division_mv()) * 1000;
                let limit = i64::from(LEVEL_LIMIT);
                // Far off: the product below is not to overflow.
                if uv.abs() > 3 * (limit + 1) * division / 25 {
                    return Err(OUT_OF_RANGE);
                }
                let level = div_round(uv * 25, division) + i64::from(input.position);
                if level.abs() > limit {
                    return Err(OUT_OF_RANGE);
                }
                self.set_scope(now, None, |new| {
                    new.trigger.level = level as i8;
                    Ok(())
                })
                .map(|()| None)
            }
            (Cmd::Level, true) => text(Sci(i64::from(settings.trigger_level_mv()), -3).to_string()),
            (Cmd::WaveSource, false) => {
                self.wave_source = channel_arg(value()?)?;
                Ok(None)
            }
            (Cmd::WaveSource, true) => text(format!("CHAN{}", self.wave_source + 1)),
            // All of them are the whole capture.
            (Cmd::WaveMode, false) => {
                let arg = value()?;
                ["NORMal", "MAXimum", "RAW"]
                    .iter()
                    .any(|mode| keyword(mode, arg).is_some())
                    .then_some(None)
                    .ok_or(ILLEGAL_VALUE)
            }
            (Cmd::WaveMode, true) => word("RAW"),
            (Cmd::WaveFormat, false) => {
                keyword("BYTE", value()?).ok_or(ILLEGAL_VALUE)?;
                Ok(None)
            }
            (Cmd::WaveFormat, true) => word("BYTE"),
            (Cmd::WaveStart | Cmd::WaveStop, false) => {
                let point = number(value()?, &[], 0)?;
                if !(1..=DEPTH as i64).contains(&point) {
                    return Err(OUT_OF_RANGE);
                }
                match cmd {
                    Cmd::WaveStart => self.wave_start = point as usize,
                    _ => self.wave_stop = point as usize,
                }
                Ok(None)
            }
            (Cmd::WaveStart, true) => text(self.wave_start.to_string()),
            (Cmd::WaveStop, true) => text(self.wave_stop.to_string()),
            (Cmd::WavePoints, false) => {
                let points = number(value()?, &[], 0)?;
                if points != 0 && !POINTS.contains(&points) {
                    return Err(OUT_OF_RANGE);
                }
                self.wave_points = points as usize;
                Ok(None)
            }
            (Cmd::WavePoints, true) => text(self.wave_points.to_string()),
            (Cmd::WavePointsMode, false) => {
                let arg = value()?;
                self.wave_points_mode = [
                    ("STRide", Mode::Stride),
                    ("PEAK", Mode::Peak),
                    ("MEAN", Mode::Mean),
                ]
                .iter()
                .find(|(name, _)| keyword(name, arg).is_some())
                .ok_or(ILLEGAL_VALUE)?
                .1;
                Ok(None)
            }
            (Cmd::WavePointsMode, true) => word(self.wave_points_mode.name()),
            // That of the bytes of `WAV:DATA?` after a `WAV:POIN`, and
            // that of the whole capture without one.
            (Cmd::Preamble, true) => {
                let capture = self.waveform(now, self.wave_source)?;
                let points = if self.wave_points == 0 {
                    Reduction::none(0..capture.points)
                } else {
                    self.reduction(capture.points)?
                };
                text(Self::preamble(&capture, &points, self.wave_source))
            }
            // `WAV:RAW?` of the firmware has the bytes without its
            // corrections, which this device has not, and every one.
            (Cmd::Data | Cmd::RawData, true) => {
                let capture = self.waveform(now, self.wave_source)?;
                let points = if cmd == Cmd::RawData {
                    Reduction::none(self.window(capture.points)?)
                } else {
                    self.reduction(capture.points)?
                };
                let samples = &capture.samples[self.wave_source];
                Ok(Some(Self::block(&Self::reduced(samples, &points))))
            }
            // A capture that `WAV:FRAM?` did not send yet, while the
            // scope runs: it is waited for as long as one takes and a
            // little more.
            (Cmd::Frame, true) => {
                let than = self.snapped.or(self.frame_sent);
                self.wait_fresh(now, than, Fresh::Frame, query);
                Ok(None)
            }
            (Cmd::Envelope, true) => {
                let buckets = if arg.is_empty() {
                    ENVELOPE_POINTS
                } else {
                    let buckets = number(arg, &[], 0)?;
                    if !POINTS.contains(&buckets) {
                        return Err(OUT_OF_RANGE);
                    }
                    buckets as usize
                };
                let than = self.snapped.or(self.frame_sent);
                self.wait_fresh(now, than, Fresh::Envelope(buckets), query);
                Ok(None)
            }
            // After a `WAV:SNAP`, a spectrum of a capture after it is
            // waited for.
            (Cmd::Spectrum, true) => match self.snapped {
                Some(snap) => {
                    let until = self.fresh_until(now);
                    self.wait(
                        Wait::Spectrum { snap, until },
                        Then::Spectrum { snap },
                        query,
                    );
                    Ok(None)
                }
                None => self.spectrum(),
            },
            (Cmd::Sequence, true) => text(self.scope.sequence().to_string()),
            (Cmd::Snap, false) => {
                self.snapped = Some(self.scope.sequence());
                Ok(None)
            }
            (Cmd::WaveMeasure, true) => {
                let record = if arg.is_empty() || keyword("SCReen", arg).is_some() {
                    false
                } else if keyword("RECord", arg).is_some() {
                    true
                } else {
                    return Err(ILLEGAL_VALUE);
                };
                text(self.measure(now, self.wave_source, record)?.all())
            }
            // Of the whole capture.
            (Cmd::Item, true) => {
                let (item, source) = match arg.split_once(',') {
                    Some((item, source)) => (item.trim(), channel_arg(source.trim())?),
                    None => (value()?, self.wave_source),
                };
                let measured = self.measure(now, source, true)?;
                text(measured.item(item).ok_or(ILLEGAL_VALUE)?)
            }
            // Of the generator, or without one of the test signal.
            (Cmd::Frequency, false) => {
                let hz = number(value()?, &FREQUENCY, 0)?;
                let hz = i32::try_from(hz).map_err(|_| OUT_OF_RANGE)?;
                self.ask_generator(now, GeneratorSet::Value(Parameter::Frequency, hz))?;
                Ok(None)
            }
            (Cmd::Frequency, true) => text(self.generator.frequency.to_string()),
            // The key goes down, and up after the time given, if any.
            (Cmd::Key, false) => {
                let (name, hold) = match value()?.split_once(',') {
                    Some((name, ms)) => (name.trim(), number(ms.trim(), &[], 0)?),
                    None => (value()?, 0),
                };
                let key = KEYS
                    .into_iter()
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .ok_or(ILLEGAL_VALUE)?;
                if !(0..=KEY_HOLD_MS).contains(&hold) {
                    return Err(OUT_OF_RANGE);
                }
                self.press(now, key);
                let held = self.takes(Duration::from_millis(hold as u64));
                self.wait(Wait::Until(now + held), Then::Nothing, query);
                Ok(None)
            }
            (Cmd::Screen, true) => {
                let reply = Ok(Some(Self::block(&Self::screen())));
                let takes = self.takes(SCREEN_TIME);
                self.wait(Wait::Until(now + takes), Then::Finish(reply), query);
                Ok(None)
            }
            // In percent, in the ten steps of the setting.
            (Cmd::Brightness, false) => {
                let percent = number(value()?, &[], 0)?;
                if !(5..=100).contains(&percent) {
                    return Err(OUT_OF_RANGE);
                }
                self.backlight = div_round(percent, 10) as u8;
                Ok(None)
            }
            (Cmd::Brightness, true) => text((u32::from(self.backlight) * 10).to_string()),
            // `OFF`, `INF`, or the time in seconds, one that can be set.
            (Cmd::Persistence, false) => {
                let arg = value()?;
                let time = if keyword("OFF", arg).is_some() {
                    None
                } else if keyword("INFinite", arg).is_some() {
                    Some(None)
                } else {
                    Some(Some(number(arg, &TIME, -3)?))
                };
                self.persistence = PERSISTENCE
                    .iter()
                    .position(|&t| t == time)
                    .ok_or(ILLEGAL_VALUE)?;
                Ok(None)
            }
            (Cmd::Persistence, true) => match PERSISTENCE[self.persistence] {
                None => word("OFF"),
                Some(None) => word("INF"),
                Some(Some(ms)) => text((ms / 1000).to_string()),
            },
            (Cmd::CursorMode, false) => {
                let arg = value()?;
                self.cursors.mode = CURSOR_MODES
                    .iter()
                    .position(|mode| keyword(mode, arg).is_some())
                    .ok_or(ILLEGAL_VALUE)?;
                Ok(None)
            }
            (Cmd::CursorMode, true) => word(
                CURSOR_MODES[self.cursors.mode].trim_end_matches(|c: char| c.is_ascii_lowercase()),
            ),
            // With the spectrum a cursor is of a frequency, in Hz, the
            // left edge of its column, and of a level, in dBV.
            (Cmd::CursorX(which), false) if settings.fft() => {
                let mhz = number(value()?, &FREQUENCY, -3)?;
                let axis = self.cursor_axis(now);
                self.cursors.x[which] = Cursors::frequency_column(mhz, &axis)?;
                Ok(None)
            }
            (Cmd::CursorX(which), true) if settings.fft() => {
                let axis = self.cursor_axis(now);
                text(Sci(self.cursors.frequencies(&axis)[which], -3).to_string())
            }
            (Cmd::CursorDeltaX, true) if settings.fft() => {
                let axis = self.cursor_axis(now);
                let [a, b] = self.cursors.frequencies(&axis);
                text(Sci(b - a, -3).to_string())
            }
            (Cmd::CursorY(which), false) if settings.fft() => {
                let cdb = number(value()?, &DECIBELS, -2)?;
                self.cursors.y[which] = Cursors::level_row(cdb, settings.fft_grid())?;
                Ok(None)
            }
            (Cmd::CursorY(which), true) if settings.fft() => {
                text(Sci(self.cursors.levels(settings.fft_grid())[which], -2).to_string())
            }
            (Cmd::CursorDeltaY, true) if settings.fft() => {
                let [a, b] = self.cursors.levels(settings.fft_grid());
                text(Sci(b - a, -2).to_string())
            }
            // A cursor is on a column or a row of the screen: the
            // nearest one.
            (Cmd::CursorX(which), false) => {
                self.cursors.x[which] = Cursors::column(number(value()?, &TIME, -12)?, &settings)?;
                Ok(None)
            }
            (Cmd::CursorX(which), true) => {
                text(Sci(self.cursors.times(&settings)[which], -12).to_string())
            }
            (Cmd::CursorY(which), false) => {
                self.cursors.y[which] = Cursors::row(
                    number(value()?, &VOLTS, -6)?,
                    &settings.channels[self.keys_channel],
                )?;
                Ok(None)
            }
            (Cmd::CursorY(which), true) => text(
                Sci(
                    self.cursors.voltages(&settings.channels[self.keys_channel])[which],
                    -6,
                )
                .to_string(),
            ),
            (Cmd::CursorDeltaX, true) => {
                let [a, b] = self.cursors.times(&settings);
                text(Sci(b - a, -12).to_string())
            }
            (Cmd::CursorDeltaY, true) => {
                let [a, b] = self.cursors.voltages(&settings.channels[self.keys_channel]);
                text(Sci(b - a, -6).to_string())
            }
            (Cmd::CursorSource, true) => text(format!("CHAN{}", self.keys_channel + 1)),
            // Nothing is saved.
            (Cmd::Storage, true) => word("blank,blank,blank,blank"),
            (Cmd::Stack, true) => word("20000"),
            // Of the channels that are on, with their inputs at 0 V: each
            // of them alone, which measures the two halves of its ADC as
            // well, then both.
            (Cmd::Zero, false) => {
                let output = self.output();
                let on: Vec<usize> = (0..2).filter(|&ch| settings.channels[ch].on).collect();
                let grounded = on.iter().all(|&ch| self.scope.grounded(ch, &output));
                if grounded {
                    for &ch in &on {
                        self.interleave[ch] = Some([[0; 2]; RATES]);
                    }
                }
                self.scope.forget();
                let takes = self.takes(ZERO_ALONE_TIME * on.len() as u32 + ZERO_BOTH_TIME);
                let result = if grounded {
                    Ok(None)
                } else {
                    Err(CALIBRATION_FAILED)
                };
                self.wait(Wait::Until(now + takes), Then::Finish(result), query);
                Ok(None)
            }
            (Cmd::ZeroClear, false) => {
                self.interleave = [None; 2];
                Ok(None)
            }
            (Cmd::ZeroInterleave, true) => {
                let found: Vec<String> = self
                    .interleave
                    .iter()
                    .flat_map(|ch| match ch {
                        Some(found) => found.as_flattened().iter().map(|&t| Some(t)).collect(),
                        None => vec![None; 2 * RATES],
                    })
                    .map(|tenths| match tenths {
                        Some(t) => format!(
                            "{}{}.{}",
                            if t < 0 { "-" } else { "" },
                            t.unsigned_abs() / 10,
                            t.unsigned_abs() % 10
                        ),
                        None => "NAN".to_string(),
                    })
                    .collect();
                text(found.join(","))
            }
            (Cmd::AutoScale, false) => {
                let (secs, output) = (self.secs(now), self.output());
                let found = self.scope.auto_set(secs, &output);
                let takes = self.takes(AUTO_SET_TIME);
                let result = if found { Ok(None) } else { Err(NO_SIGNAL) };
                self.wait(Wait::Until(now + takes), Then::Finish(result), query);
                Ok(None)
            }
            // The multimeter takes the place of the generator by itself.
            (Cmd::Mode, false) => {
                let arg = value()?;
                if keyword("DMM", arg).is_some() {
                    let takes = self.select_meter(now);
                    self.wait(Wait::Until(now + takes), Then::Nothing, query);
                } else if keyword("SCOPe", arg).is_some() {
                    self.suspend(now, false, false);
                } else if keyword("GENerator", arg).is_some() || keyword("AWG", arg).is_some() {
                    self.suspend(now, false, true);
                } else {
                    return Err(ILLEGAL_VALUE);
                }
                Ok(None)
            }
            (Cmd::Mode, true) => word(match (self.meter.on, self.generator_mode) {
                (true, _) => "DMM",
                (false, true) => "GEN",
                (false, false) => "SCOP",
            }),
            (Cmd::Wave, false) => {
                let arg = value()?;
                let &(_, wave) = WAVES
                    .iter()
                    .find(|(name, _)| keyword(name, arg).is_some())
                    .ok_or(ILLEGAL_VALUE)?;
                self.ask_generator(now, GeneratorSet::Wave(wave))?;
                Ok(None)
            }
            (Cmd::Wave, true) => {
                let wave = self.generator.wave;
                let name = WAVES.iter().find(|&&(_, w)| w == wave).map_or("", |w| w.0);
                word(name.trim_end_matches(|c: char| c.is_ascii_lowercase()))
            }
            // Voltages in mV, the others in percent.
            (Cmd::Generator(parameter), false) => {
                let number = match parameter {
                    Parameter::Amplitude | Parameter::Offset => number(value()?, &VOLTS, -3)?,
                    _ => number(value()?, &PERCENT, 0)?,
                };
                let number = i32::try_from(number).map_err(|_| OUT_OF_RANGE)?;
                self.ask_generator(now, GeneratorSet::Value(parameter, number))?;
                Ok(None)
            }
            (Cmd::Generator(parameter), true) => {
                let number = i64::from(self.generator.get(parameter));
                match parameter {
                    Parameter::Amplitude | Parameter::Offset => text(Sci(number, -3).to_string()),
                    _ => text(number.to_string()),
                }
            }
            (Cmd::Output, false) => {
                let output = on_off(value()?)?;
                self.ask_generator(now, GeneratorSet::Output(output))?;
                Ok(None)
            }
            (Cmd::Output, true) => flag(self.generator.output),
            (Cmd::Present, true) => flag(self.present()),
            (Cmd::Force, false) => {
                let force = on_off(value()?)?;
                self.ask_generator(now, GeneratorSet::Force(force))?;
                Ok(None)
            }
            (Cmd::Force, true) => flag(self.forced),
            (Cmd::Configure(function), false) => {
                let takes = self.set_function(now, function);
                self.wait(Wait::Until(now + takes), Then::Nothing, query);
                Ok(None)
            }
            (Cmd::Function, true) => word(self.meter.function.name()),
            (Cmd::Measure, true) => self.reading(now),
            (Cmd::Read, true) => {
                let frames = self.meter.frames(now);
                // Without the multimeter none comes, however long it is
                // waited for.
                let until = if self.meter.on {
                    now + READ_WAIT
                } else {
                    now + self.takes(READ_WAIT)
                };
                self.wait(Wait::Reading { frames, until }, Then::Reading, query);
                Ok(None)
            }
            (Cmd::Hold, false) => {
                let hold = on_off(value()?)?;
                if !self.meter.on {
                    return Err(CONFLICT);
                }
                self.meter.set_hold(now, hold);
                Ok(None)
            }
            (Cmd::Hold, true) => flag(self.meter.hold.is_some()),
            // Not without a reading to take for the reference.
            (Cmd::Relative, false) => {
                let relative = on_off(value()?)?;
                if relative && !matches!(self.meter.reading(now), Some(Some(_))) {
                    return Err(NO_DATA);
                }
                self.meter.set_relative(now, relative);
                Ok(None)
            }
            (Cmd::Relative, true) => flag(self.meter.relative),
            // As OpenOSC has it: how many readings, the least, the most,
            // the mean, the quantity, which is not told, and the number
            // of the last reading. The reading never changes: it is the
            // least, the most and the mean.
            (Cmd::Statistics, true) => {
                let count = self.meter.counted(now);
                let reading = match self.meter.reading(now) {
                    Some(Some((value, exponent))) if count > 0 => {
                        Sci(i64::from(value), exponent).to_string()
                    }
                    _ => "NAN".to_string(),
                };
                text(format!(
                    "{count},{reading},{reading},{reading},0,{}",
                    self.meter.sequence(now)
                ))
            }
            (Cmd::StatisticsReset, false) => {
                self.meter.uncounted = self.meter.taken(now);
                Ok(None)
            }
            (Cmd::Packet, true) => {
                if self.meter.taken(now) == 0 {
                    return Err(NO_DATA);
                }
                let frame = self.meter.frame();
                text(frame.iter().map(|byte| format!("{byte:02X}")).collect())
            }
            (Cmd::Beeper, false) => {
                self.beeper = on_off(value()?)?;
                Ok(None)
            }
            (Cmd::Beeper, true) => flag(self.beeper),
            _ => Err(UNDEFINED_HEADER),
        }
    }

    /// The reading of the multimeter as `MEAS?` answers it.
    fn reading(&self, now: Instant) -> Reply {
        let reading = match self.meter.reading(now).ok_or(NO_DATA)? {
            Some((value, exponent)) => Sci(i64::from(value), exponent).to_string(),
            None => OVERLOAD.to_string(),
        };
        Ok(Some(reading.into_bytes()))
    }

    /// Has the command that is executed wait for a capture other than
    /// the one numbered `than`.
    fn wait_fresh(&mut self, now: Instant, than: Option<u32>, what: Fresh, query: bool) {
        let until = self.fresh_until(now);
        self.wait(
            Wait::Fresh { than, until },
            Then::Fresh { than, what },
            query,
        );
    }

    /// Until when a capture is waited for: the time one takes, and a
    /// little more.
    fn fresh_until(&self, now: Instant) -> Instant {
        let capture_ps = self.scope.settings.sample_period() * DEPTH as u64;
        now + FRESH_PATIENCE + Duration::from_nanos(capture_ps / 1000)
    }

    /// Whether `WAV:SPEC?` after a `WAV:SNAP` when there was the capture
    /// numbered `snap` waits no more: there is a spectrum of a later one,
    /// or none to wait for.
    fn spectrum_after(&self, snap: u32) -> bool {
        self.scope.spectrum.sequence.wrapping_sub(snap) as i32 > 0
            || !self.scope.running
            || self.suspended()
            || !self.scope.settings.fft()
    }

    /// The frequencies along the screen for the cursors: while the scope
    /// runs, those of the settings, which the next spectrum has; while it
    /// is stopped, those of the capture that is held. The remote mode
    /// draws none.
    fn cursor_axis(&mut self, now: Instant) -> Axis {
        let settings = self.scope.settings;
        if self.scope.running || self.scope.remote {
            return settings.axis();
        }
        self.capture(now)
            .map_or(settings, |capture| capture.settings)
            .axis()
    }

    /// The spectrum that is shown, as `WAV:SPEC?` sends it, which is as
    /// OpenOSC does: a block with a line of the revision of the format,
    /// the channel, the number of bins, the frequency of a bin, that of
    /// the peak or `NAN`, volts to a count, the window and the number of
    /// spectra averaged (`MAX` for max hold), then the amplitude of each
    /// bin in counts from 0 Hz on, as float32.
    fn spectrum(&self) -> Reply {
        let now = self.scope.settings;
        if !now.fft() {
            return Err(CONFLICT);
        }
        let spectrum = &self.scope.spectrum;
        // None yet, or one of other settings.
        if !spectrum.of_now(&now) {
            return Err(NO_DATA);
        }
        // With the probes of now.
        let of = Settings {
            channels: now.channels,
            ..spectrum.of
        };
        let channel = of.spectrum_channel();
        // A frequency of `milli` thousandths of a bin, in nHz: the sample
        // rate is 10^12 / the period in ps.
        let per_bin = u128::from(of.sample_period()) * fft::POINTS as u128;
        let nano_hz = |milli: u32| (u128::from(milli) * 10u128.pow(18) / per_bin.max(1)) as i64;
        let bins = &spectrum.bins;
        let peak = fft::peak_of(|k| bins.level(k), fft::BINS, of.fft_window)
            .map_or("NAN".to_string(), |(milli, _)| {
                Sci(nano_hz(milli), -9).to_string()
            });
        let averaged = match of.fft_average {
            fft::MAX_HOLD => "MAX".to_string(),
            _ => bins.count().to_string(),
        };
        // A count is a 25th of a division.
        let volts = Sci(i64::from(of.channels[channel].division_mv()) * 40, -6);
        let mut bytes = format!(
            "1,CHAN{},{},{},{peak},{volts},{},{averaged}\n",
            channel + 1,
            fft::BINS,
            Sci(nano_hz(1000), -9),
            of.fft_window.name(),
        )
        .into_bytes();
        for k in 0..fft::BINS {
            bytes.extend(fft::amplitude_f32_bits(bins.level(k)).to_le_bytes());
        }
        Ok(Some(Self::block(&bytes)))
    }

    /// Has the command that is executed wait before the next one is.
    fn wait(&mut self, wait: Wait, then: Then, query: bool) {
        self.waiting = Some((wait, then, query));
    }

    /// No single sweep is being taken.
    fn swept(&self) -> bool {
        let single = self.scope.settings.trigger.sweep == Sweep::Single;
        !(self.scope.running && single) || self.suspended()
    }

    /// Something was sent after the line that is being executed.
    fn heard(&self) -> bool {
        let line_ends = self.units.iter().position(Option::is_none);
        !self.line.is_empty() || line_ends.is_some_and(|at| at + 1 < self.units.len())
    }

    /// Whether what a command waits for is there, and if not, when to
    /// look again at the latest.
    fn waited(&mut self, wait: &Wait, now: Instant) -> Result<(), Instant> {
        match *wait {
            Wait::Until(until) if now >= until => Ok(()),
            Wait::Until(until) => Err(until),
            Wait::Sweep { heard } => {
                if self.swept() || heard && self.heard() {
                    return Ok(());
                }
                // When the capture is complete, if it has its trigger.
                let complete = self.scope.complete_at().map(|secs| self.at(secs));
                Err(complete.unwrap_or(now + WAIT_PERIOD))
            }
            Wait::Fresh { than, until } => {
                if self.fresh(now, than).is_some() || now >= until {
                    return Ok(());
                }
                Err((now + FRESH_PERIOD).min(until))
            }
            Wait::Spectrum { snap, until } => {
                if self.spectrum_after(snap) || now >= until {
                    return Ok(());
                }
                Err((now + FRESH_PERIOD).min(until))
            }
            Wait::Reading { frames, until } => {
                if self.meter.frames(now) != frames || now >= until {
                    return Ok(());
                }
                let next = self.meter.since + FRAME_PERIOD * (frames + 1);
                Err(if self.meter.on {
                    next.min(until)
                } else {
                    until
                })
            }
        }
    }

    /// One command: a header, and after a space what it is given.
    fn unit(&mut self, now: Instant, unit: &str) {
        let (header, arg) = match unit.find(|c: char| c.is_ascii_whitespace()) {
            Some(at) => (&unit[..at], unit[at..].trim()),
            None => (unit, ""),
        };
        let header = header.strip_prefix(':').unwrap_or(header);
        let (header, query) = match header.strip_suffix('?') {
            Some(header) => (header, true),
            None => (header, false),
        };
        let result = match find(&COMMANDS, header) {
            // The first query of a capture after a `WAV:SNAP`.
            Some((
                Cmd::Preamble
                | Cmd::Data
                | Cmd::RawData
                | Cmd::Sequence
                | Cmd::WaveMeasure
                | Cmd::Item,
                _,
            )) if query && self.snapped.is_some() => {
                self.wait_fresh(now, self.snapped, Fresh::Unit(unit.to_string()), query);
                return;
            }
            Some((cmd, n)) => self.execute(now, cmd, n, query, arg),
            None => Err(UNDEFINED_HEADER),
        };
        // One that waits says what it came to when the wait is over,
        // unless it failed before it began to.
        if result.is_err() {
            self.waiting = None;
        }
        self.finish(result, query);
    }

    /// Executes what was written, as far as that can be done by now. When
    /// to look again, if a command waits for something.
    fn pump(&mut self) -> Option<Instant> {
        loop {
            let now = Instant::now();
            self.advance(now);
            if let Some((wait, then, query)) = self.waiting.take() {
                if let Err(again) = self.waited(&wait, now) {
                    self.waiting = Some((wait, then, query));
                    return Some(again);
                }
                match then {
                    Then::Nothing => {}
                    Then::Finish(result) => self.finish(result, query),
                    Then::OperationComplete if query => {
                        self.answer(if self.swept() { b"1" } else { b"0" });
                    }
                    Then::OperationComplete if self.swept() => {
                        self.esr |= ESR_OPERATION_COMPLETE;
                    }
                    Then::OperationComplete => {}
                    Then::Fresh { than, what } => {
                        let fresh = self.fresh(now, than);
                        if fresh == Some(Ok(())) {
                            self.snapped = None;
                        }
                        let result = match fresh {
                            Some(Ok(())) => match what {
                                Fresh::Frame => self.frame(now, None),
                                Fresh::Envelope(buckets) => self.frame(now, Some(buckets)),
                                Fresh::Unit(unit) => {
                                    self.unit(now, &unit);
                                    continue;
                                }
                            },
                            Some(Err(code)) => Err(code),
                            // The time is up: a normal sweep without a
                            // trigger ends so.
                            None => Err(NO_DATA),
                        };
                        self.finish(result, query);
                    }
                    Then::Spectrum { snap } => {
                        self.snapped = None;
                        let result = if self.spectrum_after(snap) {
                            self.spectrum()
                        } else {
                            Err(NO_DATA)
                        };
                        self.finish(result, query);
                    }
                    Then::Reading => {
                        let frames = match wait {
                            Wait::Reading { frames, .. } => frames,
                            _ => 0,
                        };
                        let result = if self.meter.frames(now) == frames {
                            Err(NO_DATA)
                        } else {
                            self.reading(now)
                        };
                        self.finish(result, query);
                    }
                }
            }
            match self.units.pop_front() {
                Some(Some(unit)) => self.unit(now, &unit),
                // The end of a line.
                Some(None) => {
                    if self.replied {
                        self.replies.push_back(b'\n');
                    }
                    self.replied = false;
                    self.losing.pop_front();
                }
                None => return None,
            }
        }
    }

    /// Takes a line that was written: its commands are executed in turn.
    fn take_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if std::mem::take(&mut self.too_long) {
            self.error(TOO_MUCH_DATA);
            return;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            self.error(INVALID_CHARACTER);
            return;
        };
        let before = self.units.len();
        for unit in text.split(';') {
            let unit = unit.trim();
            if !unit.is_empty() {
                self.units.push_back(Some(unit.to_string()));
            }
        }
        if self.units.len() != before {
            self.units.push_back(None);
            let lost = self
                .lose
                .iter()
                .position(|lose| text.contains(lose.as_str()));
            if let Some(lost) = lost {
                self.lose.remove(lost);
            }
            self.losing.push_back(lost.is_some());
        }
    }
}

/// The roll mode, which there is from 100 ms/div on.
fn set_roll(settings: &mut Settings, on: bool) -> Result<(), i16> {
    if on && settings.timebase < timebase::SCAN_FROM {
        return Err(CONFLICT);
    }
    if on {
        settings.view = View::Roll;
    } else if settings.roll() {
        settings.view = View::Yt;
    }
    Ok(())
}

/// A channel from the number in a header or in `CHAN<n>`; none is 1.
fn channel(number: usize) -> Result<usize, i16> {
    match number {
        0 | 1 => Ok(0),
        2 => Ok(1),
        _ => Err(SUFFIX_OUT_OF_RANGE),
    }
}

fn channel_arg(arg: &str) -> Result<usize, i16> {
    channel(keyword("CHANnel#", arg).ok_or(ILLEGAL_VALUE)?)
}

impl Write for VirtualScpi {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for &byte in buf {
            if byte == b'\n' {
                self.take_line();
            } else if self.line.len() < LINE {
                self.line.push(byte);
            } else {
                self.too_long = true;
            }
        }
        self.pump();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for VirtualScpi {
    /// What the device has to say, as far as it fits. If it has nothing
    /// yet, this waits for it, the time of [`Self::set_read_timeout`] at
    /// the most, and fails with [`io::ErrorKind::TimedOut`] then, as a
    /// serial port does.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let deadline = Instant::now() + self.read_timeout;
        loop {
            let again = self.pump();
            if !self.replies.is_empty() {
                let count = buf.len().min(self.replies.len());
                for (to, byte) in buf.iter_mut().zip(self.replies.drain(..count)) {
                    *to = byte;
                }
                return Ok(count);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            // Nothing comes before a command that waits is done; without
            // one, nothing comes at all.
            let until = again.map_or(deadline, |again| again.min(deadline));
            std::thread::sleep(
                until
                    .saturating_duration_since(now)
                    .max(Duration::from_micros(100)),
            );
        }
    }
}

#[cfg(test)]
mod tests;
