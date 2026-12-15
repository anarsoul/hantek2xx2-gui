//! The device as the GUI knew it before the open firmware: settings as
//! steps and as places on the screen, captures as the part of them that
//! the screen shows.
//!
//! It is a layer over [`Instrument`] now, there for the GUI to run while
//! it is moved to `Instrument` itself, and goes then. Nothing new is to be
//! built on it.

use std::io::{self, Read, Write};
use std::time::Duration;

use thiserror::Error;

use crate::device::DeviceInfo;
use crate::device::cfg::{
    AwgType, Coupling, DeviceFunction, DmmMode, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use crate::instrument::{self, DmmFunction, Instrument, InstrumentError, Mode, TimeMode, Waveform};
use crate::models::VirtualSignal;
use crate::scpi::{ScpiError, VirtualScpi};
use crate::serial::{SerialPort, USB_PRODUCT_ID, USB_VENDOR_ID};

const NUM_CHANNELS: usize = 2;

/// The generator puts out no more than this many volts to either side of
/// zero: amplitude and offset together have to stay within.
pub const AWG_MAX_LEVEL: f32 = 2.5;

/// Sample values, and positions on the screen, per vertical division.
const UNITS_PER_DIV: f64 = 25.0;
/// The middle of the screen as a position of a channel or of the trigger
/// level, and as one of the trigger in time.
const MIDDLE: f64 = 100.0;
const TIME_MIDDLE: f64 = 150.0;
/// A sample in the middle of the screen is 128 as the firmware sends it,
/// and was 130 with Hantek's firmware, which the GUI still counts from.
const SAMPLE_SHIFT: u8 = 2;
/// The errors of the firmware this layer knows what to do with.
const NO_DATA: i32 = -230;
const HARDWARE_MISSING: i32 = -241;

#[derive(Error, Debug)]
pub enum Hantek2xx2Error {
    #[error("{0}")]
    Instrument(#[from] InstrumentError),

    #[error("this device has no {function} function")]
    FunctionNotAvailable { function: DeviceFunction },

    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

impl Hantek2xx2Error {
    // Because CLion doesn't like the Display implemented by thiserror.
    pub fn my_to_string(&self) -> impl std::fmt::Display + '_ {
        self
    }

    /// Whether the device did not answer in time.
    pub fn is_timeout(&self) -> bool {
        matches!(
            self,
            Self::Instrument(InstrumentError::Scpi(ScpiError::Timeout))
        )
    }

    /// Whether the device seems to be gone, unplugged: the port failed.
    pub fn is_device_gone(&self) -> bool {
        matches!(
            self,
            Self::Instrument(InstrumentError::Scpi(ScpiError::Io(_)) | InstrumentError::Serial(_))
        )
    }

    /// The code of the error the device reported, if that is what this is.
    fn code(&self) -> Option<i32> {
        match self {
            Self::Instrument(InstrumentError::Scpi(ScpiError::Device(error))) => Some(error.code),
            _ => None,
        }
    }
}

/// What a device with the patch of Hantek's firmware could do beyond the
/// stock one. The open firmware has no such thing: no device has it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FirmwarePatch {
    pub version: u8,
    pub capture_in_one: bool,
    pub memory_read: bool,
    pub restart_timing: bool,
    pub reread: bool,
}

/// How Hantek's firmware pulsed the relays of its inputs when it started
/// again after a capture. The open firmware is not told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RestartTiming {
    pub pulse_ms: u8,
    pub settle_ms: u8,
    pub skip_off: bool,
}

impl RestartTiming {
    pub const STOCK: Self = Self {
        pulse_ms: 50,
        settle_ms: 50,
        skip_off: false,
    };
}

/// Scope settings as reported by the device, in device units.
///
/// Enumerated values use the same numbering as the corresponding commands,
/// which is also the order of the variants of the enums in
/// [`crate::device::cfg`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChannelSettings {
    /// While the scope runs, whether the channel is on. While it is stopped,
    /// whether the channel is in the capture it holds: turning a channel on
    /// or off then shows only once the scope is started.
    pub enabled: bool,
    pub coupling: u8,
    pub probe: u8,
    pub bandwidth_limit: bool,
    pub scale: u8,
    /// 0 to 200, 100 is the middle of the screen, 25 units per division.
    pub offset: u8,
}

