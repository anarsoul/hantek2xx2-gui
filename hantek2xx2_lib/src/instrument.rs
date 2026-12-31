//! The device: a Hantek 2xx2 with the hantek2xx2-fw firmware, as what can
//! be asked of it and told to it, in volts, seconds and hertz.
//!
//! A ZOYI ZT703S or ZT706S with OpenOSC is one too, as far as its scope
//! and its multimeter go: see [`Firmware`] and [`Capabilities`]. What it
//! does not have it refuses, with an error of its own. Its generator is not
//! for the methods here yet.
//!
//! [`Instrument`] sits on [`Scpi`], which sits on a serial port or on a TCP
//! connection. It keeps no
//! copy of what the device is set to: the keys of the device work during
//! remote control, and a query answers what is set now.

pub mod arbitrary;
mod capabilities;
mod openosc;

use std::io::{self, Read, Write};
use std::time::Duration;

use log::debug;
use thiserror::Error;

pub use capabilities::Capabilities;

use crate::scpi::{DeviceError, Frame, FrameChannel, Preamble, Replies, Scpi, ScpiError};
use crate::serial::{SerialError, SerialPort};
use crate::tcp::TcpPort;

/// What every reply but the slow ones comes within.
const TIMEOUT: Duration = Duration::from_secs(2);
/// The auto set takes up to 4 s.
const AUTO_SET_TIMEOUT: Duration = Duration::from_secs(8);
/// A function of the multimeter takes up to 2 s, and so does the mode.
const MODE_TIMEOUT: Duration = Duration::from_secs(5);
/// OpenOSC holds the line that sets a function of the multimeter until
/// the meter shows it, 8 s at the most.
const OPENOSC_DMM_TIMEOUT: Duration = Duration::from_secs(10);
/// `READ?` waits 2 s for a reading at the most.
const READING_TIMEOUT: Duration = Duration::from_secs(4);
/// Earlier versions of hantek2xx2-fw and OpenOSC wait with `WAV:FRAM?` for
/// the time a capture takes and 1 s more, and the reply has to come over
/// the port too: the timeout of a frame is that time and this. hantek2xx2-fw
/// answers within 1 s.
const FRAME_PATIENCE: Duration = Duration::from_secs(3);
/// How long the port has to be silent after a reply did not come in time,
/// for what comes late not to be taken for the next reply.
const QUIET: Duration = Duration::from_millis(200);
/// How long the auto set of OpenOSC is waited for. The document of the
/// firmware names no time.
const OPENOSC_AUTO_SET_TIMEOUT: Duration = Duration::from_secs(60);
/// The points of a capture of hantek2xx2-fw.
pub const DEPTH: usize = 3072;
/// From this time base on, in s/div, a capture is read in parts while it
/// is taken, and there is the roll mode.
const SCAN_FROM: f64 = 0.1;
/// Captures no longer than this are waited for with `WAV:FRAM?` itself:
/// see [`Instrument::captures_quickly`]. 2 ms/div is the slowest time base
/// of them, 61 ms.
const QUICK_CAPTURE: Duration = Duration::from_millis(100);
/// The samples before the trigger at the time bases below [`SCAN_FROM`]:
/// the half of a capture.
const PRE: f64 = 1536.0;
/// From [`SCAN_FROM`] on a capture begins this many samples left of the
/// screen, which is 12 divisions of 100 samples, and has this many before
/// the trigger at the least.
const SCAN_MARGIN: f64 = 32.0;
const SCAN_PRE_LEAST: f64 = 40.0;
/// From [`SCAN_FROM`] on the device has more of a capture four times a
/// second, and telling how much costs it a copy of a channel: it is not
/// to be asked much more often than that.
const PART_POLL: Duration = Duration::from_millis(50);
/// The bytes of the calibration record of the FPGA:
/// [`Instrument::calibration_record`].
pub const CALIBRATION_RECORD_LEN: usize = 768;
/// The error of OpenOSC for a part of a record that it has not.
const OUT_OF_RANGE: i32 = -222;
/// What `MEAS?` answers for a reading over the range.
const OVER_RANGE: f64 = 9.0e37;
/// The error of the device for a reading that is not there.
const NO_DATA: i32 = -230;

#[derive(Error, Debug)]
pub enum InstrumentError {
    #[error("{0}")]
    Serial(#[from] SerialError),

    #[error("{0}")]
    Scpi(#[from] ScpiError),

    #[error("cannot connect to {address}: {message}")]
    Connect { address: String, message: String },

    #[error(
        "the device is not an oscilloscope with the hantek2xx2-fw or OpenOSC firmware. It answers: {idn}"
    )]
    NotThisFirmware { idn: String },

    #[error("there is no channel {0}. The channels are 1 and 2")]
    NoChannel(u8),

    #[error("{0} is not supported")]
    NotSupported(String),

    #[error("the OpenOSC firmware of the device is too old. Install version 0.23.10 or later")]
    OldOpenOsc,
}

impl InstrumentError {
    /// The code of the error that the device reported, as `-221`, if
    /// that is what this is.
    pub fn code(&self) -> Option<i32> {
        match self {
            Self::Scpi(ScpiError::Device(error)) => Some(error.code),
            _ => None,
        }
    }
}

type Result<V> = std::result::Result<V, InstrumentError>;

/// Any of what a device is talked to through, for a program that has one
/// device and learns only as it runs which kind.
pub enum Port {
    Serial(SerialPort),
    Tcp(TcpPort),
}

impl Read for Port {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Serial(port) => port.read(buf),
            Self::Tcp(port) => port.read(buf),
        }
    }
}

impl Write for Port {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Serial(port) => port.write(buf),
            Self::Tcp(port) => port.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Serial(port) => port.flush(),
            Self::Tcp(port) => port.flush(),
        }
    }
}

impl Instrument<Port> {
    /// As [`Instrument::open`], for a device of any kind.
    pub fn open_any(path: Option<&str>) -> Result<Self> {
        let port = match path {
            Some(path) => SerialPort::open(path)?,
            None => SerialPort::open_first()?,
        };
        Self::new(Port::Serial(port))
    }

    /// As [`Instrument::connect`], for a device of any kind.
    pub fn connect_any(address: &str) -> Result<Self> {
        Self::new(Port::Tcp(tcp_port(address)?))
    }

    /// Whether the device is known to be gone without asking it: a network
    /// connection that was closed. A serial port tells only when it is
    /// used.
    pub fn is_closed(&self) -> bool {
        match self.scpi.port() {
            Port::Tcp(port) => port.is_closed(),
            Port::Serial(_) => false,
        }
    }
}

/// The firmwares that this knows. OpenOSC is that of the ZOYI ZT703S and
/// ZT706S; hantek2xx2-fw took its commands and its frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Firmware {
    Hantek2xx2,
    OpenOsc,
}

/// What `*IDN?` tells, and with OpenOSC `SYST:CAP?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub family: Firmware,
    /// `ZT703S`, `2C42`, `2C72`, `2D42`, `2D72`, or with an `x` for the digit that
    /// the device cannot tell without a serial number: `2Cx2`.
    pub model: String,
    /// The D models have a signal generator.
    pub generator: bool,
    /// 40 or 70, if the device can tell.
    pub bandwidth_mhz: Option<u32>,
    pub serial_number: Option<String>,
    pub firmware: String,
}

impl Identity {
    /// Whether it is the virtual device of hantek2xx2-fw, the firmware run
    /// on a computer: its serial number says so.
    pub fn is_virtual(&self) -> bool {
        let number = self.serial_number.as_deref();
        number.is_some_and(|number| number.starts_with("VIRTUAL"))
    }

    fn parse(idn: &str) -> Option<Self> {
        let mut fields = idn.trim().split(',');
        if fields.next()? != "hantek2xx2-fw" {
            return None;
        }
        let model = fields.next()?.to_string();
        let serial_number = fields.next()?;
        let firmware = fields.next()?.to_string();
        let mut letters = model.chars();
        let (generator, bandwidth_mhz) = match (letters.next(), letters.next(), letters.next()) {
            (Some('2'), Some(letter), Some(digit)) => (
                letter == 'D',
                match digit {
                    '4' => Some(40),
                    '7' => Some(70),
                    _ => None,
                },
            ),
            _ => (false, None),
        };
        Some(Self {
            family: Firmware::Hantek2xx2,
            model,
            generator,
            bandwidth_mhz,
            // `0` is a device without one.
            serial_number: (serial_number != "0").then(|| serial_number.to_string()),
            firmware,
        })
    }

