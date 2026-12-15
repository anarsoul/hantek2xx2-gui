//! A device made in the program. It takes the commands a Hantek 2xx2 takes
//! and answers as one does, with captures of signals made here: for trying
//! what is built on this crate without a device, and for tests.
//!
//! It is a 2D72 with the firmware patch of this repository, so a capture
//! comes whole for one request. What it leaves out of what the device does:
//! the stock way of reading a capture, a packet for each request, the
//! captures in the layout of other channels after a channel was turned on
//! or off, and those with every second sample missing.

use std::collections::VecDeque;
use std::f64::consts::TAU;
use std::time::{Duration, Instant};

use crate::device::cfg::{Scale, TimeScale};
use crate::device::{DeviceInfo, UsbError};
use crate::models::hantek2xx2::{CAPTURE_NOT_READY, REPLY_MARKER};
use crate::models::hantek2xx2_codes::*;

/// What the device is talked to through. Only the virtual device so far:
/// the serial port of a real one is to come here.
pub(crate) enum Link {
    Virtual(Box<VirtualDevice>),
}

impl Link {
    pub(crate) fn info(&self) -> &DeviceInfo {
        match self {
            Self::Virtual(device) => &device.info,
        }
    }

    pub(crate) fn write(&mut self, buf: &[u8]) -> Result<usize, UsbError> {
        match self {
            Self::Virtual(device) => device.write(buf),
        }
    }

    pub(crate) fn read(&mut self, buf: &mut [u8]) -> Result<usize, UsbError> {
        match self {
            Self::Virtual(device) => device.read(buf),
        }
    }

    pub(crate) fn read_timeout(
        &mut self,
        buf: &mut [u8],
        _timeout: Duration,
    ) -> Result<usize, UsbError> {
        match self {
            // What it has to send is there at once, or never.
            Self::Virtual(device) => device.read(buf),
        }
    }

    pub(crate) fn reset(&mut self) -> Result<(), UsbError> {
        match self {
            Self::Virtual(device) => {
                device.replies.clear();
                Ok(())
            }
        }
    }

    pub(crate) fn release(&mut self) -> Result<(), UsbError> {
        match self {
            Self::Virtual(_) => Ok(()),
        }
    }
}

/// The shape of what a channel of the virtual device gets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VirtualWaveform {
    /// Nothing: 0 V.
    Off,
    Sine,
    /// A square, half of the period high, with the edges the input of the
    /// device leaves of it.
    Square,
    /// What the generator of the virtual device puts out, as if its output
    /// were wired to the channel. Frequency, amplitude and offset are those
    /// of the generator then, not of the signal.
    Generator,
}

/// What a channel of the virtual device gets, in volts at the tip of a probe
/// that is what the channel is set to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct VirtualSignal {
    pub waveform: VirtualWaveform,
    /// In Hz.
    pub frequency: f64,
    /// From the lowest to the highest, in volts.
    pub amplitude: f64,
    /// Around which it is, in volts.
    pub offset: f64,
    /// The noise the samples have, in steps of the converter, RMS.
    pub noise: f32,
}

/// The noise of the samples of a 2C72 with nothing on its input, about.
pub const VIRTUAL_NOISE: f32 = 0.4;

impl VirtualSignal {
    /// What channel `channel_no` gets until it is told otherwise: a sine of
    /// 1 kHz and 2 V on channel 1, the generator on channel 2.
    pub fn default_of(channel_no: usize) -> Self {
        Self {
            waveform: if channel_no == 2 {
                VirtualWaveform::Generator
            } else {
                VirtualWaveform::Sine
            },
            frequency: 1000.0,
            amplitude: 2.0,
            offset: 0.0,
            noise: VIRTUAL_NOISE,
        }
    }
}

/// Samples a capture takes in the memory of the device.
const MEMORY_SAMPLES: usize = 3072;
/// Samples per division of the screen, at the time bases the device is
/// fast enough for: from 500 ns per division up.
const SAMPLES_PER_DIV: f64 = 100.0;
/// The time between two samples at the faster time bases: 250 MSa/s.
const FASTEST_SAMPLE_SECS: f64 = 4e-9;
/// The byte of a sample in the middle of the screen. Positions are 0 to 200
/// with 100 in the middle, samples are 30 above them.
const SAMPLE_OF_POSITION: f64 = 30.0;
const UNITS_PER_DIV: f64 = 25.0;
/// How far beyond the trigger level the signal has to have been.
const TRIGGER_BEYOND: f64 = 10.0;
/// What the device takes to start again besides pulsing its relays.
const RESTART_BASE: Duration = Duration::from_millis(10);
/// Up to where the inputs let a signal through, with the limit and without.
const BANDWIDTH_LIMITED_HZ: f64 = 20e6;
const BANDWIDTH_HZ: f64 = 70e6;

const SERIAL: &[u8] = b"VIRTUAL000000000-70";
const PATCH_VERSION: u8 = 2;

#[derive(Clone, Copy)]
struct Channel {
    enabled: bool,
    coupling: u8,
    probe: u8,
    bandwidth_limit: bool,
    scale: u8,
    offset: u8,
}