/// See [`RawChannelSettings`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawScopeSettings {
    pub channels: [RawChannelSettings; NUM_CHANNELS],
    pub running: bool,
    pub time_scale: u8,
    /// Where the trigger point is, from the left edge of the screen, 25
    /// units per division: 150 is its middle. Less than zero and more than
    /// 300 are beyond its edges.
    pub time_offset: i16,
    /// 0 for channel 1.
    pub trigger_source: u8,
    pub trigger_slope: u8,
    pub trigger_mode: u8,
    pub trigger_level: u8,
}

/// The generator settings, as read from the device. Whether its output is
/// on the device does not tell.
#[derive(Debug, Clone, PartialEq)]
pub struct AwgReadback {
    pub awg_type: AwgType,
    /// In Hz.
    pub frequency: u32,
    /// In volts.
    pub amplitude: f32,
    /// In volts.
    pub offset: f32,
    /// The part of a period the square wave is high, 0 to 1.
    pub duty_square: f32,
    /// The part of a period the ramp rises, 0 to 1.
    pub duty_ramp: f32,
    /// The parts of a period the trapezoid rises, is high and is low. It
    /// falls for the rest. The device only works the low part out when the
    /// trapezoid is set with its own keys: after
    /// [`Hantek2xx2::set_awg_duty_trap`] it is not right.
    pub trap_rise: f32,
    pub trap_high: f32,
    pub trap_low: f32,
}

/// One position of the multimeter display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmDigit {
    Digit(u8),
    /// The `L` of the overload indication, `0L`.
    Overload,
    Blank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmPrefix {
    Nano,
    Micro,
    Milli,
    None,
    Kilo,
    Mega,
}

impl DmmPrefix {
    pub fn factor(&self) -> f64 {
        match self {
            Self::Nano => 1e-9,
            Self::Micro => 1e-6,
            Self::Milli => 1e-3,
            Self::None => 1.0,
            Self::Kilo => 1e3,
            Self::Mega => 1e6,
        }
    }

    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Nano => "n",
            Self::Micro => "µ",
            Self::Milli => "m",
            Self::None => "",
            Self::Kilo => "k",
            Self::Mega => "M",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmmUnit {
    Ampere,
    Volt,
    Ohm,
    Farad,
    None,
}

impl DmmUnit {
    pub fn symbol(&self) -> &'static str {
        match self {
            Self::Ampere => "A",
            Self::Volt => "V",
            Self::Ohm => "Ω",
            Self::Farad => "F",
            Self::None => "",
        }
    }
}

/// What the multimeter shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmmReading {
    /// `None` if the device reports a mode this library does not know.
    pub mode: Option<DmmMode>,
    /// `Some(true)` for AC, `Some(false)` for DC.
    pub ac: Option<bool>,
    pub negative: bool,
    /// Number of digits after the decimal point.
    pub decimals: u8,
    pub digits: [DmmDigit; 4],
    pub prefix: DmmPrefix,
    pub unit: DmmUnit,
}

impl DmmReading {
    pub fn is_overload(&self) -> bool {
        self.digits.contains(&DmmDigit::Overload)
    }

    /// The reading in the base unit (volts, amperes, ohms or farads), or
    /// `None` on overload and when the display is blank.
    pub fn value(&self) -> Option<f64> {
        if self.is_overload() || self.digits.iter().all(|d| *d == DmmDigit::Blank) {
            return None;
        }
        let number = self.digits.iter().fold(0u32, |acc, digit| {
            acc * 10
                + match digit {
                    DmmDigit::Digit(d) => *d as u32,
                    _ => 0,
                }
        });
        let value = number as f64 / 10f64.powi(self.decimals as i32) * self.prefix.factor();
        Some(if self.negative { -value } else { value })
    }

    /// The digits as displayed, with sign and decimal point: `-12.34`, `0L.`.
    pub fn digits_string(&self) -> String {
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        for (idx, digit) in self.digits.iter().enumerate() {
            if self.decimals > 0 && idx == self.digits.len() - self.decimals as usize {
                out.push('.');
            }
            match digit {
                DmmDigit::Digit(d) => out.push((b'0' + d) as char),
                DmmDigit::Overload => out.push('L'),
                DmmDigit::Blank => {}
            }
        }
        out
    }

    /// Prefix and unit: `mV`, `kΩ`.
    pub fn unit_string(&self) -> String {
        format!("{}{}", self.prefix.symbol(), self.unit.symbol())
    }
}