    /// With OpenOSC `*IDN?` names a device that it behaves like, the
    /// `DS1052` or as a multimeter the `XDM1041`: the model is in
    /// `SYST:CAP?`, whose reply is `capabilities`.
    fn parse_openosc(idn: &str, capabilities: &str) -> Option<Self> {
        let mut fields = idn.trim().split(',').skip(2);
        let serial_number = fields.next()?.to_string();
        let firmware = fields.next()?.to_string();
        Some(Self {
            family: Firmware::OpenOsc,
            model: openosc::capability(capabilities, "MODEL")?.to_string(),
            // `PIN` is a square wave at a fixed level.
            generator: openosc::capability(capabilities, "GEN").is_some_and(|it| it != "PIN"),
            bandwidth_mhz: None,
            serial_number: (!serial_number.is_empty()).then_some(serial_number),
            firmware,
        })
    }
}

/// One of a few words of the device.
macro_rules! words {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident => $word:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// As the device names it.
            pub fn word(self) -> &'static str {
                match self {
                    $(Self::$variant => $word),+
                }
            }

            fn parse(word: &str) -> Option<Self> {
                match word {
                    $($word => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

words! {
    /// What the device is at the moment. The scope stands still in the
    /// other two.
    Mode { Scope => "SCOP", Multimeter => "DMM", Generator => "GEN" }
}
words! {
    Coupling { Dc => "DC", Ac => "AC", Ground => "GND" }
}
words! {
    /// Y-T, the roll mode, channel 2 against channel 1, or the spectrum
    /// of one channel, which hantek2xx2-fw has from its commit `12f3dc1`
    /// on. The device keeps it when it is turned off.
    TimeMode { Main => "MAIN", Roll => "ROLL", Xy => "XY", Fft => "FFT" }
}
words! {
    Sweep { Auto => "AUTO", Normal => "NORM", Single => "SING" }
}
words! {
    Slope { Rising => "POS", Falling => "NEG", Either => "RFAL" }
}
words! {
    TriggerState {
        Stopped => "STOP",
        /// Running, and no capture for the time one takes and 0.3 s more.
        Waiting => "WAIT",
        /// The last capture was triggered.
        Triggered => "TD",
        /// The last capture was taken without a trigger.
        Auto => "AUTO",
        /// The roll mode.
        Roll => "RUN",
    }
}
words! {
    /// The functions of the multimeter, by what `FUNC?` answers.
    DmmFunction {
        DcVolts => "VOLT:DC",
        AcVolts => "VOLT:AC",
        DcMillivolts => "MVOL:DC",
        Resistance => "RES",
        Continuity => "CONT",
        Diode => "DIOD",
        Capacitance => "CAP",
        DcAmperes => "CURR:DC",
        AcAmperes => "CURR:AC",
        DcMilliamperes => "MCUR:DC",
        AcMilliamperes => "MCUR:AC",
        /// OpenOSC only.
        AcMillivolts => "MVOL:AC",
        /// OpenOSC only, and chosen at the device.
        Temperature => "TEMP",
    }
}
words! {
    /// The arbitrary waveforms are in hantek2xx2-fw from its commit
    /// `c04f101` on, and can be chosen with the device's keys too.
    Waveform {
        Square => "SQU",
        Ramp => "RAMP",
        Sine => "SIN",
        Trapezoid => "TRAP",
        /// The one loaded with [`Instrument::set_arbitrary`]. Without one
        /// the output stays at the offset.
        Arbitrary => "ARB",
        /// The four slots: each plays the table saved in it with
        /// [`Instrument::save_arbitrary`], and its built-in shape while
        /// it holds none.
        Arb1 => "ARB1",
        Arb2 => "ARB2",
        Arb3 => "ARB3",
        Arb4 => "ARB4",
    }
}

impl Waveform {
    /// The slot, 1 to 4, of [`Waveform::Arb1`] to [`Waveform::Arb4`].
    pub fn slot(self) -> Option<usize> {
        match self {
            Self::Arb1 => Some(1),
            Self::Arb2 => Some(2),
            Self::Arb3 => Some(3),
            Self::Arb4 => Some(4),
            _ => None,
        }
    }
}

/// A channel as it is set. Voltages are at the tip of the probe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelSettings {
    pub on: bool,
    /// V/div.
    pub scale: f64,
    /// By how many volts 0 V is above the middle of the screen. The
    /// device keeps it in divisions: it changes with V/div.
    pub offset: f64,
    pub coupling: Coupling,
    /// The attenuation of the probe: see [`Capabilities::probes`].
    pub probe: u32,
    /// The bandwidth limit of 20 MHz.
    pub bandwidth_limit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TriggerSettings {
    /// 1 or 2.
    pub source: u8,
    pub slope: Slope,
    /// In volts. The device keeps it as a place on the screen: it changes
    /// with V/div and the offset of its channel.
    pub level: f64,
    pub sweep: Sweep,
}

/// The scope as it is set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScopeSettings {
    pub channels: [ChannelSettings; 2],
    /// s/div.
    pub time_scale: f64,
    /// The time of the middle of the screen, in s from the trigger.
    pub time_offset: f64,
    pub time_mode: TimeMode,
    /// Samples a second.
    pub sample_rate: f64,
    /// The highest sample rate with one channel on, in Sa/s: see
    /// [`Instrument::set_max_sample_rate`]. `None` where the device has no
    /// such setting.
    pub max_sample_rate: Option<f64>,
    /// Whether one channel that is on alone is sampled by both halves of
    /// the ADC in turn, at twice the rate: see
    /// [`Instrument::set_interleave`]. `None` where the device has no such
    /// setting.
    pub interleave: Option<bool>,
    pub trigger: TriggerSettings,
    pub state: TriggerState,
}

/// The generator as it is set, or of a model without one its test signal:
/// a square wave from 0 V to 2 V, of which the frequency and the duty
/// cycle can be set.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeneratorSettings {
    pub waveform: Waveform,
    /// In Hz.
    pub frequency: f64,
    /// The peak-to-peak voltage, in V: the signal goes half of it both
    /// ways from the offset.
    pub amplitude: f64,
    /// In V.
    pub offset: f64,
    /// Of the square wave, in percent.
    pub duty_cycle: f64,
    /// Of the ramp: the part of the period in which it rises, in percent.
    pub symmetry: f64,
    /// Of the trapezoid: the parts of the period in which it rises, stays
    /// high and falls, in percent.
    pub rise: f64,
    pub high: f64,
    pub fall: f64,
    pub output: bool,
}

/// The reading of the multimeter as its screen shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct DmmReading {
    /// What the four digits show as a number, without the decimal point;
    /// `None` over the range.
    pub digits: Option<u32>,
    /// The screen shows a minus sign. A reading of zero may have it.
    pub negative: bool,
    /// How many of the digits are after the decimal point.
    pub decimals: u32,
    /// The power of ten of the prefix of the unit: -3 for m, 6 for M.
    pub prefix: i32,
    /// How many digits the screen has: 4, with OpenOSC 5.
    pub places: u32,
    /// The screen shows the zeros before the first other digit: hantek2xx2-fw
    /// does, OpenOSC does not.
    pub leading_zeros: bool,
    /// `V`, `A`, `Ohm`, `F`, `Hz`, `%`, `°C` or empty.
    pub unit: String,
    /// `DC`, `AC`, `AUTO`, `HOLD`, `REL`, `DIOD`, `CONT`, `BAT`.
    pub flags: Vec<String>,
}

/// The statistics the multimeter keeps of its readings. Those over the
/// range are not counted, nor those that come while the reading is held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DmmStatistics {
    pub count: u32,
    /// Of the readings that were counted, in V, A, ohm or F; `None` if
    /// there are none.
    pub values: Option<DmmExtremes>,
    /// The number of the last reading, which is another for every new one.
    /// It stands while the reading is held, with OpenOSC not.
    pub sequence: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DmmExtremes {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
}

impl DmmStatistics {
    /// `<count>,<min>,<max>,<mean>,<quantity>,<sequence>`. The quantity is
    /// always 0.
    fn parse(reply: &str) -> Option<Self> {
        let fields: Vec<&str> = reply.split(',').map(str::trim).collect();
        let [count, min, max, mean, _, sequence] = fields[..] else {
            return None;
        };
        let count = count.parse().ok()?;
        let values = if count == 0 {
            None
        } else {
            Some(DmmExtremes {
                min: min.parse().ok()?,
                max: max.parse().ok()?,
                mean: mean.parse().ok()?,
            })
        };
        Some(Self {
            count,
            values,
            sequence: sequence.parse().ok()?,
        })
    }
}