impl Channel {
    /// Volts for a unit of the screen, 25 of them to a division.
    fn volts_per_unit(&self) -> f64 {
        let scale = Scale::my_iter()
            .nth(self.scale as usize)
            .map_or(1.0, |scale| scale.raw_value() as f64);
        let probe = 10f64.powi(self.probe.min(SCOPE_VAL_PROBE_X1000) as i32);
        scale * probe / UNITS_PER_DIV
    }
}

/// The generator, as the device keeps it.
struct Awg {
    waveform: u8,
    frequency: u32,
    /// Millivolts and whether below zero, as they are sent.
    amplitude: (u16, u8),
    offset: (u16, u8),
    duty_square: u8,
    duty_ramp: u8,
    /// Rise, high, fall, in percent.
    trap: [u8; 3],
    running: bool,
}

impl Awg {
    fn volts((millivolts, negative): (u16, u8)) -> f64 {
        let volts = millivolts as f64 / 1000.0;
        if negative == 1 { -volts } else { volts }
    }

    /// The output at `phase` of a period, 0 to 1, in volts.
    fn at(&self, phase: f64) -> f64 {
        if !self.running {
            return 0.0;
        }
        let part = |percent: u8| percent as f64 / 100.0;
        // From -1 to 1.
        let shape = match self.waveform {
            AWG_VAL_TYPE_SQUARE => {
                if phase < part(self.duty_square) {
                    1.0
                } else {
                    -1.0
                }
            }
            AWG_VAL_TYPE_RAMP => {
                let rise = part(self.duty_ramp);
                if phase < rise {
                    2.0 * phase / rise - 1.0
                } else {
                    1.0 - 2.0 * (phase - rise) / (1.0 - rise).max(1e-9)
                }
            }
            AWG_VAL_TYPE_SIN => (TAU * phase).sin(),
            AWG_VAL_TYPE_TRAP => {
                let [rise, high, fall] = self.trap.map(part);
                if phase < rise {
                    2.0 * phase / rise - 1.0
                } else if phase < rise + high {
                    1.0
                } else if phase < rise + high + fall {
                    1.0 - 2.0 * (phase - rise - high) / fall
                } else {
                    -1.0
                }
            }
            // What the arbitrary ones hold is not known here.
            _ => 0.0,
        };
        Self::volts(self.offset) + Self::volts(self.amplitude) * shape
    }

    /// The mean of the output, which AC coupling takes away.
    fn mean(&self) -> f64 {
        if !self.running {
            return 0.0;
        }
        let part = |percent: u8| percent as f64 / 100.0;
        let shape = match self.waveform {
            AWG_VAL_TYPE_SQUARE => 2.0 * part(self.duty_square) - 1.0,
            AWG_VAL_TYPE_TRAP => {
                let [rise, high, fall] = self.trap.map(part);
                high - (1.0 - rise - high - fall)
            }
            _ => 0.0,
        };
        Self::volts(self.offset) + Self::volts(self.amplitude) * shape
    }
}

pub(crate) struct VirtualDevice {
    info: DeviceInfo,
    replies: VecDeque<Vec<u8>>,
    /// Since when the signals run.
    born: Instant,
    channels: [Channel; 2],
    signals: [VirtualSignal; 2],
    running: bool,
    time_scale: u8,
    time_offset: i16,
    trigger_source: u8,
    trigger_slope: u8,
    trigger_mode: u8,
    trigger_level: u8,
    function: u8,
    dmm_mode: u8,
    awg: Awg,
    /// Pulse and waiting in ms, flags.
    restart: [u8; 3],
    /// When the capture that is being taken is complete.
    ready: Instant,
    /// For the noise.
    random: u64,
}

impl VirtualDevice {
    pub(crate) fn new() -> Self {
        let channel = |enabled| Channel {
            enabled,
            coupling: SCOPE_VAL_COUPLING_DC,
            probe: SCOPE_VAL_PROBE_X1,
            bandwidth_limit: false,
            scale: SCOPE_VAL_SCALE_1V,
            offset: 100,
        };
        let now = Instant::now();
        Self {
            info: DeviceInfo {
                vendor_id: VENDOR_ID__2D42,
                product_id: PRODUCT_ID__2D42,
                bus: "virtual".to_string(),
                address: 0,
                speed: None,
                manufacturer: Some("Hantek".to_string()),
                product: Some("2D72, virtual".to_string()),
            },
            replies: VecDeque::new(),
            born: now,
            channels: [channel(true), channel(false)],
            signals: [VirtualSignal::default_of(1), VirtualSignal::default_of(2)],
            running: true,
            time_scale: SCOPE_VAL_SCALE_TIME_200us,
            time_offset: 150,
            trigger_source: 0,
            trigger_slope: SCOPE_VAL_TRIGGER_SLOPE_RISING,
            trigger_mode: SCOPE_VAL_TRIGGER_MODE_AUTO,
            trigger_level: 100,
            function: SCREEN_VAL_SCOPE,
            dmm_mode: 5,
            awg: Awg {
                waveform: AWG_VAL_TYPE_SQUARE,
                frequency: 1000,
                amplitude: (1000, 0),
                offset: (0, 0),
                duty_square: 50,
                duty_ramp: 50,
                trap: [25, 25, 25],
                running: true,
            },
            restart: [50, 50, 0],
            ready: now,
            random: 0x9e37_79b9_7f4a_7c15,
        }
    }