impl std::fmt::Display for DmmReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.digits_string(), self.unit_string())?;
        match self.ac {
            Some(true) => write!(f, " AC"),
            Some(false) => write!(f, " DC"),
            None => Ok(()),
        }
    }
}

/// What the device is talked to through.
enum Link {
    Serial(SerialPort),
    Virtual(Box<VirtualScpi>),
}

impl Read for Link {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Serial(port) => port.read(buf),
            Self::Virtual(device) => device.read(buf),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Serial(port) => port.write(buf),
            Self::Virtual(device) => device.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Serial(port) => port.flush(),
            Self::Virtual(device) => device.flush(),
        }
    }
}

pub struct Hantek2xx2 {
    instrument: Instrument<Link>,
    info: DeviceInfo,
    /// The number of the capture that was read last: the device gives the
    /// one it holds again while it has no other.
    sequence: Option<u32>,
}

type Result<V> = std::result::Result<V, Hantek2xx2Error>;

fn index_of<V: PartialEq>(all: impl Iterator<Item = V>, value: &V) -> usize {
    all.into_iter().position(|v| v == *value).unwrap_or(0)
}

/// V/div of a 1X probe, in volts.
fn scale_volts(scale: &Scale) -> f64 {
    const VOLTS: [f64; 10] = [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0];
    VOLTS[index_of(Scale::my_iter(), scale).min(VOLTS.len() - 1)]
}

fn probe_ratio(probe: &Probe) -> u32 {
    10u32.pow(index_of(Probe::my_iter(), probe) as u32)
}

/// Which of the steps of `values` is nearest to `value`, as a ratio.
fn nearest_step(values: impl Iterator<Item = f64>, value: f64) -> u8 {
    let distance = |step: f64| (step / value).ln().abs();
    values
        .enumerate()
        .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
        .map_or(0, |(index, _)| index as u8)
}

fn dmm_function(mode: DmmMode) -> DmmFunction {
    match mode {
        DmmMode::AcA => DmmFunction::AcAmperes,
        DmmMode::DcA => DmmFunction::DcAmperes,
        DmmMode::AcMa => DmmFunction::AcMilliamperes,
        DmmMode::DcMa => DmmFunction::DcMilliamperes,
        DmmMode::DcMv => DmmFunction::DcMillivolts,
        DmmMode::DcV => DmmFunction::DcVolts,
        DmmMode::AcV => DmmFunction::AcVolts,
        DmmMode::Capacitance => DmmFunction::Capacitance,
        DmmMode::Resistance => DmmFunction::Resistance,
        DmmMode::Continuity => DmmFunction::Continuity,
        DmmMode::Diode => DmmFunction::Diode,
    }
}

fn dmm_mode(function: DmmFunction) -> DmmMode {
    match function {
        DmmFunction::AcAmperes => DmmMode::AcA,
        DmmFunction::DcAmperes => DmmMode::DcA,
        DmmFunction::AcMilliamperes => DmmMode::AcMa,
        DmmFunction::DcMilliamperes => DmmMode::DcMa,
        DmmFunction::DcMillivolts => DmmMode::DcMv,
        DmmFunction::DcVolts => DmmMode::DcV,
        DmmFunction::AcVolts => DmmMode::AcV,
        DmmFunction::Capacitance => DmmMode::Capacitance,
        DmmFunction::Resistance => DmmMode::Resistance,
        DmmFunction::Continuity => DmmMode::Continuity,
        DmmFunction::Diode => DmmMode::Diode,
    }
}

impl Hantek2xx2 {
    fn new(link: Link, info: DeviceInfo) -> Result<Self> {
        Ok(Self {
            instrument: Instrument::new(link)?,
            info,
            sequence: None,
        })
    }

    /// Opens the first device that is found, by its USB IDs, until
    /// [`Self::close`] or the drop. The device answers within its own
    /// times: `_timeout` is not used.
    pub fn open(_timeout: Duration) -> Result<Self> {
        let port = SerialPort::open_first().map_err(InstrumentError::from)?;
        Self::new(
            Link::Serial(port),
            DeviceInfo {
                vendor_id: USB_VENDOR_ID,
                product_id: USB_PRODUCT_ID,
                bus: String::new(),
                address: 0,
                speed: None,
                manufacturer: Some("Hantek".to_string()),
                product: Some("2xx2".to_string()),
            },
        )
    }