impl DmmReading {
    fn parse(reply: &str) -> Option<Self> {
        let mut fields = reply.trim().split(',');
        let digits = fields.next()?.trim();
        let (negative, digits) = match digits.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, digits),
        };
        let digits = match digits {
            "OL" => None,
            number => Some(number.parse().ok()?),
        };
        let decimals = fields.next()?.trim().parse().ok()?;
        let prefix = fields.next()?.trim().parse().ok()?;
        let unit = fields.next()?.trim().to_string();
        let flags = fields
            .next()?
            .split_whitespace()
            .map(str::to_string)
            .collect();
        Some(Self {
            digits,
            negative,
            decimals,
            places: 4,
            leading_zeros: true,
            prefix,
            unit,
            flags,
        })
    }

    /// The reading in the unit without a prefix: V, A, ohm, F. `None`
    /// over the range.
    pub fn value(&self) -> Option<f64> {
        let digits = f64::from(self.digits?);
        // Divided, for 5012 with three decimals to be 5.012 and not a bit
        // more.
        let power = self.prefix - self.decimals as i32;
        let value = if power < 0 {
            digits / 10f64.powi(-power)
        } else {
            digits * 10f64.powi(power)
        };
        Some(if self.negative { -value } else { value })
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|f| f == flag)
    }
}

/// A number as it is sent: six digits are more than the device has
/// steps for, and more than that its reading of numbers may not take.
fn number(value: f64) -> String {
    format!("{value:.5e}")
}

fn on_off(on: bool) -> &'static str {
    if on { "ON" } else { "OFF" }
}

/// The fields of the reply to a line of several queries.
struct Fields<'a> {
    reply: &'a str,
    fields: std::str::Split<'a, char>,
}

impl<'a> Fields<'a> {
    fn new(reply: &'a str) -> Self {
        Self::split(reply, ';')
    }

    fn split(reply: &'a str, separator: char) -> Self {
        Self {
            reply,
            fields: reply.split(separator),
        }
    }

    fn unexpected(&self) -> InstrumentError {
        ScpiError::Unexpected {
            reply: self.reply.to_string(),
        }
        .into()
    }

    fn text(&mut self) -> Result<&'a str> {
        match self.fields.next() {
            Some(field) => Ok(field.trim()),
            None => Err(self.unexpected()),
        }
    }

    fn with<V>(&mut self, parse: impl FnOnce(&str) -> Option<V>) -> Result<V> {
        let field = self.text()?;
        parse(field).ok_or_else(|| self.unexpected())
    }

    fn number(&mut self) -> Result<f64> {
        self.with(|field| field.parse().ok().filter(|n: &f64| n.is_finite()))
    }

    fn flag(&mut self) -> Result<bool> {
        self.with(|field| match field {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        })
    }
}

/// A capture as far as it was taken. From 100 ms/div on, and in the roll
/// mode until it has all its points, a capture is read in parts while it
/// is taken: they have its number, and more points each. Another number
/// is another capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// The number of the capture: [`Frame::sequence`].
    pub sequence: u32,
    /// How many points of a channel there are, where that was asked:
    /// [`Instrument::held`] does not ask below 100 ms/div, where every
    /// capture is a whole one, nor OpenOSC, whose number alone tells a
    /// capture.
    pub points: Option<usize>,
}

impl Part {
    /// Whether this, which the device holds, is more than `read`, which
    /// was read of it: another capture, or another part of the same one.
    /// Where the points of one of them were not asked, the number alone
    /// tells: a capture that was read as a part is not another one after
    /// a faster time base was chosen.
    pub fn is_news(&self, read: &Part) -> bool {
        self.sequence != read.sequence
            || matches!((self.points, read.points), (Some(held), Some(read)) if held != read)
    }
}

/// What a slow capture without a trigger is placed by: see
/// [`Instrument::frame`].
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// The number of the capture that it was asked for.
    sequence: u32,
    roll: bool,
    time_offset: f64,
}

/// A device.
pub struct Instrument<T> {
    scpi: Scpi<T>,
    identity: Identity,
    /// How long a capture takes at the time base that was seen last: for
    /// how long to wait for a frame, not for what the device is set to.
    capture_time: Duration,
    /// That time base, in s/div.
    time_scale: f64,
    /// A reply did not come in time: what comes late is not the reply to
    /// what is asked next.
    stale: bool,
    /// What of a record OpenOSC sends with a frame, until something is set
    /// that may have changed the record.
    window: Option<openosc::Window>,
    /// The last frame of OpenOSC was of a record that rolls and is not as
    /// long as the screen yet.
    partial: bool,
    /// The multimeter of OpenOSC.
    meter: Option<openosc::meter::Meter>,
    /// What the last slow capture without a trigger was placed by.
    placement: Option<Placement>,
}

impl Instrument<SerialPort> {
    /// Opens the device at the serial port `path`, or without one the
    /// first that is found.
    pub fn open(path: Option<&str>) -> Result<Self> {
        let port = match path {
            Some(path) => SerialPort::open(path)?,
            None => SerialPort::open_first()?,
        };
        Self::new(port)
    }
}

/// A connection to `address`, `127.0.0.1:5025`.
fn tcp_port(address: &str) -> Result<TcpPort> {
    TcpPort::open(address).map_err(|error| InstrumentError::Connect {
        address: address.to_string(),
        message: error.to_string(),
    })
}

impl Instrument<TcpPort> {
    /// Connects to a device that answers SCPI on a TCP port at `address`,
    /// `127.0.0.1:5025`: the virtual device of hantek2xx2-fw, or a
    /// serial port that another computer has put on the network.
    pub fn connect(address: &str) -> Result<Self> {
        Self::new(tcp_port(address)?)
    }
}

impl<T: Read + Write> Instrument<T> {
    /// Takes a port that a device is at, and asks the device what it is.
    pub fn new(port: T) -> Result<Self> {
        let mut scpi = Scpi::new(port, TIMEOUT);
        // What a program before this one left unread, and a wait it left
        // the device in: a line ends that of `*OPC?`.
        scpi.send("")?;
        scpi.discard_input(QUIET)?;
        let idn = scpi.query("*IDN?")?;
        let mut meter = None;
        let identity = match Identity::parse(&idn) {
            Some(identity) => identity,
            None if idn.starts_with("OpenOSC,") => {
                scpi.set_replies(Replies::Separate);
                let capabilities = scpi.query("SYST:CAP?")?;
                let identity = Identity::parse_openosc(&idn, &capabilities)
                    .ok_or(InstrumentError::OldOpenOsc)?;
                if openosc::capability(&capabilities, "CHAN") == Some("1") {
                    // The ZT702S.
                    let model = format!("the {} with its one channel", identity.model);
                    return Err(InstrumentError::NotSupported(model));
                }
                let counts = openosc::capability(&capabilities, "DMM");
                meter = Some(openosc::meter::Meter::of(counts));
                identity
            }
            None => return Err(InstrumentError::NotThisFirmware { idn }),
        };
        // The errors of before are not of this program.
        scpi.errors()?;
        let mut instrument = Self {
            scpi,
            identity,
            capture_time: Duration::ZERO,
            time_scale: 0.0,
            stale: false,
            window: None,
            partial: false,
            meter,
            placement: None,
        };
        // OpenOSC as a multimeter has no scope to ask, and is asked before
        // a frame.
        if !instrument.is_openosc() {
            // The device keeps the range of points from one program to
            // the next, and a frame has only the points in it: those of
            // a whole capture are 3072 only with the whole range.
            instrument.command(&format!("WAV:STAR 1;WAV:STOP {DEPTH}"))?;
            let time_scale = instrument.query_number("TIM:SCAL?")?;
            instrument.saw_time_scale(time_scale);
        }
        Ok(instrument)
    }

    fn is_openosc(&self) -> bool {
        self.identity.family == Firmware::OpenOsc
    }

    /// What the scope can be set to.
    pub fn capabilities(&self) -> &'static Capabilities {
        Capabilities::of(self.identity.family)
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The client underneath, for what this has no method for.
    pub fn scpi(&mut self) -> &mut Scpi<T> {
        &mut self.scpi
    }

    pub fn into_port(self) -> T {
        self.scpi.into_port()
    }