    pub(crate) fn signal(&self, channel: usize) -> VirtualSignal {
        self.signals[channel]
    }

    pub(crate) fn set_signal(&mut self, channel: usize, signal: VirtualSignal) {
        self.signals[channel] = signal;
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<usize, UsbError> {
        // Nothing comes later that is not there now: no waiting for it.
        let reply = self.replies.pop_front().ok_or(UsbError::Timeout)?;
        let Some(part) = buf.get_mut(..reply.len()) else {
            return Err(UsbError::Other(format!(
                "the device sent {} bytes, more than the {} expected",
                reply.len(),
                buf.len()
            )));
        };
        part.copy_from_slice(&reply);
        Ok(reply.len())
    }

    fn write(&mut self, buf: &[u8]) -> Result<usize, UsbError> {
        if let &[_, _, low, high, command, v0, v1, v2, v3, _] = buf {
            let value = [v0, v1, v2, v3];
            match u16::from_le_bytes([low, high]) {
                FUNC_SCOPE_SETTING => self.set_scope(command, value),
                FUNC_SCOPE_READ => self.read_scope(command, value),
                FUNC_DMM_SETTING => self.dmm_mode = command,
                FUNC_DMM_READ => {
                    let reply = self.dmm_reply();
                    self.replies.push_back(reply);
                }
                FUNC_AWG_SETTING => self.set_awg(command, value),
                FUNC_AWG_READ => self.read_awg(command),
                FUNC_SCREEN_SETTING => {
                    if command == 0 && v0 <= SCREEN_VAL_AWG {
                        self.function = v0;
                    }
                    // Remote control changes nothing here: there are no
                    // keys and no screen.
                }
                FUNC_SCREEN_READ => self.read_screen(command, value),
                _ => {}
            }
        }
        Ok(buf.len())
    }

    fn set_scope(&mut self, command: u8, value: [u8; 4]) {
        let v = value[0];
        let channel = (SCOPE_ENABLE_CH2..=SCOPE_OFFSET_CH2).contains(&command) as usize;
        match command {
            SCOPE_ENABLE_CH1 | SCOPE_ENABLE_CH2 => self.channels[channel].enabled = v != 0,
            SCOPE_COUPLING_CH1 | SCOPE_COUPLING_CH2 if v <= SCOPE_VAL_COUPLING_GND => {
                self.channels[channel].coupling = v;
            }
            SCOPE_PROBE_X_CH1 | SCOPE_PROBE_X_CH2 if v <= SCOPE_VAL_PROBE_X1000 => {
                self.channels[channel].probe = v;
            }
            SCOPE_BW_LIMIT_CH1 | SCOPE_BW_LIMIT_CH2 => {
                self.channels[channel].bandwidth_limit = v != 0;
            }
            SCOPE_SCALE_CH1 | SCOPE_SCALE_CH2 if v <= SCOPE_VAL_SCALE_10V => {
                self.channels[channel].scale = v;
            }
            SCOPE_OFFSET_CH1 | SCOPE_OFFSET_CH2 if v <= 200 => {
                // The trigger level is a place on the screen, and the device
                // moves it along with the channel it is of.
                if self.trigger_source as usize == channel {
                    let moved =
                        self.trigger_level as i16 + v as i16 - self.channels[channel].offset as i16;
                    self.trigger_level = moved.clamp(0, 200) as u8;
                }
                self.channels[channel].offset = v;
            }
            SCOPE_START_STOP => {
                if v != 0 && !self.running {
                    self.restart();
                }
                self.running = v != 0;
            }
            SCOPE_SCALE_TIME if v <= SCOPE_VAL_SCALE_TIME_500s => {
                self.time_scale = v;
                self.restart();
            }
            SCOPE_OFFSET_TIME => {
                self.time_offset = i16::from_le_bytes([value[0], value[1]]);
            }
            SCOPE_TRIGGER_SOURCE if v <= 1 => self.trigger_source = v,
            SCOPE_TRIGGER_SLOPE if v <= SCOPE_VAL_TRIGGER_SLOPE_BOTH => self.trigger_slope = v,
            SCOPE_TRIGGER_MODE if v <= SCOPE_VAL_TRIGGER_MODE_SINGLE => self.trigger_mode = v,
            SCOPE_TRIGGER_LEVEL if v <= 200 => self.trigger_level = v,
            SCOPE_AUTO_SETTING => self.auto_set(),
            // 0x17 among them, the self-calibration: there is nothing to
            // calibrate.
            _ => {}
        }
    }

    fn read_scope(&mut self, command: u8, value: [u8; 4]) {
        match command {
            SCOPE_READ_SETTINGS => {
                let mut reply = vec![REPLY_MARKER, 25, 0, SCOPE_READ_SETTINGS];
                for channel in &self.channels {
                    reply.extend([
                        channel.enabled as u8,
                        channel.coupling,
                        channel.probe,
                        channel.bandwidth_limit as u8,
                        channel.scale,
                        channel.offset,
                    ]);
                }
                reply.extend([self.running as u8, 0, self.time_scale]);
                reply.extend(self.time_offset.to_le_bytes());
                reply.extend([
                    self.trigger_source,
                    self.trigger_slope,
                    self.trigger_mode,
                    self.trigger_level,
                ]);
                self.replies.push_back(reply);
            }
            SCOPE_START_RECV => {
                // The device adds the two values up.
                let total = u16::from_le_bytes([value[0], value[1]]) as usize
                    + u16::from_le_bytes([value[2], value[3]]) as usize;
                let reply = if total == 0 {
                    Vec::new()
                } else {
                    self.capture(total)
                        .unwrap_or_else(|| CAPTURE_NOT_READY.to_vec())
                };
                self.replies.push_back(reply);
            }
            _ => {}
        }
    }

    fn set_awg(&mut self, command: u8, value: [u8; 4]) {
        let level = (u16::from_le_bytes([value[0], value[1]]), value[2]);
        match command {
            AWG_TYPE if value[0] <= AWG_VAL_TYPE_ARB4 => self.awg.waveform = value[0],
            AWG_FREQ => self.awg.frequency = u32::from_le_bytes(value).max(1),
            AWG_AMPLITUDE => self.awg.amplitude = level,
            AWG_OFFSET => self.awg.offset = level,
            AWG_SQUARE_DUTY => self.awg.duty_square = value[0].min(100),
            AWG_RAMP_DUTY => self.awg.duty_ramp = value[0].min(100),
            AWG_TRAP_DUTY => self.awg.trap = [value[0], value[1], value[2]],
            AWG_START_STOP => self.awg.running = value[0] != 0,
            _ => {}
        }
    }

    fn read_awg(&mut self, command: u8) {
        let level = |(millivolts, negative): (u16, u8)| {
            let [low, high] = millivolts.to_le_bytes();
            [low, high, negative, 0]
        };
        let value = match command {
            AWG_TYPE => [self.awg.waveform, 0, 0, 0],
            AWG_FREQ => self.awg.frequency.to_le_bytes(),
            AWG_AMPLITUDE => level(self.awg.amplitude),
            AWG_OFFSET => level(self.awg.offset),
            AWG_SQUARE_DUTY => [self.awg.duty_square, 0, 0, 0],
            AWG_RAMP_DUTY => [self.awg.duty_ramp, 0, 0, 0],
            AWG_TRAP_DUTY => {
                let [rise, high, fall] = self.awg.trap;
                // The device tells the low part where it was sent the
                // falling one.
                let low = 100u8.saturating_sub(rise.saturating_add(high).saturating_add(fall));
                [rise, high, low, 0]
            }
            _ => return,
        };
        let mut reply = vec![REPLY_MARKER, 10, 2, command];
        reply.extend(value);
        reply.extend([0, REPLY_MARKER]);
        self.replies.push_back(reply);
    }

    fn read_screen(&mut self, command: u8, value: [u8; 4]) {
        let reply = match command {
            0 => vec![REPLY_MARKER, 5, 3, 0, self.function],
            SCREEN_READ_KEYS => {
                let mut reply = vec![0; 64];
                reply[..4].copy_from_slice(&[REPLY_MARKER, 64, 3, 2]);
                reply
            }
            SCREEN_READ_HAS_AWG => vec![REPLY_MARKER, 5, 3, SCREEN_REPLY_HAS_AWG, 1],
            SCREEN_READ_SERIAL => {
                let mut reply = vec![0; 40];
                reply[..4].copy_from_slice(&[REPLY_MARKER, 40, 3, SCREEN_READ_SERIAL]);
                reply[4..4 + SERIAL.len()].copy_from_slice(SERIAL);
                reply
            }
            SCREEN_READ_PATCH => vec![
                REPLY_MARKER,
                6,
                3,
                SCREEN_READ_PATCH,
                PATCH_VERSION,
                PATCH_CAPTURE_IN_ONE | PATCH_RESTART_TIMING | PATCH_REREAD,
            ],
            SCREEN_READ_RESTART => {
                if value[3] == RESTART_SET {
                    self.restart = if value[0] == 0 || value[1] == 0 {
                        [50, 50, 0]
                    } else {
                        [value[0], value[1], value[2] & RESTART_SKIP_OFF]
                    };
                }
                let [pulse, settle, flags] = self.restart;
                vec![
                    REPLY_MARKER,
                    7,
                    3,
                    SCREEN_READ_RESTART,
                    pulse,
                    settle,
                    flags,
                ]
            }
            _ => return,
        };
        self.replies.push_back(reply);
    }

    /// What the multimeter shows: a steady value for each of its modes.
    fn dmm_reply(&self) -> Vec<u8> {
        // AC or DC, decimals, digits, prefix, unit.
        let (ac, decimals, digits, prefix, unit): (u8, u8, [u8; 4], u8, u8) = match self.dmm_mode {
            0 => (2, 3, [0, 1, 2, 5], 0xff, 0),
            1 => (1, 3, [0, 2, 5, 0], 0xff, 0),
            2 => (2, 2, [1, 2, 5, 0], 2, 0),
            3 => (1, 2, [2, 5, 0, 0], 2, 0),
            4 => (1, 1, [3, 3, 0, 0], 2, 1),
            5 => (1, 3, [3, 3, 0, 0], 0xff, 1),
            6 => (2, 3, [0, 7, 0, 7], 0xff, 1),
            7 => (0, 1, [1, 0, 0, 0], 0, 3),
            8 => (0, 3, [4, 7, 0, 0], 3, 2),
            // Nothing between the leads.
            9 => (0, 1, [b' ', 0, b'L', 0], 0xff, 2),
            _ => (0, 3, [b' ', 0, b'L', 0], 0xff, 1),
        };
        let [d0, d1, d2, d3] = digits;
        vec![
            REPLY_MARKER,
            11,
            1,
            self.dmm_mode,
            ac,
            0,
            decimals,
            d0,
            d1,
            d2,
            d3,
            prefix,
            unit,
            REPLY_MARKER,
        ]
    }

    /// The time between two samples at the time base.
    fn sample_secs(&self) -> f64 {
        let per_div = TimeScale::my_iter()
            .nth(self.time_scale as usize)
            .map_or(1e-3, |scale| scale.secs_per_div());
        (per_div / SAMPLES_PER_DIV).max(FASTEST_SAMPLE_SECS)
    }

    /// Samples per division of the screen: fewer than a hundred where the
    /// device can not sample any faster.
    fn samples_per_div(&self) -> f64 {
        let per_div = TimeScale::my_iter()
            .nth(self.time_scale as usize)
            .map_or(1e-3, |scale| scale.secs_per_div());
        per_div / self.sample_secs()
    }

    /// Starts on a new capture: the relays are pulsed, then the memory is
    /// filled, all of it, before anything of it can be had.
    fn restart(&mut self) {
        let [pulse, settle, flags] = self.restart;
        let pulsed = if flags & RESTART_SKIP_OFF != 0 {
            self.channels.iter().filter(|it| it.enabled).count() as u32
        } else {
            2
        };
        let relays = Duration::from_millis(pulse as u64 + settle as u64) * pulsed;
        let filling = Duration::from_secs_f64(MEMORY_SAMPLES as f64 * self.sample_secs());
        self.ready = Instant::now() + RESTART_BASE + relays + filling;
    }

    /// The input of a channel at `secs`, in volts, as its coupling lets it
    /// through, without noise.
    fn volts(&self, channel: usize, secs: f64) -> f64 {
        let settings = &self.channels[channel];
        if settings.coupling == SCOPE_VAL_COUPLING_GND {
            return 0.0;
        }
        let signal = &self.signals[channel];
        let ac = settings.coupling == SCOPE_VAL_COUPLING_AC;
        match signal.waveform {
            VirtualWaveform::Off => 0.0,
            VirtualWaveform::Sine => {
                let offset = if ac { 0.0 } else { signal.offset };
                offset + signal.amplitude / 2.0 * (TAU * signal.frequency * secs).sin()
            }
            VirtualWaveform::Square => {
                let offset = if ac { 0.0 } else { signal.offset };
                let phase = (signal.frequency * secs).rem_euclid(1.0);
                // A single pole where the input ends: each edge goes
                // towards its level as fast as that allows. The edge
                // before it has long settled, but for a square near that
                // frequency itself.
                let pole = TAU
                    * if settings.bandwidth_limit {
                        BANDWIDTH_LIMITED_HZ
                    } else {
                        BANDWIDTH_HZ
                    };
                let (level, since) = if phase < 0.5 {
                    (1.0, phase)
                } else {
                    (-1.0, phase - 0.5)
                };
                let left = (-pole * since / signal.frequency.max(1e-9)).exp();
                offset + signal.amplitude / 2.0 * level * (1.0 - 2.0 * left)
            }
            VirtualWaveform::Generator => {
                let phase = (self.awg.frequency as f64 * secs).rem_euclid(1.0);
                self.awg.at(phase) - if ac { self.awg.mean() } else { 0.0 }
            }
        }
    }

    /// Where on the screen a channel is at `secs`: 0 to 200 and beyond.
    fn position(&self, channel: usize, secs: f64) -> f64 {
        let settings = &self.channels[channel];
        settings.offset as f64 + self.volts(channel, secs) / settings.volts_per_unit()
    }

    /// Noise of about 1 RMS: the sum of a few even ones.
    fn noise(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..4 {
            // xorshift64.
            self.random ^= self.random << 13;
            self.random ^= self.random >> 7;
            self.random ^= self.random << 17;
            sum += (self.random >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        }
        // Four of a variance of 1/12 each.
        sum * 3f64.sqrt()
    }

    /// When the signal of the trigger source next crosses the level as the
    /// slope wants it, after `from`, within the memory of a capture.
    fn trigger(&self, from: f64) -> Option<f64> {
        let source = self.trigger_source as usize;
        let level = self.trigger_level as f64;
        let step = self.sample_secs();
        let rising = self.trigger_slope != SCOPE_VAL_TRIGGER_SLOPE_FALLING;
        let falling = self.trigger_slope != SCOPE_VAL_TRIGGER_SLOPE_RISING;
        // Whether the signal has been far enough below and above.
        let (mut below, mut above) = (false, false);
        let mut before = self.position(source, from);
        for index in 1..=MEMORY_SAMPLES {
            let secs = from + index as f64 * step;
            let now = self.position(source, secs);
            below |= before <= level - TRIGGER_BEYOND;
            above |= before >= level + TRIGGER_BEYOND;
            let crossed = (rising && below && before < level && now >= level)
                || (falling && above && before > level && now <= level);
            if crossed {
                // Where between the two samples it was at the level.
                let part = (level - before) / (now - before);
                return Some(secs - step + part * step);
            }
            before = now;
        }
        None
    }

    /// A capture of `total` bytes, or `None` while there is none: the
    /// memory is not full yet, or nothing triggered.
    fn capture(&mut self, total: usize) -> Option<Vec<u8>> {
        let now = Instant::now();
        if self.running && now < self.ready {
            return None;
        }
        let from = now.duration_since(self.born).as_secs_f64();
        let trigger = match self.trigger(from) {
            Some(trigger) => trigger,
            // Auto does not wait for long.
            None if self.trigger_mode == SCOPE_VAL_TRIGGER_MODE_AUTO => from,
            None => return None,
        };

        let enabled: Vec<usize> = (0..2).filter(|&it| self.channels[it].enabled).collect();
        // With no channel on the device still sends: of the first.
        let enabled = if enabled.is_empty() { vec![0] } else { enabled };
        let step = self.sample_secs();
        let count = total.div_ceil(enabled.len());
        // The middle of the data is the middle of the screen, and the
        // trigger is the time offset from its left edge, 6 divisions from
        // the middle.
        let trigger_at = count as f64 / 2.0
            + (self.time_offset as f64 / UNITS_PER_DIV - 6.0) * self.samples_per_div();
        let mut data = Vec::with_capacity(count * enabled.len());
        for index in 0..count {
            let secs = trigger + (index as f64 - trigger_at) * step;
            for &channel in &enabled {
                let noise = self.noise() * self.signals[channel].noise as f64;
                let sample = self.position(channel, secs) + SAMPLE_OF_POSITION + noise;
                data.push(sample.round().clamp(0.0, 255.0) as u8);
            }
        }
        data.truncate(total);

        // Reading a capture starts the scope again, a stopped one too.
        self.running = true;
        self.restart();
        Some(data)
    }

    /// What the Auto key does: a scale and a place for each channel that
    /// is on and has a signal, a time base that shows a few periods, the
    /// trigger in the middle of the first of them.
    fn auto_set(&mut self) {
        let mut period = None;
        let mut source = None;
        for channel in 0..2 {
            if !self.channels[channel].enabled {
                continue;
            }
            self.channels[channel].coupling = SCOPE_VAL_COUPLING_DC;
            let signal = self.signals[channel];
            let (frequency, amplitude, middle) = match signal.waveform {
                VirtualWaveform::Off => continue,
                VirtualWaveform::Generator if !self.awg.running => continue,
                VirtualWaveform::Generator => (
                    self.awg.frequency as f64,
                    2.0 * Awg::volts(self.awg.amplitude).abs(),
                    Awg::volts(self.awg.offset),
                ),
                _ => (signal.frequency, signal.amplitude, signal.offset),
            };
            if amplitude <= 0.0 {
                continue;
            }
            // The signal over no more than four of the eight divisions, and
            // all of it on the screen with its zero.
            let probe = 10f64.powi(self.channels[channel].probe as i32);
            let needed = (amplitude / 4.0).max((middle.abs() + amplitude / 2.0) / 3.5);
            let scale = Scale::my_iter()
                .position(|scale| scale.raw_value() as f64 * probe >= needed)
                .unwrap_or(SCOPE_VAL_SCALE_10V as usize);
            self.channels[channel].scale = scale as u8;
            let units = middle / self.channels[channel].volts_per_unit();
            let offset = (100.0 - units).round().clamp(0.0, 200.0);
            self.channels[channel].offset = offset as u8;
            if source.is_none() {
                source = Some((channel, (offset + units).round().clamp(0.0, 200.0) as u8));
                period = Some(1.0 / frequency.max(1e-9));
            }
        }
        if let (Some((channel, level)), Some(period)) = (source, period) {
            self.trigger_source = channel as u8;
            self.trigger_level = level;
            self.trigger_mode = SCOPE_VAL_TRIGGER_MODE_AUTO;
            self.trigger_slope = SCOPE_VAL_TRIGGER_SLOPE_RISING;
            self.time_offset = 150;
            // Three periods on the twelve divisions, or more.
            self.time_scale = TimeScale::my_iter()
                .position(|scale| scale.secs_per_div() * 12.0 >= 3.0 * period * (1.0 - 1e-9))
                .unwrap_or(SCOPE_VAL_SCALE_TIME_500s as usize) as u8;
        }
        self.running = true;
        self.restart();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::cfg::{
        AwgType, Coupling, DeviceFunction, DmmMode, Probe, TriggerMode, TriggerSlope,
    };
    use crate::models::hantek2xx2::{Hantek2xx2, RestartTiming};

    /// A virtual device that is quick about its captures, at 100 us per
    /// division: a sample every microsecond.
    fn device() -> Hantek2xx2 {
        let mut device = Hantek2xx2::open_virtual(Duration::from_secs(2));
        device.reset_capture_state().unwrap();
        device
            .set_restart_timing(RestartTiming {
                pulse_ms: 1,
                settle_ms: 1,
                skip_off: true,
            })
            .unwrap();
        device.set_time_scale(TimeScale::us100).unwrap();
        device
    }

    fn quiet(waveform: VirtualWaveform, frequency: f64, amplitude: f64) -> VirtualSignal {
        VirtualSignal {
            waveform,
            frequency,
            amplitude,
            offset: 0.0,
            noise: 0.0,
        }
    }

    #[test]
    fn tells_what_it_is() {
        let mut device = Hantek2xx2::open_virtual(Duration::from_secs(1));
        assert!(device.is_virtual());
        assert_eq!(device.read_model().unwrap(), "2D72");
        assert!(device.read_has_generator().unwrap());
        let patch = device.read_firmware_patch().unwrap().unwrap();
        assert!(patch.capture_in_one && patch.restart_timing);
        assert_eq!(device.read_restart_timing().unwrap(), RestartTiming::STOCK);
        assert_eq!(device.read_keys().unwrap(), Vec::<u8>::new());
        assert_eq!(
            device.read_device_function().unwrap(),
            DeviceFunction::Scope
        );
        device.set_device_function(DeviceFunction::AWG).unwrap();
        assert_eq!(device.read_device_function().unwrap(), DeviceFunction::AWG);
    }

    #[test]
    fn keeps_what_it_is_set_to() {
        let mut device = device();
        device.enable_channel(2).unwrap();
        device.set_channel_coupling(2, Coupling::AC).unwrap();
        device.set_channel_probe(2, Probe::X10).unwrap();
        device.set_channel_scale(2, Scale::mv200).unwrap();
        device.set_channel_offset(2, 60).unwrap();
        device.channel_enable_bandwidth_limit(2).unwrap();
        device.set_time_offset(40).unwrap();
        device.set_trigger_source(2).unwrap();
        device.set_trigger_slope(TriggerSlope::Both).unwrap();
        device.set_trigger_mode(TriggerMode::Normal).unwrap();
        device.set_trigger_level(77).unwrap();
        device.stop().unwrap();

        let settings = device.read_scope_settings().unwrap();
        let channel = &settings.channels[1];
        assert!(channel.enabled && channel.bandwidth_limit);
        assert_eq!(
            (channel.coupling, channel.probe, channel.scale),
            (0, 1, SCOPE_VAL_SCALE_200mV)
        );
        assert_eq!(channel.offset, 60);
        assert!(!settings.running);
        assert_eq!(settings.time_scale, SCOPE_VAL_SCALE_TIME_100us);
        assert_eq!(settings.time_offset, 40);
        assert_eq!(
            (settings.trigger_source, settings.trigger_slope),
            (1, SCOPE_VAL_TRIGGER_SLOPE_BOTH)
        );
        assert_eq!(settings.trigger_mode, SCOPE_VAL_TRIGGER_MODE_NORMAL);
        assert_eq!(settings.trigger_level, 77);

        // The level goes along with the channel it is of.
        device.set_channel_offset(2, 70).unwrap();
        assert_eq!(device.read_scope_settings().unwrap().trigger_level, 87);
    }

    #[test]
    fn captures_at_the_trigger() {
        let mut device = device();
        // 2 V over two divisions of 1 V, around the middle of the screen.
        device
            .set_virtual_signal(1, quiet(VirtualWaveform::Sine, 1000.0, 2.0))
            .unwrap();
        for (slope, rises) in [(TriggerSlope::Rising, true), (TriggerSlope::Falling, false)] {
            device.set_trigger_slope(slope).unwrap();
            let data = device.capture(&[1], 1200).unwrap();
            assert_eq!(data.len(), 1200);
            // The trigger is in the middle of the screen: at the level, the
            // middle too, and on its way as the slope says.
            assert!(data[600].abs_diff(130) <= 1, "{}", data[600]);
            assert_eq!(data[650] > data[550], rises);
            // A period is 1000 samples, a quarter of it to the top.
            let top = if rises { data[850] } else { data[350] };
            assert!(top.abs_diff(155) <= 1, "{top}");
        }

        // Two divisions to the left, and the trigger is 200 samples earlier.
        device.set_trigger_slope(TriggerSlope::Rising).unwrap();
        device.set_time_offset(100).unwrap();
        let data = device.capture(&[1], 1200).unwrap();
        assert!(data[400].abs_diff(130) <= 1);
        assert!(data[650].abs_diff(155) <= 1);
    }

    #[test]
    fn both_channels_alternate() {
        let mut device = device();
        device.enable_channel(2).unwrap();
        device.set_channel_offset(2, 50).unwrap();
        device
            .set_virtual_signal(2, quiet(VirtualWaveform::Off, 1.0, 0.0))
            .unwrap();
        let data = device.capture(&[1, 2], 600).unwrap();
        assert_eq!(data.len(), 1200);
        // Channel 2 is at its place, two divisions below the middle.
        assert!(data.iter().skip(1).step_by(2).all(|&sample| sample == 80));
        assert!(data.iter().step_by(2).any(|&sample| sample > 150));
    }

    #[test]
    fn coupling_and_probe() {
        let mut device = device();
        let mut signal = quiet(VirtualWaveform::Sine, 1000.0, 2.0);
        signal.offset = 2.0;
        device.set_virtual_signal(1, signal).unwrap();
        let mean = |data: &[u8]| data.iter().map(|&it| it as f32).sum::<f32>() / data.len() as f32;
        // A period is 1000 samples.
        let data = device.capture(&[1], 1000).unwrap();
        assert!((mean(&data) - 180.0).abs() < 1.0);
        device.set_channel_coupling(1, Coupling::AC).unwrap();
        let data = device.capture(&[1], 1000).unwrap();
        assert!((mean(&data) - 130.0).abs() < 1.0);
        device.set_channel_coupling(1, Coupling::GND).unwrap();
        // Nothing to trigger on, and Auto does not wait.
        let data = device.capture(&[1], 1000).unwrap();
        assert!(data.iter().all(|&sample| sample == 130));
        // A probe of ten times makes ten times the volts a division.
        device.set_channel_coupling(1, Coupling::DC).unwrap();
        device.set_channel_probe(1, Probe::X10).unwrap();
        let data = device.capture(&[1], 1000).unwrap();
        assert!((mean(&data) - 135.0).abs() < 1.0);
    }

    #[test]
    fn waits_for_a_trigger() {
        let mut device = device();
        device.set_trigger_mode(TriggerMode::Normal).unwrap();
        // The level is above all of the signal.
        device.set_trigger_level(180).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(device.try_capture(1200).unwrap(), None);
        device.set_trigger_level(110).unwrap();
        assert!(device.try_capture(1200).unwrap().is_some());
        // The next one is not there at once.
        assert_eq!(device.try_capture(1200).unwrap(), None);
    }

    #[test]
    fn generator_on_a_channel() {
        let mut device = device();
        device
            .set_virtual_signal(1, quiet(VirtualWaveform::Generator, 1.0, 0.0))
            .unwrap();
        device.set_awg_type(AwgType::Square).unwrap();
        device.set_awg_frequency(2000).unwrap();
        device.set_awg_amplitude(1.5).unwrap();
        // The peak: none below zero.
        assert!(device.set_awg_amplitude(-1.5).is_err());
        device.set_awg_offset(-0.5).unwrap();
        device.set_awg_duty_square(0.25).unwrap();
        device.awg_start().unwrap();
        let read = device.read_awg_settings().unwrap();
        assert_eq!(read.awg_type, AwgType::Square);
        assert_eq!(read.frequency, 2000);
        assert_eq!((read.amplitude, read.offset), (1.5, -0.5));
        assert_eq!(read.duty_square, 0.25);

        // 1 V and -2 V, a quarter of the period of 500 samples high.
        device.set_trigger_level(90).unwrap();
        let data = device.capture(&[1], 1000).unwrap();
        let high = data.iter().filter(|&&sample| sample == 155).count();
        let low = data.iter().filter(|&&sample| sample == 80).count();
        assert_eq!((high, low), (250, 750));

        device.awg_stop().unwrap();
        let data = device.capture(&[1], 1000).unwrap();
        assert!(data.iter().all(|&sample| sample == 130));
    }

    #[test]
    fn auto_set_finds_the_signal() {
        let mut device = device();
        let mut signal = quiet(VirtualWaveform::Sine, 50e3, 0.3);
        signal.offset = 1.0;
        device.set_virtual_signal(1, signal).unwrap();
        device.auto_set().unwrap();
        let settings = device.read_scope_settings().unwrap();
        // Up to 1.15 V, within three and a half divisions of 500 mV.
        assert_eq!(settings.channels[0].scale, SCOPE_VAL_SCALE_500mV);
        // Three periods are 60 us: 5 us a division.
        assert_eq!(settings.time_scale, SCOPE_VAL_SCALE_TIME_5us);
        // The zero two divisions below the middle, the level in the middle
        // of the signal.
        assert_eq!(settings.channels[0].offset, 50);
        assert_eq!(settings.trigger_level, 100);
    }

    #[test]
    fn multimeter() {
        let mut device = device();
        device.set_dmm_mode(DmmMode::DcV).unwrap();
        let reading = device.read_dmm().unwrap();
        assert_eq!(reading.mode, Some(DmmMode::DcV));
        assert_eq!(reading.to_string(), "3.300 V DC");
        device.set_dmm_mode(DmmMode::Continuity).unwrap();
        assert!(device.read_dmm().unwrap().is_overload());
    }

    #[test]
    fn square_has_edges() {
        let mut device = device();
        device.set_time_scale(TimeScale::ns500).unwrap();
        device
            .set_virtual_signal(1, quiet(VirtualWaveform::Square, 1e6, 2.0))
            .unwrap();
        device.channel_enable_bandwidth_limit(1).unwrap();
        let data = device.capture(&[1], 1200).unwrap();
        // 5 ns a sample: the edge at the trigger is not there at once, with
        // 8 ns for the 20 MHz to get most of the way.
        assert!(data[602] < 150 && data[620] == 155, "{:?}", &data[598..625]);
    }
}