    /// A device made in the program: a 2D72 whose captures are of the
    /// signals of [`Self::set_virtual_signal`].
    pub fn open_virtual(_timeout: Duration) -> Self {
        Self::new(
            Link::Virtual(Box::default()),
            DeviceInfo {
                vendor_id: USB_VENDOR_ID,
                product_id: USB_PRODUCT_ID,
                bus: String::new(),
                address: 0,
                speed: None,
                manufacturer: Some("Virtual".to_string()),
                product: Some("2xx2".to_string()),
            },
        )
        .expect("the virtual device answers")
    }

    /// Whether this is the device of [`Self::open_virtual`].
    pub fn is_virtual(&self) -> bool {
        matches!(self.instrument.scpi_ref().port(), Link::Virtual(_))
    }

    /// What a channel of the virtual device gets, `None` for a real one.
    pub fn virtual_signal(&self, channel_no: usize) -> Option<VirtualSignal> {
        match self.instrument.scpi_ref().port() {
            Link::Virtual(device) => device.signal(channel_no),
            Link::Serial(_) => None,
        }
    }

    /// Gives a channel of the virtual device another signal. A real device
    /// has what is on its inputs: for one this fails.
    pub fn set_virtual_signal(&mut self, channel_no: usize, signal: VirtualSignal) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        match self.instrument.scpi().port_mut() {
            Link::Virtual(device) => {
                device.set_signal(channel_no, signal);
                Ok(())
            }
            Link::Serial(_) => Err(Hantek2xx2Error::InvalidArgument(
                "only the virtual device has signals to set".to_string(),
            )),
        }
    }

    /// Lets the device go, as the drop does.
    pub fn close(self) -> Result<()> {
        Ok(())
    }

    pub fn device_info(&self) -> &DeviceInfo {
        &self.info
    }

    fn check_channel_no(channel_no: usize) -> Result<()> {
        match channel_no {
            1..=NUM_CHANNELS => Ok(()),
            _ => Err(Hantek2xx2Error::InvalidArgument(format!(
                "there is no channel {channel_no}"
            ))),
        }
    }

    // ================================================================= DEVICE

    pub fn start(&mut self) -> Result<()> {
        Ok(self.instrument.run()?)
    }

    pub fn stop(&mut self) -> Result<()> {
        Ok(self.instrument.stop()?)
    }

    pub fn set_device_function(&mut self, function: DeviceFunction) -> Result<()> {
        let mode = match function {
            DeviceFunction::Scope => Mode::Scope,
            DeviceFunction::AWG => Mode::Generator,
            DeviceFunction::DMM => Mode::Multimeter,
        };
        // The remote mode is of the scope: its message would be over the
        // multimeter and the generator.
        if mode != Mode::Scope {
            self.instrument.set_remote(false)?;
        }
        match self
            .instrument
            .set_mode(mode)
            .map_err(Hantek2xx2Error::from)
        {
            Err(error) if error.code() == Some(HARDWARE_MISSING) => {
                Err(Hantek2xx2Error::FunctionNotAvailable { function })
            }
            other => other,
        }
    }

    pub fn read_device_function(&mut self) -> Result<DeviceFunction> {
        Ok(match self.instrument.mode()? {
            Mode::Scope => DeviceFunction::Scope,
            Mode::Generator => DeviceFunction::AWG,
            Mode::Multimeter => DeviceFunction::DMM,
        })
    }

    /// Has the device find its settings by itself, as its `Auto` key does.
    /// With no signal it changes nothing, and that is no error here.
    pub fn auto_set(&mut self) -> Result<()> {
        match self.instrument.auto_set().map_err(Hantek2xx2Error::from) {
            Err(error) if error.code() == Some(100) => Ok(()),
            other => other,
        }
    }

    /// The remote mode of the firmware, while the device is the scope: no
    /// traces on its screen, its keys locked, and more captures a second.
    pub fn set_remote_control(&mut self, on: bool) -> Result<()> {
        if on && self.instrument.mode()? != Mode::Scope {
            return Ok(());
        }
        Ok(self.instrument.set_remote(on)?)
    }

    /// The keys that were pressed. The open firmware does not tell.
    pub fn read_keys(&mut self) -> Result<Vec<u8>> {
        Ok(Vec::new())
    }

    pub fn read_has_generator(&mut self) -> Result<bool> {
        Ok(self.instrument.identity().generator)
    }

    pub fn read_firmware_patch(&mut self) -> Result<Option<FirmwarePatch>> {
        Ok(None)
    }

    pub fn read_restart_timing(&mut self) -> Result<RestartTiming> {
        Ok(RestartTiming::STOCK)
    }

    pub fn set_restart_timing(&mut self, _timing: RestartTiming) -> Result<RestartTiming> {
        Ok(RestartTiming::STOCK)
    }

    pub fn read_serial_number(&mut self) -> Result<Option<String>> {
        Ok(self.instrument.identity().serial_number.clone())
    }

    pub fn read_model(&mut self) -> Result<String> {
        Ok(self.instrument.identity().model.clone())
    }

    // ================================================================ CHANNEL

    pub fn enable_channel(&mut self, channel_no: usize) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        Ok(self.instrument.set_channel_on(channel_no as u8, true)?)
    }

    pub fn disable_channel(&mut self, channel_no: usize) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        match self
            .instrument
            .set_channel_on(channel_no as u8, false)
            .map_err(Hantek2xx2Error::from)
        {
            // The only channel that is on stays on.
            Err(error) if error.code() == Some(-221) => Ok(()),
            other => other,
        }
    }

    pub fn set_channel_coupling(&mut self, channel_no: usize, coupling: Coupling) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        let coupling = match coupling {
            Coupling::AC => instrument::Coupling::Ac,
            Coupling::DC => instrument::Coupling::Dc,
            Coupling::GND => instrument::Coupling::Ground,
        };
        Ok(self.instrument.set_coupling(channel_no as u8, coupling)?)
    }

    /// Sets the attenuation of the probe. V/div stays the step it is: at
    /// the tip of the probe it is another voltage.
    pub fn set_channel_probe(&mut self, channel_no: usize, probe: Probe) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        Ok(self
            .instrument
            .set_probe(channel_no as u8, probe_ratio(&probe))?)
    }

    pub fn set_channel_scale(&mut self, channel_no: usize, scale: Scale) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        let probe = self.instrument.scope_settings()?.channels[channel_no - 1].probe;
        let volts = scale_volts(&scale) * f64::from(probe);
        Ok(self.instrument.set_scale(channel_no as u8, volts)?)
    }

    /// Sets where 0 V of the channel is on the screen: 0 to 200, 100 is the
    /// middle, 25 to a division.
    pub fn set_channel_offset(&mut self, channel_no: usize, offset: u8) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        let scale = self.instrument.scope_settings()?.channels[channel_no - 1].scale;
        let volts = (f64::from(offset) - MIDDLE) / UNITS_PER_DIV * scale;
        Ok(self.instrument.set_offset(channel_no as u8, volts)?)
    }

    pub fn channel_enable_bandwidth_limit(&mut self, channel_no: usize) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        Ok(self
            .instrument
            .set_bandwidth_limit(channel_no as u8, true)?)
    }

    pub fn channel_disable_bandwidth_limit(&mut self, channel_no: usize) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        Ok(self
            .instrument
            .set_bandwidth_limit(channel_no as u8, false)?)
    }

    // ================================================================ CAPTURE

    /// The part of a new capture that the screen shows, `total` bytes: for
    /// two channels a sample of the first, one of the second, and so on.
    /// `None` if the device has no capture that was not read yet, or one
    /// of other channels, or of too little of the screen yet.
    pub fn try_capture(&mut self, total: usize) -> Result<Option<Vec<u8>>> {
        // Asked first, not waited for with the frame: that takes as long
        // as a capture does, half a minute at 1 s/div.
        let sequence = self.instrument.sequence()?;
        if self.sequence == Some(sequence) {
            return Ok(None);
        }
        let frame = match self.instrument.frame().map_err(Hantek2xx2Error::from) {
            Ok(frame) => frame,
            Err(error) if error.code() == Some(NO_DATA) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.sequence = Some(frame.sequence);
        let channels = frame.channels.len();
        if channels == 0 || !total.is_multiple_of(channels) {
            return Ok(None);
        }
        let samples = total / channels;
        let preamble = frame.channels[0].preamble;
        let points = preamble.points;
        if preamble.x_increment <= 0.0 {
            return Ok(None);
        }
        // The samples around the middle of the screen. In the roll mode
        // the newest is at its right edge.
        let first = if (preamble.seconds(points)).abs() < preamble.x_increment / 2.0
            && self.instrument.scope_settings()?.time_mode == TimeMode::Roll
        {
            points as i64 - samples as i64
        } else {
            let offset = self.instrument.time_offset()?;
            let middle = ((offset - preamble.x_origin) / preamble.x_increment).round() as i64;
            middle - samples as i64 / 2
        };
        if first < 0 || first as usize + samples > points {
            return Ok(None);
        }
        let first = first as usize;
        let mut data = vec![0; total];
        for (n, channel) in frame.channels.iter().enumerate() {
            let Some(shown) = channel.points.get(first..first + samples) else {
                return Ok(None);
            };
            for (to, &sample) in data.iter_mut().skip(n).step_by(channels).zip(shown) {
                *to = sample.saturating_add(SAMPLE_SHIFT);
            }
        }
        Ok(Some(data))
    }

    /// Takes the capture that the device holds now for read: the next
    /// that [`Self::try_capture`] gives is newer.
    pub fn skip_held_capture(&mut self) -> Result<()> {
        self.sequence = Some(self.instrument.sequence()?);
        Ok(())
    }

    /// Nothing to do: a capture is read whole or not at all.
    pub fn reset_capture_state(&mut self) -> Result<()> {
        Ok(())
    }

    pub fn read_scope_settings(&mut self) -> Result<RawScopeSettings> {
        let settings = self.instrument.scope_settings()?;
        let position = |volts: f64, scale: f64| MIDDLE + (volts * UNITS_PER_DIV / scale).round();
        let channel = |channel: &instrument::ChannelSettings| RawChannelSettings {
            enabled: channel.on,
            coupling: index_of(
                Coupling::my_iter(),
                &match channel.coupling {
                    instrument::Coupling::Ac => Coupling::AC,
                    instrument::Coupling::Dc => Coupling::DC,
                    instrument::Coupling::Ground => Coupling::GND,
                },
            ) as u8,
            probe: f64::from(channel.probe.max(1)).log10().round() as u8,
            bandwidth_limit: channel.bandwidth_limit,
            scale: nearest_step(
                Scale::my_iter().map(|scale| scale_volts(&scale)),
                channel.scale / f64::from(channel.probe.max(1)),
            ),
            offset: position(channel.offset, channel.scale).clamp(0.0, 200.0) as u8,
        };
        let source = &settings.channels[usize::from(settings.trigger.source).clamp(1, 2) - 1];
        // The level is a place on the screen: that of its voltage on the
        // channel it is of.
        let level = position(settings.trigger.level + source.offset, source.scale);
        Ok(RawScopeSettings {
            channels: [
                channel(&settings.channels[0]),
                channel(&settings.channels[1]),
            ],
            running: settings.state != instrument::TriggerState::Stopped,
            time_scale: nearest_step(
                TimeScale::my_iter().map(|scale| scale.secs_per_div()),
                settings.time_scale,
            ),
            time_offset: (TIME_MIDDLE
                - (settings.time_offset * UNITS_PER_DIV / settings.time_scale).round())
                as i16,
            trigger_source: settings.trigger.source.saturating_sub(1),
            trigger_slope: match settings.trigger.slope {
                instrument::Slope::Rising => 0,
                instrument::Slope::Falling => 1,
                instrument::Slope::Either => 2,
            },
            trigger_mode: match settings.trigger.sweep {
                instrument::Sweep::Auto => 0,
                instrument::Sweep::Normal => 1,
                instrument::Sweep::Single => 2,
            },
            trigger_level: level.clamp(0.0, 200.0) as u8,
        })
    }

    pub fn set_time_scale(&mut self, time_scale: TimeScale) -> Result<()> {
        Ok(self.instrument.set_time_scale(time_scale.secs_per_div())?)
    }

    /// Sets where the trigger is on the screen, from its left edge, 25 to
    /// a division: 150 is the middle.
    pub fn set_time_offset(&mut self, time_offset: u32) -> Result<()> {
        let scale = self.instrument.scope_settings()?.time_scale;
        let seconds = (TIME_MIDDLE - f64::from(time_offset)) / UNITS_PER_DIV * scale;
        Ok(self.instrument.set_time_offset(seconds)?)
    }

    pub fn set_trigger_source(&mut self, channel_no: usize) -> Result<()> {
        Self::check_channel_no(channel_no)?;
        Ok(self.instrument.set_trigger_source(channel_no as u8)?)
    }

    pub fn set_trigger_slope(&mut self, trigger_slope: TriggerSlope) -> Result<()> {
        Ok(self.instrument.set_trigger_slope(match trigger_slope {
            TriggerSlope::Rising => instrument::Slope::Rising,
            TriggerSlope::Falling => instrument::Slope::Falling,
            TriggerSlope::Both => instrument::Slope::Either,
        })?)
    }

    /// The single sweep is not set on the device: the GUI takes one
    /// capture and stops by itself, and the device would stop under it.
    pub fn set_trigger_mode(&mut self, trigger_mode: TriggerMode) -> Result<()> {
        Ok(self.instrument.set_sweep(match trigger_mode {
            TriggerMode::Auto => instrument::Sweep::Auto,
            TriggerMode::Normal | TriggerMode::Single => instrument::Sweep::Normal,
        })?)
    }

    /// Sets where the trigger level is on the screen: 0 to 200, 100 is the
    /// middle, 25 to a division.
    pub fn set_trigger_level(&mut self, trigger_level: u8) -> Result<()> {
        let settings = self.instrument.scope_settings()?;
        let source = &settings.channels[usize::from(settings.trigger.source).clamp(1, 2) - 1];
        let volts =
            (f64::from(trigger_level) - MIDDLE) / UNITS_PER_DIV * source.scale - source.offset;
        Ok(self.instrument.set_trigger_level(volts)?)
    }

    // =================================================================== DMM

    pub fn set_dmm_mode(&mut self, mode: DmmMode) -> Result<()> {
        Ok(self.instrument.set_dmm_function(dmm_function(mode))?)
    }

    /// What the multimeter shows. Nothing, while it has no reading: just
    /// after its function changed.
    pub fn read_dmm(&mut self) -> Result<DmmReading> {
        let mode = Some(dmm_mode(self.instrument.dmm_function()?));
        let reading = match self.instrument.dmm_reading().map_err(Hantek2xx2Error::from) {
            Ok(reading) => reading,
            Err(error) if error.code() == Some(NO_DATA) => {
                return Ok(DmmReading {
                    mode,
                    ac: None,
                    negative: false,
                    decimals: 0,
                    digits: [DmmDigit::Blank; 4],
                    prefix: DmmPrefix::None,
                    unit: DmmUnit::None,
                });
            }
            Err(error) => return Err(error),
        };
        let digits = match reading.digits {
            Some(number) => {
                [1000, 100, 10, 1].map(|place| DmmDigit::Digit((number / place % 10) as u8))
            }
            // `0L`, as the display has it.
            None => [
                DmmDigit::Blank,
                DmmDigit::Digit(0),
                DmmDigit::Overload,
                DmmDigit::Blank,
            ],
        };
        Ok(DmmReading {
            mode,
            ac: match (reading.has("AC"), reading.has("DC")) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            negative: reading.negative,
            decimals: reading.decimals.min(3) as u8,
            digits,
            prefix: match reading.prefix {
                -9 => DmmPrefix::Nano,
                -6 => DmmPrefix::Micro,
                -3 => DmmPrefix::Milli,
                3 => DmmPrefix::Kilo,
                6 => DmmPrefix::Mega,
                _ => DmmPrefix::None,
            },
            unit: match reading.unit.as_str() {
                "A" => DmmUnit::Ampere,
                "V" => DmmUnit::Volt,
                "Ohm" => DmmUnit::Ohm,
                "F" => DmmUnit::Farad,
                _ => DmmUnit::None,
            },
        })
    }

    // =================================================================== AWG

    pub fn set_awg_type(&mut self, awg_type: AwgType) -> Result<()> {
        let waveform = match awg_type {
            AwgType::Square => Waveform::Square,
            AwgType::Ramp => Waveform::Ramp,
            AwgType::Sin => Waveform::Sine,
            AwgType::Trap => Waveform::Trapezoid,
            _ => {
                return Err(Hantek2xx2Error::InvalidArgument(
                    "the firmware has no arbitrary waveforms".to_string(),
                ));
            }
        };
        Ok(self.instrument.set_waveform(waveform)?)
    }

    /// Sets the frequency in Hz. The models without a generator take it
    /// for the square they put out instead.
    pub fn set_awg_frequency(&mut self, frequency_hz: u32) -> Result<()> {
        Ok(self.instrument.set_frequency(f64::from(frequency_hz))?)
    }

    /// The peak, in volts.
    pub fn set_awg_amplitude(&mut self, amplitude: f32) -> Result<()> {
        Ok(self.instrument.set_amplitude(f64::from(amplitude))?)
    }

    pub fn set_awg_offset(&mut self, offset: f32) -> Result<()> {
        Ok(self.instrument.set_generator_offset(f64::from(offset))?)
    }

    /// The part of the period the square is high, 0 to 1.
    pub fn set_awg_duty_square(&mut self, duty: f32) -> Result<()> {
        Ok(self.instrument.set_duty_cycle(f64::from(duty) * 100.0)?)
    }

    /// The part of the period the ramp rises, 0 to 1.
    pub fn set_awg_duty_ramp(&mut self, duty: f32) -> Result<()> {
        Ok(self.instrument.set_symmetry(f64::from(duty) * 100.0)?)
    }

    /// The parts of the period the trapezoid is high, is low and rises, 0
    /// to 1. It falls for the rest.
    pub fn set_awg_duty_trap(&mut self, high: f32, low: f32, rise: f32) -> Result<()> {
        let fall = (1.0 - high - low - rise).max(0.0);
        let percent = |part: f32| f64::from(part) * 100.0;
        Ok(self
            .instrument
            .set_trapezoid(percent(rise), percent(high), percent(fall))?)
    }

    pub fn awg_start(&mut self) -> Result<()> {
        Ok(self.instrument.set_output(true)?)
    }

    pub fn awg_stop(&mut self) -> Result<()> {
        Ok(self.instrument.set_output(false)?)
    }

    pub fn read_awg_frequency(&mut self) -> Result<u32> {
        Ok(self.instrument.signal()?.0.round() as u32)
    }

    /// The part of the period the square is high, 0 to 1.
    pub fn read_awg_duty_square(&mut self) -> Result<f32> {
        Ok((self.instrument.signal()?.1 / 100.0) as f32)
    }

    pub fn read_awg_settings(&mut self) -> Result<AwgReadback> {
        let settings = self.instrument.generator_settings()?;
        let part = |percent: f64| (percent / 100.0) as f32;
        Ok(AwgReadback {
            awg_type: match settings.waveform {
                Waveform::Square => AwgType::Square,
                Waveform::Ramp => AwgType::Ramp,
                Waveform::Sine => AwgType::Sin,
                Waveform::Trapezoid => AwgType::Trap,
            },
            frequency: settings.frequency.round() as u32,
            amplitude: settings.amplitude as f32,
            offset: settings.offset as f32,
            duty_square: part(settings.duty_cycle),
            duty_ramp: part(settings.symmetry),
            trap_rise: part(settings.rise),
            trap_high: part(settings.high),
            trap_low: part(100.0 - settings.rise - settings.high - settings.fall),
        })
    }
}