    /// A capture is 3072 samples, of which 100 are a division down to
    /// 500 ns/div. Faster than that it is shorter still.
    fn saw_time_scale(&mut self, seconds: f64) {
        let capture = if self.is_openosc() {
            // A record is the screen at the slow time bases, and a quarter
            // of its time is waited for more: 250 s at the most.
            (seconds * openosc::TIME_DIVISIONS * 1.25).clamp(0.0, 250.0)
        } else {
            (seconds * DEPTH as f64 / 100.0).clamp(0.0, 20_000.0)
        };
        self.capture_time = Duration::from_secs_f64(capture);
        self.time_scale = seconds;
    }

    /// Does `ask` with the client. After a reply that did not come in
    /// time, the port is listened to first until it is silent.
    fn ask<V>(
        &mut self,
        ask: impl FnOnce(&mut Scpi<T>) -> std::result::Result<V, ScpiError>,
    ) -> Result<V> {
        if self.stale {
            self.scpi.discard_input(QUIET)?;
            self.stale = false;
        }
        let result = ask(&mut self.scpi);
        if matches!(result, Err(ScpiError::Timeout)) {
            self.stale = true;
        }
        Ok(result?)
    }

    fn command(&mut self, line: &str) -> Result<()> {
        self.window = None;
        self.ask(|scpi| scpi.command(line))
    }

    fn command_within(&mut self, line: &str, timeout: Duration) -> Result<()> {
        self.window = None;
        self.ask(|scpi| scpi.command_within(line, timeout))
    }

    fn query_number(&mut self, line: &str) -> Result<f64> {
        self.ask(|scpi| scpi.query_f64(line))
    }

    fn query_flag(&mut self, line: &str) -> Result<bool> {
        self.ask(|scpi| scpi.query_bool(line))
    }

    fn query_word<V>(&mut self, line: &str, parse: impl FnOnce(&str) -> Option<V>) -> Result<V> {
        let reply = self.ask(|scpi| scpi.query_text(line))?;
        parse(reply.trim()).ok_or_else(|| ScpiError::Unexpected { reply }.into())
    }

    /// The reply to a line of several queries. One that failed has `NAN`
    /// in its place: the error of the device is returned then.
    fn query_line(&mut self, line: &str) -> Result<String> {
        let reply = self.ask(|scpi| scpi.query(line))?;
        if reply.split(';').any(|field| field.trim() == "NAN")
            && let Some(error) = self.ask(|scpi| scpi.next_error())?
        {
            // What else there is belongs to the same line.
            self.ask(|scpi| scpi.errors())?;
            return Err(ScpiError::Device(error).into());
        }
        Ok(reply)
    }

    fn channel(channel: u8) -> Result<u8> {
        match channel {
            1 | 2 => Ok(channel),
            other => Err(InstrumentError::NoChannel(other)),
        }
    }

    // The whole device.

    pub fn mode(&mut self) -> Result<Mode> {
        self.query_word("SYST:MODE?", Mode::parse)
    }

    /// Chooses what the device is. The scope stands still in the other
    /// two modes.
    ///
    /// OpenOSC is another USB device as a multimeter than as a scope, and
    /// leaves the port to become it, but for the parallel mode, which this
    /// turns on for that: see [`Self::set_parallel`]. Nothing is sent if
    /// the mode is that already.
    pub fn set_mode(&mut self, mode: Mode) -> Result<()> {
        if self.is_openosc() {
            if self.mode()? == mode {
                return Ok(());
            }
            if !self.parallel()? {
                self.set_parallel(true)?;
            }
        }
        self.command_within(&format!("SYST:MODE {}", mode.word()), MODE_TIMEOUT)
    }

    /// The parallel mode of OpenOSC: the scope, the multimeter and the
    /// generator answer whichever of them the device shows, and the port
    /// stays when that changes.
    pub fn parallel(&mut self) -> Result<bool> {
        self.query_flag("SYST:PAR?")
    }

    /// Off while the device is in another mode than when it was turned on,
    /// it leaves the port.
    pub fn set_parallel(&mut self, on: bool) -> Result<()> {
        self.command_within(&format!("SYST:PAR {}", on_off(on)), MODE_TIMEOUT)
    }

    pub fn remote(&mut self) -> Result<bool> {
        self.query_flag("SYST:REM?")
    }

    /// The remote mode: the device does not draw the traces and locks its
    /// keys, and gives more frames a second. It ends when the port is
    /// closed.
    ///
    /// With OpenOSC this does nothing. `SYST:REM` is another thing there,
    /// `USB Remote`, which the user turns on at the device: it has USB only
    /// at the clock of that mode, so turning it off may end the connection.
    pub fn set_remote(&mut self, on: bool) -> Result<()> {
        if self.is_openosc() {
            return Ok(());
        }
        self.command(&format!("SYST:REM {}", on_off(on)))
    }

    /// The errors the device has in its queue, oldest first, as code and
    /// text. They are taken out of it.
    pub fn errors(&mut self) -> Result<Vec<(i32, String)>> {
        let errors = self.ask(|scpi| scpi.errors())?;
        Ok(errors
            .into_iter()
            .map(|error| (error.code, error.message))
            .collect())
    }

    // The scope.

    /// Everything the scope is set to, and its state.
    pub fn scope_settings(&mut self) -> Result<ScopeSettings> {
        if self.is_openosc() {
            let settings = openosc::settings(&self.query_line(openosc::SETTINGS)?)?;
            self.saw_time_scale(settings.time_scale);
            return Ok(settings);
        }
        let mut channels = Vec::with_capacity(2);
        for n in 1..=2 {
            let reply = self.query_line(&format!(
                "CHAN{n}:DISP?;CHAN{n}:SCAL?;CHAN{n}:OFFS?;CHAN{n}:COUP?;CHAN{n}:PROB?;CHAN{n}:BWL?"
            ))?;
            let mut fields = Fields::new(&reply);
            channels.push(ChannelSettings {
                on: fields.flag()?,
                scale: fields.number()?,
                offset: fields.number()?,
                coupling: fields.with(Coupling::parse)?,
                probe: fields.with(|field| field.parse().ok())?,
                bandwidth_limit: fields.with(|field| match field {
                    "20M" => Some(true),
                    "OFF" => Some(false),
                    _ => None,
                })?,
            });
        }
        // Two lines: one has 128 characters at the most.
        let time =
            self.query_line("TIM:SCAL?;TIM:OFFS?;TIM:MODE?;ACQ:SRAT?;ACQ:SRAT:MAX?;ACQ:INT?")?;
        let mut fields = Fields::new(&time);
        let (time_scale, time_offset, time_mode, sample_rate, max_sample_rate, interleave) = (
            fields.number()?,
            fields.number()?,
            fields.with(TimeMode::parse)?,
            fields.number()?,
            fields.number()?,
            fields.flag()?,
        );
        let reply =
            self.query_line("TRIG:EDGE:SOUR?;TRIG:EDGE:SLOP?;TRIG:EDGE:LEV?;TRIG:SWE?;TRIG:STAT?")?;
        let mut fields = Fields::new(&reply);
        let settings = ScopeSettings {
            channels: [channels[0], channels[1]],
            time_scale,
            time_offset,
            time_mode,
            sample_rate,
            max_sample_rate: Some(max_sample_rate),
            interleave: Some(interleave),
            trigger: TriggerSettings {
                source: fields.with(|field| match field {
                    "CHAN1" => Some(1),
                    "CHAN2" => Some(2),
                    _ => None,
                })?,
                slope: fields.with(Slope::parse)?,
                level: fields.number()?,
                sweep: fields.with(Sweep::parse)?,
            },
            state: fields.with(TriggerState::parse)?,
        };
        self.saw_time_scale(settings.time_scale);
        Ok(settings)
    }

    pub fn trigger_state(&mut self) -> Result<TriggerState> {
        if self.is_openosc() {
            // What `RUN` is depends on the settings there.
            return Ok(self.scope_settings()?.state);
        }
        self.query_word("TRIG:STAT?", TriggerState::parse)
    }