/// The name of the model, like `2C72`, the way the device puts it together
/// for its own screen: C or D by whether it has a generator, 42 or 72 by
/// what follows the dash of its serial number, 40 or 70. Where the serial
/// number does not tell, the name is `2Cx2` or `2Dx2`.
pub fn model_name(has_generator: bool, serial: Option<&str>) -> String {
    let letter = if has_generator { 'D' } else { 'C' };
    let bandwidth = serial.and_then(|serial| serial.split_once('-'));
    let digits = match bandwidth {
        Some((_, rest)) if rest.starts_with("70") => "72",
        Some((_, rest)) if rest.starts_with("40") => "42",
        _ => "x2",
    };
    format!("2{letter}{digits}")
}

/// Up to what frequency the inputs of a channel let a signal through with
/// the bandwidth limit on, in Hz, whatever the model.
pub const BANDWIDTH_LIMITED_HZ: f64 = 20e6;

/// Up to what frequency the inputs of a model let a signal through, in Hz:
/// the model as [`model_name`] names it. That of the wider one if the name
/// does not tell.
///
/// The device does not filter beyond that. For a slower time base it takes
/// every so-manieth sample and leaves the others out, it does not take
/// their mean: whatever the signal has above half of the sample rate is in
/// the capture, as something of a lower frequency.
pub fn model_bandwidth_hz(model: &str) -> f64 {
    if model.ends_with("42") { 40e6 } else { 70e6 }
}