    /// Turns a channel on or off. One is always on, and turning off the
    /// one the trigger is on moves the trigger to the other.
    pub fn set_channel_on(&mut self, channel: u8, on: bool) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:DISP {}", on_off(on)))
    }

    /// Sets V/div at the tip of the probe, to the nearest step of 1, 2,
    /// 5; OpenOSC refuses what is no step of its own. The offset and the
    /// trigger level stay where they are on the screen: set them after
    /// this.
    pub fn set_scale(&mut self, channel: u8, volts: f64) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:SCAL {}", number(volts)))
    }

    /// Sets by how many volts 0 V is above the middle of the screen, 4
    /// divisions each way.
    pub fn set_offset(&mut self, channel: u8, volts: f64) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:OFFS {}", number(volts)))
    }

    pub fn set_coupling(&mut self, channel: u8, coupling: Coupling) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:COUP {}", coupling.word()))
    }

    /// Sets the attenuation of the probe: see [`Capabilities::probes`]. All
    /// voltages of the channel are multiplied by it.
    pub fn set_probe(&mut self, channel: u8, ratio: u32) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:PROB {ratio}"))
    }

    pub fn set_bandwidth_limit(&mut self, channel: u8, on: bool) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("CHAN{n}:BWL {}", if on { "20M" } else { "OFF" }))
    }

    /// Sets the time base in s/div, to the nearest step: see
    /// [`Capabilities::time_scales`]. OpenOSC refuses what is beyond them.
    pub fn set_time_scale(&mut self, seconds: f64) -> Result<()> {
        self.command(&format!("TIM:SCAL {}", number(seconds)))?;
        // The slower of the two until a frame tells: a time base out of
        // the range is set to its end, not refused.
        let before = self.capture_time;
        self.saw_time_scale(seconds.clamp(5e-9, 500.0));
        self.capture_time = self.capture_time.max(before);
        Ok(())
    }

    /// Sets the time of the middle of the screen in s from the trigger,
    /// 9 divisions each way, with OpenOSC 5.
    pub fn set_time_offset(&mut self, seconds: f64) -> Result<()> {
        // OpenOSC reads some numbers a last bit of a float too large, and
        // refuses them at the very end: 50 ns at 10 ns/div. It has a
        // thousand places for the trigger, and this is the same one.
        let seconds = if self.is_openosc() {
            seconds * (1.0 - 1e-5)
        } else {
            seconds
        };
        self.command(&format!("TIM:OFFS {}", number(seconds)))
    }

    /// The roll mode needs 100 ms/div or slower. X-Y turns both channels
    /// on. The spectrum turns off the channel that the keys of the device
    /// do not act on, or the other one if that is off, and turning that
    /// one on again goes back to Y-T. The captures are the samples in
    /// every mode; the spectrum takes time of the device's processor,
    /// which then sends fewer of them: 39 frames a second of one channel at
    /// 10 us/div against 50 in Y-T.
    ///
    /// OpenOSC has no X-Y, and rolls by itself with the auto sweep at
    /// 200 ms/div or slower, if it is let: this lets it or not, at any time
    /// base.
    pub fn set_time_mode(&mut self, mode: TimeMode) -> Result<()> {
        if self.is_openosc() && matches!(mode, TimeMode::Main | TimeMode::Roll) {
            return self.command(&format!("ACQ:ROLL {}", on_off(mode == TimeMode::Roll)));
        }
        self.command(&format!("TIM:MODE {}", mode.word()))
    }

    /// Sets the highest sample rate with one channel on, in Sa/s: the
    /// fastest of [`Capabilities::max_sample_rates`] that is not above
    /// `rate`, the slowest if all are. With two channels on each has half
    /// of it. 250 MSa/s is above the rated speed of the ADC of every
    /// device, which skips some codes then: flat parts of a signal show
    /// spikes of 2 or 3 counts. The others are for the grades of the
    /// AD9288, of 100, 80 and 40 MSa/s for each half, and the time bases
    /// that would be faster get fewer points. The device keeps the setting
    /// when it is turned off.
    pub fn set_max_sample_rate(&mut self, rate: f64) -> Result<()> {
        // In whole Sa/s, rounded up: the firmware takes the fastest that
        // is not above what it reads, and 142.9 MSa/s is 1e9 / 7. What
        // `ACQ:SRAT:MAX?` answers, seven digits cut off, sets the same
        // from its commit `ab0335d` on.
        self.command(&format!("ACQ:SRAT:MAX {}", rate.max(0.0).ceil() as u64))
    }

    /// Below 1 us/div a channel that is on alone is sampled by both halves
    /// of the ADC in turn, at twice the rate, unless this is off: see
    /// [`Capabilities::interleave`]. The gains of the two halves differ by
    /// 1 to 8 %, which puts an image of the signal into the spectrum at
    /// half the sample rate less the signal's frequency, 36 to 45 dB below
    /// it. Off, one half samples the channel, at the rate of two channels
    /// on, without the image. The device keeps the setting when it is
    /// turned off.
    pub fn set_interleave(&mut self, on: bool) -> Result<()> {
        self.command(&format!("ACQ:INT {}", on_off(on)))
    }

    pub fn set_trigger_source(&mut self, channel: u8) -> Result<()> {
        let n = Self::channel(channel)?;
        self.command(&format!("TRIG:EDGE:SOUR CHAN{n}"))
    }

    pub fn set_trigger_slope(&mut self, slope: Slope) -> Result<()> {
        self.command(&format!("TRIG:EDGE:SLOP {}", slope.word()))
    }

    /// Sets the trigger level in volts, 4 divisions each way from the
    /// middle of the screen at the V/div and the offset of its channel.
    pub fn set_trigger_level(&mut self, volts: f64) -> Result<()> {
        self.command(&format!("TRIG:EDGE:LEV {}", number(volts)))
    }

    /// The single sweep starts one: as [`Self::single`].
    pub fn set_sweep(&mut self, sweep: Sweep) -> Result<()> {
        self.command(&format!("TRIG:SWE {}", sweep.word()))
    }

    pub fn run(&mut self) -> Result<()> {
        self.command("RUN")
    }

    pub fn stop(&mut self) -> Result<()> {
        self.command("STOP")
    }

    /// Starts a single sweep: one capture, then the scope stops. The
    /// sweep stays single until it is set to auto or normal.
    pub fn single(&mut self) -> Result<()> {
        self.command("SING")
    }

    /// Has the scope take a capture without a trigger, where the normal
    /// or the single sweep waits for one. Not while it is stopped.
    pub fn force_trigger(&mut self) -> Result<()> {
        self.command("TFOR")
    }

    /// Finds V/div, the offset, the time base and the trigger for the
    /// signals at the inputs. It takes up to 4 s. With no signal nothing
    /// changes and the device reports the error 100.
    ///
    /// OpenOSC does not tell whether it found a signal.
    pub fn auto_set(&mut self) -> Result<()> {
        if self.is_openosc() {
            // It is done later than the command there.
            self.command("AUT")?;
            let done = self.ask(|scpi| {
                let reply = scpi.query_within("*OPC?", OPENOSC_AUTO_SET_TIMEOUT)?;
                Ok((reply, scpi.next_error()?))
            })?;
            return match done {
                (_, Some(error)) => Err(ScpiError::Device(error).into()),
                (reply, None) if reply.trim() == "1" => Ok(()),
                (reply, None) => Err(ScpiError::Unexpected { reply }.into()),
            };
        }
        self.command_within("AUT", AUTO_SET_TIMEOUT)
    }

    /// One capture, all channels that are on, or none if the device has
    /// nothing new: ask again.
    ///
    /// While the scope runs this waits for a capture that was not given
    /// yet, or for more points of the last one, 0.9 s at the most, as it
    /// does with the normal sweep while no trigger comes. While the scope
    /// is stopped it gives the capture that is held, every time, and none
    /// if there is none. From 100 ms/div on and in the roll mode a frame
    /// is what there is of the capture, with fewer points than 3072.
    ///
    /// Earlier versions of hantek2xx2-fw, and OpenOSC, wait for the time
    /// a capture takes and 1 s more, and fail with the error -230 of the
    /// device where hantek2xx2-fw gives none.
    ///
    /// The first frame after a setting changed may be a capture of
    /// before: its preambles and the channels it has tell what it was
    /// taken with.
    ///
    /// OpenOSC has records of up to 524288 samples. Of those this reads the
    /// screen and some of what is beside it, 4096 samples a channel at the
    /// most; where the screen has more, the points are the lowest and the
    /// highest sample of each of up to 2048 stretches: see
    /// [`crate::scpi::FrameChannel::highs`].
    pub fn frame(&mut self) -> Result<Option<Frame>> {
        self.read_frame(false)
    }

    /// As [`Self::frame`], and has the device asked for the next capture
    /// while this one comes, which the next call of either gives. To be
    /// used while captures come quickly ([`Self::captures_quickly`]);
    /// OpenOSC is not asked ahead. Anything else that is asked first waits
    /// for that capture and drops it: see [`Self::frame_is_coming`].
    pub fn frame_and_next(&mut self) -> Result<Option<Frame>> {
        self.read_frame(true)
    }

    /// Whether the device was asked for a capture that was not read.
    pub fn frame_is_coming(&self) -> bool {
        self.scpi.frame_is_coming()
    }

    fn read_frame(&mut self, next: bool) -> Result<Option<Frame>> {
        if self.is_openosc() {
            return self.openosc_frame();
        }
        let timeout = self.capture_time + FRAME_PATIENCE;
        let read = self.ask(|scpi| match next {
            true => scpi.query_frame_and_next(timeout),
            false => scpi.query_frame_within(timeout),
        })?;
        let Some(mut frame) = read else {
            return Ok(None);
        };
        // A key of the device may have changed the time base.
        if let Some(channel) = frame.channels.first() {
            let seconds = channel.preamble.x_increment * 100.0;
            if seconds.is_finite() && seconds > 0.0 {
                self.saw_time_scale(seconds);
            }
        }
        self.place_untriggered(&mut frame)?;
        Ok(Some(frame))
    }

    /// Whether the roll mode is on and where the middle of the screen
    /// is, for the capture `sequence`. A change of either begins another
    /// capture, so they are asked once for each: a capture that is read
    /// again after they changed, as the one that a stopped scope holds,
    /// stays where it was.
    ///
    /// The device does not tell what a capture was taken with: one that
    /// was taken before the settings changed and is read only after is
    /// placed by the new ones.
    fn placement(&mut self, sequence: u32) -> Result<Placement> {
        let last = self.placement;
        if let Some(last) = last
            && last.sequence == sequence
        {
            return Ok(last);
        }
        let asked = self.query_line("ACQ:ROLL?;TIM:OFFS?").and_then(|reply| {
            let mut fields = Fields::new(&reply);
            Ok((fields.flag()?, fields.number()?))
        });
        match (asked, last) {
            (Ok((roll, time_offset)), _) => {
                let placement = Placement {
                    sequence,
                    roll,
                    time_offset,
                };
                self.placement = Some(placement);
                Ok(placement)
            }
            (Err(error @ InstrumentError::Scpi(ScpiError::Io(_))), _) | (Err(error), None) => {
                Err(error)
            }
            // The frame was read and does not come again while the scope
            // runs: it is not lost for this, but placed as the one
            // before, and the next one asks again.
            (Err(error), Some(last)) => {
                debug!("can not ask where a capture is to be placed: {error}");
                Ok(last)
            }
        }
    }

    /// Gives a capture that was taken without a trigger the times that it
    /// is shown at. The device counts them from its first point, an x
    /// origin of 0: in the roll mode, and in the auto sweep when no
    /// trigger came. One with a trigger never begins at it. The points
    /// are placed as if the trigger was where it is set to be, which is
    /// where the screen of the device has them, and in the roll mode so
    /// that the newest is one interval before 0.
    fn place_untriggered(&mut self, frame: &mut Frame) -> Result<()> {
        let Some(first) = frame.channels.first().map(|channel| channel.preamble) else {
            return Ok(());
        };
        let increment = first.x_increment;
        if first.x_origin != 0.0 || !increment.is_finite() || increment <= 0.0 {
            return Ok(());
        }
        let time_scale = increment * 100.0;
        let origin = if time_scale < SCAN_FROM * (1.0 - 1e-6) {
            -PRE * increment
        } else {
            let Placement {
                roll, time_offset, ..
            } = self.placement(frame.sequence)?;
            if roll {
                -(first.points as f64) * increment
            } else {
                // The left edge of the screen is six divisions before its
                // middle.
                let begins = time_offset - 6.0 * time_scale - SCAN_MARGIN * increment;
                begins.min(-SCAN_PRE_LEAST * increment)
            }
        };
        for channel in &mut frame.channels {
            if channel.preamble.x_origin == 0.0 {
                channel.preamble.x_origin = origin;
            }
        }
        Ok(())
    }

    /// Whether `frame`, the last that [`Self::frame`] gave, is a whole
    /// capture and not a part of one that is still taken.
    pub fn is_complete(&self, frame: &Frame) -> bool {
        if self.is_openosc() {
            return !self.partial;
        }
        let whole = |channel: &FrameChannel| channel.points.len() >= DEPTH;
        frame.channels.iter().all(whole)
    }

    fn openosc_frame(&mut self) -> Result<Option<Frame>> {
        let mut window = self.openosc_window()?;
        let mut read = self.openosc_read();
        // The record got shorter, by a key of the device.
        if matches!(&read, Err(error) if error.code() == Some(OUT_OF_RANGE)) {
            self.window = None;
            window = self.openosc_window()?;
            read = self.openosc_read();
        }
        let Some(mut frame) = read? else {
            return Ok(None);
        };
        self.partial = !window.fills_the_screen();
        for channel in &mut frame.channels {
            channel.sample_interval = window.interval();
            let preamble = &mut channel.preamble;
            let (points, increment) = (preamble.points, preamble.x_increment);
            preamble.x_origin = window.origin(points, increment, preamble.x_origin);
            if !window.matches(increment, preamble.x_origin) {
                self.window = None;
            }
        }
        Ok(Some(frame))
    }

    /// One frame, and lets go of it: the device keeps the capture for who
    /// read it else, and has its memory for another only after 10 s.
    fn openosc_read(&mut self) -> Result<Option<Frame>> {
        let timeout = self.capture_time + FRAME_PATIENCE;
        self.ask(|scpi| {
            let frame = scpi.query_frame_within(timeout);
            if !matches!(frame, Err(ScpiError::Timeout | ScpiError::Io(_))) {
                scpi.send("WAV:SNAP")?;
            }
            frame
        })
    }

    /// The part of the record that is read, which the device is told if it
    /// may be another than before. While it rolls that is so each time.
    fn openosc_window(&mut self) -> Result<openosc::Window> {
        if let Some(window) = self.window
            && !window.rolls()
        {
            return Ok(window);
        }
        let reply = self.query_line(
            "TIM:SCAL?;TIM:OFFS?;ACQ:SRAT?;ACQ:MDEP?;ACQ:ROLL?;TRIG:SWE?;TRIG:STAT?;CHAN1:DISP?",
        )?;
        let mut fields = Fields::new(&reply);
        let (time_scale, time_offset) = (fields.number()?, fields.number()?);
        let (rate, samples) = (fields.number()?, fields.number()?);
        let roll = fields.flag()?;
        let sweep = fields.with(Sweep::parse)?;
        let stopped = fields.with(TriggerState::parse)? == TriggerState::Stopped;
        let channel = if fields.flag()? { 1 } else { 2 };
        self.saw_time_scale(time_scale);
        let mut record = openosc::Record {
            samples: samples as u32,
            interval: 1.0 / rate,
            time_scale,
            time_offset,
            roll: openosc::rolls(roll, time_scale, sweep) && !stopped,
        };
        if stopped || record.roll {
            // The record that is held may be of other settings, and one
            // that rolls has what samples there are yet.
            self.ask(|scpi| scpi.command(&format!("WAV:SOUR CHAN{channel};WAV:POIN 0")))?;
            let preamble = self.query_word("WAV:PRE?", Preamble::parse)?;
            record.samples = preamble.points as u32;
            record.interval = preamble.x_increment;
        }
        if record.samples == 0 || !record.interval.is_finite() || record.interval <= 0.0 {
            return Err(ScpiError::Unexpected { reply }.into());
        }
        let window = openosc::Window::of(record);
        self.command(&window.line())?;
        self.window = Some(window);
        Ok(window)
    }

    /// The capture that the scope holds, as far as it was taken. It tells
    /// without waiting whether [`Self::frame`] has something new: another
    /// capture, or more points of the one that [`Self::part`] tells of the
    /// last frame, by [`Part::is_news`]. Not to be asked again before
    /// [`Self::held_pause`] is over.
    pub fn held(&mut self) -> Result<Part> {
        let number = |reply: String| -> Result<u32> {
            let parsed = reply.trim().parse();
            parsed.map_err(|_| ScpiError::Unexpected { reply }.into())
        };
        if self.is_openosc() {
            // `WAV:SEQ?` of OpenOSC has the device keep the capture it
            // tells the number of, and tells the same one from then on.
            let sequence = number(self.ask(|scpi| scpi.query_text("ACQ:FRAM?"))?)?;
            return Ok(Part {
                sequence,
                points: None,
            });
        }
        // Below that every capture is a whole one. The one that a
        // stopped scope holds may be of a slower time base and a part:
        // its number tells it.
        if !self.reads_parts() {
            let sequence = number(self.ask(|scpi| scpi.query_text("WAV:SEQ?"))?)?;
            return Ok(Part {
                sequence,
                points: None,
            });
        }
        // The device tells how many points there are in the preamble of
        // a channel only, and only of one that is on.
        let reply = self.query_line("WAV:SEQ?;CHAN1:DISP?")?;
        let mut fields = Fields::new(&reply);
        let sequence = number(fields.text()?.to_string())?;
        let channel = if fields.flag()? { 1 } else { 2 };
        self.ask(|scpi| scpi.command(&format!("WAV:SOUR CHAN{channel}")))?;
        let points = match self.query_word("WAV:PRE?", Preamble::parse) {
            Ok(preamble) => preamble.points,
            Err(error) if error.code() == Some(NO_DATA) => 0,
            Err(error) => return Err(error),
        };
        Ok(Part {
            sequence,
            points: Some(points),
        })
    }

    /// Whether captures come in parts at the time base that was seen
    /// last.
    fn reads_parts(&self) -> bool {
        !self.is_openosc() && self.time_scale >= SCAN_FROM * (1.0 - 1e-6)
    }

    /// Whether captures are short at the time base that was seen last, so
    /// that [`Self::frame`] can be asked at once for the next one while
    /// they come: hantek2xx2-fw waits for it by itself. OpenOSC waits
    /// longer when none comes, and is to be asked with [`Self::held`].
    pub fn captures_quickly(&self) -> bool {
        !self.is_openosc() && self.capture_time <= QUICK_CAPTURE
    }

    /// How long to leave the device alone after [`Self::held`] before it
    /// is asked again. Where captures come in parts there is more of one
    /// four times a second only, and the device copies a channel to tell
    /// how much: asked without a pause it has less time for its captures.
    pub fn held_pause(&self) -> Duration {
        if self.reads_parts() {
            PART_POLL
        } else {
            Duration::ZERO
        }
    }

    /// Which capture `frame` is, and how much of it: what [`Self::held`]
    /// tells while the device has no more than that.
    pub fn part(&self, frame: &Frame) -> Part {
        let points = match frame.channels.first() {
            Some(channel) if !self.is_openosc() => Some(channel.points.len()),
            _ => None,
        };
        Part {
            sequence: frame.sequence,
            points,
        }
    }

    /// The time of the middle of the screen, in s from the trigger.
    pub fn time_offset(&mut self) -> Result<f64> {
        self.query_number("TIM:OFFS?")
    }

    // The multimeter.

    /// What the multimeter measures. With OpenOSC the error -230 before
    /// the meter has sent a reading.
    pub fn dmm_function(&mut self) -> Result<DmmFunction> {
        if self.is_openosc() {
            // `FUNC?` there tells mV as V and mA as A.
            let reply = self.ask(|scpi| scpi.query_text("SYST:DMM:RES?"))?;
            return match openosc::meter::function(&reply) {
                Some(Some(function)) => Ok(function),
                Some(None) => Err(ScpiError::Device(DeviceError {
                    code: NO_DATA,
                    message: "No reading of the multimeter yet".to_string(),
                })
                .into()),
                None => Err(ScpiError::Unexpected { reply }.into()),
            };
        }
        self.query_word("FUNC?", DmmFunction::parse)
    }

    /// Selects a function: one of [`Capabilities::dmm_functions`]. In the
    /// mode of the scope it is set when the multimeter is selected.
    pub fn set_dmm_function(&mut self, function: DmmFunction) -> Result<()> {
        let line = format!("{}CONF:{}", self.dmm_prefix(), function.word());
        let timeout = if self.is_openosc() {
            OPENOSC_DMM_TIMEOUT
        } else {
            MODE_TIMEOUT
        };
        self.command_within(&line, timeout)
    }

    /// The last reading as the screen shows it. The error -230 of the
    /// device if there is none: in another mode, or just after the
    /// function changed.
    pub fn dmm_reading(&mut self) -> Result<DmmReading> {
        if let Some(meter) = self.meter {
            let reply = self.query_line(openosc::meter::READING)?;
            return openosc::meter::reading(meter, &reply)
                .ok_or_else(|| ScpiError::Unexpected { reply }.into());
        }
        self.query_word("SYST:DMM:READ?", DmmReading::parse)
    }

    /// The last reading in V, A, ohm, F or °C; `None` over the range.
    pub fn dmm_value(&mut self) -> Result<Option<f64>> {
        let value = self.query_number(&format!("{}MEAS?", self.dmm_prefix()))?;
        Ok((value < self.over_range()).then_some(value))
    }

    /// What `MEAS?` and `READ?` answer for a reading over the range.
    fn over_range(&self) -> f64 {
        if self.is_openosc() {
            openosc::meter::OVERLOAD
        } else {
            OVER_RANGE
        }
    }

    /// What the commands of the multimeter that are not `SYST:DMM:...`
    /// begin with: OpenOSC, which [`Self::set_mode`] has in its parallel
    /// mode, takes them so in whatever mode it is.
    fn dmm_prefix(&self) -> &'static str {
        if self.is_openosc() { "DMM:" } else { "" }
    }

    /// Waits for the next reading, 2 s at the most, and gives it as
    /// [`Self::dmm_value`] does.
    pub fn dmm_next_value(&mut self) -> Result<Option<f64>> {
        let line = format!("{}READ?", self.dmm_prefix());
        let value = self.ask(|scpi| {
            let reply = scpi.query_within(&line, READING_TIMEOUT)?;
            match reply.trim() {
                "NAN" => Err(match scpi.next_error()? {
                    Some(error) => ScpiError::Device(error),
                    None => ScpiError::Unexpected { reply },
                }),
                number => number
                    .parse::<f64>()
                    .map_err(|_| ScpiError::Unexpected { reply }),
            }
        })?;
        Ok((value < self.over_range()).then_some(value))
    }

    pub fn dmm_hold(&mut self) -> Result<bool> {
        self.query_flag("SYST:DMM:HOLD?")
    }

    pub fn set_dmm_hold(&mut self, on: bool) -> Result<()> {
        self.command(&format!("SYST:DMM:HOLD {}", on_off(on)))
    }

    pub fn dmm_relative(&mut self) -> Result<bool> {
        self.query_flag("SYST:DMM:REL?")
    }

    /// Takes the present reading as the reference and shows the
    /// difference to it, or shows the readings again.
    pub fn set_dmm_relative(&mut self, on: bool) -> Result<()> {
        self.command(&format!("SYST:DMM:REL {}", on_off(on)))
    }

    /// The statistics of the readings since the function was set, the
    /// relative mode was changed or they were started anew.
    pub fn dmm_statistics(&mut self) -> Result<DmmStatistics> {
        self.query_word("SYST:DMM:STAT?", DmmStatistics::parse)
    }

    pub fn reset_dmm_statistics(&mut self) -> Result<()> {
        self.command("SYST:DMM:STAT:RES")
    }

    // The generator, and the test signal of a model without one.

    /// Whether the device has a generator, or is told to behave as if it
    /// had one.
    pub fn generator_present(&mut self) -> Result<bool> {
        self.query_flag("SYST:AWG:PRES?")
    }

    /// The frequency in Hz and the duty cycle in percent of the square
    /// wave. Every model has these: without a generator they are those
    /// of the test signal.
    pub fn signal(&mut self) -> Result<(f64, f64)> {
        let reply = self.query_line("SOUR:FREQ?;SOUR:PULS:DCYC?")?;
        let mut fields = Fields::new(&reply);
        Ok((fields.number()?, fields.number()?))
    }

    /// Everything the generator is set to. A model without one answers
    /// too, but only the frequency and the duty cycle can be set there:
    /// the rest is refused with the error -241.
    pub fn generator_settings(&mut self) -> Result<GeneratorSettings> {
        // Two lines: one would be longer than the device takes.
        let mut reply =
            self.query_line("SOUR:FUNC?;SOUR:FREQ?;SOUR:VOLT?;SOUR:VOLT:OFFS?;SOUR:PULS:DCYC?")?;
        reply.push(';');
        reply.push_str(&self.query_line(
            "SOUR:FUNC:RAMP:SYMM?;SOUR:TRAP:RISE?;SOUR:TRAP:HIGH?;SOUR:TRAP:FALL?;OUTP?",
        )?);
        let mut fields = Fields::new(&reply);
        Ok(GeneratorSettings {
            waveform: fields.with(Waveform::parse)?,
            frequency: fields.number()?,
            amplitude: fields.number()?,
            offset: fields.number()?,
            duty_cycle: fields.number()?,
            symmetry: fields.number()?,
            rise: fields.number()?,
            high: fields.number()?,
            fall: fields.number()?,
            output: fields.flag()?,
        })
    }

    /// A frequency above the limit of the new waveform is set to that
    /// limit.
    pub fn set_waveform(&mut self, waveform: Waveform) -> Result<()> {
        self.command(&format!("SOUR:FUNC {}", waveform.word()))
    }

    /// In Hz, in steps of 1 Hz: up to 10 MHz for a square wave, 1 MHz
    /// for a ramp, 25 MHz for a sine wave and an arbitrary waveform, and
    /// 5 MHz for a trapezoid. That of an arbitrary waveform is the one of
    /// its whole table.
    pub fn set_frequency(&mut self, hertz: f64) -> Result<()> {
        self.command(&format!("SOUR:FREQ {}", hertz.round()))
    }

    /// The peak-to-peak voltage in V, 0 V to 5 V in steps of 2 mV. Half
    /// of it and the offset together are 2.5 V at the most.
    pub fn set_amplitude(&mut self, volts: f64) -> Result<()> {
        self.command(&format!("SOUR:VOLT {}", number(volts)))
    }

    pub fn set_generator_offset(&mut self, volts: f64) -> Result<()> {
        self.command(&format!("SOUR:VOLT:OFFS {}", number(volts)))
    }

    /// Of the square wave, 0 % to 100 %.
    pub fn set_duty_cycle(&mut self, percent: f64) -> Result<()> {
        self.command(&format!("SOUR:PULS:DCYC {}", number(percent)))
    }

    /// Of the ramp: the part of the period in which it rises.
    pub fn set_symmetry(&mut self, percent: f64) -> Result<()> {
        self.command(&format!("SOUR:FUNC:RAMP:SYMM {}", number(percent)))
    }

    /// Of the trapezoid: the parts of the period in which it rises, stays
    /// high and falls, 100 % together at the most.
    pub fn set_trapezoid(&mut self, rise: f64, high: f64, fall: f64) -> Result<()> {
        // Each alone is refused if it does not fit to the other two as
        // they are. Those that get smaller go first and make the room:
        // the output has no shape on the way that is neither the old
        // one nor the new, as it had with all three set to 0 first.
        let reply = self.query_line("SOUR:TRAP:RISE?;SOUR:TRAP:HIGH?;SOUR:TRAP:FALL?")?;
        let mut fields = Fields::new(&reply);
        let now = [fields.number()?, fields.number()?, fields.number()?];
        let parts = [("RISE", rise), ("HIGH", high), ("FALL", fall)];
        let line: Vec<String> = trapezoid_order(now, [rise, high, fall])
            .into_iter()
            .map(|part| format!("SOUR:TRAP:{} {}", parts[part].0, number(parts[part].1)))
            .collect();
        self.command(&line.join(";"))
    }

    pub fn set_output(&mut self, on: bool) -> Result<()> {
        self.command(&format!("OUTP {}", on_off(on)))
    }

    /// Loads one period of [`Waveform::Arbitrary`]: 2 to 1024 codes,
    /// from 0, the offset less half the amplitude, to 4095, the offset
    /// plus half the amplitude. The device plays 512 samples a period, each code
    /// for 512 / `codes.len()` of them. If the waveform is selected, the
    /// output changes at once. The table is kept until the next one or
    /// until the device is turned off.
    ///
    /// Too few or too many codes fail with -223, a code above 4095 with
    /// -222, and a model without a generator with -241. The device then
    /// has no table: the output stays at the offset.
    pub fn set_arbitrary(&mut self, codes: &[u16]) -> Result<()> {
        let bytes: Vec<u8> = codes.iter().flat_map(|code| code.to_le_bytes()).collect();
        self.window = None;
        self.ask(|scpi| scpi.command_block("SOUR:ARB:DATA", &bytes))
    }

    /// The table loaded with [`Self::set_arbitrary`], empty if there is
    /// none.
    pub fn arbitrary(&mut self) -> Result<Vec<u16>> {
        self.query_table("SOUR:ARB:DATA?")
    }

    /// The table that a slot, 1 to 4, plays: the one saved in it with
    /// [`Self::save_arbitrary`], or its built-in shape as
    /// [`arbitrary::SAMPLES`] codes, each the nearest to the sample that
    /// the device plays. [`Self::arbitrary_slots`] tells which of the two
    /// it is. The loaded table stays as it is. A slot other than 1 to 4
    /// fails with -222, and any slot with -241 on a model without a
    /// generator.
    pub fn arbitrary_slot(&mut self, slot: usize) -> Result<Vec<u16>> {
        self.query_table(&format!("SOUR:ARB:DATA? {slot}"))
    }

    fn query_table(&mut self, query: &str) -> Result<Vec<u16>> {
        let bytes = self.ask(|scpi| scpi.query_block(query))?;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|code| u16::from_le_bytes(*code))
            .collect())
    }

    /// How many codes the table loaded with [`Self::set_arbitrary`] has,
    /// 0 if there is none.
    pub fn arbitrary_points(&mut self) -> Result<usize> {
        let points = self.ask(|scpi| scpi.query_i64("SOUR:ARB:POIN?"))?;
        usize::try_from(points).map_err(|_| {
            ScpiError::Unexpected {
                reply: points.to_string(),
            }
            .into()
        })
    }

    /// Saves the loaded table in a slot, 1 to 4, in the flash, where it
    /// stays when the device is turned off: [`Waveform::Arb1`] to
    /// [`Waveform::Arb4`] then plays it in place of its built-in shape, at
    /// once if it plays. Without a loaded table it fails with -221, a
    /// slot other than 1 to 4 with -222, and with -250 if the flash did
    /// not take it.
    pub fn save_arbitrary(&mut self, slot: usize) -> Result<()> {
        self.command(&format!("SOUR:ARB:SAVE {slot}"))
    }

    /// Makes the table saved in a slot the loaded one, as
    /// [`Self::set_arbitrary`] would: [`Waveform::Arbitrary`] plays it and
    /// [`Self::arbitrary`] reads it. A slot without one fails with -221.
    pub fn load_arbitrary(&mut self, slot: usize) -> Result<()> {
        self.command(&format!("SOUR:ARB:LOAD {slot}"))
    }

    /// Erases the table saved in a slot: it plays its built-in shape
    /// again.
    pub fn clear_arbitrary(&mut self, slot: usize) -> Result<()> {
        self.command(&format!("SOUR:ARB:CLE {slot}"))
    }

    /// How many codes the table saved in each slot has, 0 where there is
    /// none and the built-in shape plays.
    pub fn arbitrary_slots(&mut self) -> Result<[usize; arbitrary::SLOTS]> {
        let reply = self.query_line("SOUR:ARB:CAT?")?;
        let mut fields = Fields::split(&reply, ',');
        let mut slots = [0; arbitrary::SLOTS];
        for slot in &mut slots {
            *slot = fields.with(|field| field.parse().ok())?;
        }
        match fields.fields.next() {
            None => Ok(slots),
            Some(_) => Err(fields.unexpected()),
        }
    }

    /// The calibration record that the device read from the user flash
    /// (UFM) of its FPGA at power-on, [`CALIBRATION_RECORD_LEN`] bytes as
    /// they were read: the gains of the channels, the factors of the
    /// multimeter and of the generator, the serial number, and what the
    /// self-calibration of the stock firmware found. Nothing else holds
    /// them on a device that keeps them there, so it is worth a file. The
    /// device does not read the UFM again for it.
    ///
    /// Fails with -230 if the device could not read the record. The
    /// virtual device answers one that it makes up.
    pub fn calibration_record(&mut self) -> Result<Vec<u8>> {
        let record = self.ask(|scpi| scpi.query_block("DIAG:UFM?"))?;
        if record.len() == CALIBRATION_RECORD_LEN {
            Ok(record)
        } else {
            Err(ScpiError::Unexpected {
                reply: format!("a calibration record of {} bytes", record.len()),
            }
            .into())
        }
    }
}

/// The order to set the parts of the trapezoid in, from `now` to `new`:
/// the one that gets smaller by the most first, so that the parts are
/// 100 % together at the most after each, if they are in `now` and in
/// `new`.
fn trapezoid_order(now: [f64; 3], new: [f64; 3]) -> [usize; 3] {
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| (new[a] - now[a]).total_cmp(&(new[b] - now[b])));
    order
}

#[cfg(test)]
mod tests;
