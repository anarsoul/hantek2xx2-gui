//! UI-side copy of the device settings.
//!
//! What the controls show. On connect it is taken over from the device; what
//! is changed here goes to the device as the difference to what was applied,
//! and what the device reads back afterwards, changed by its keys or by
//! itself, is taken over again.

use hantek2xx2_lib::device::cfg::{
    AwgType, Coupling, DeviceFunction, Probe, Scale, TimeScale, TriggerMode, TriggerSlope,
};
use hantek2xx2_lib::instrument::{self, ScopeSettings, TimeMode, TriggerState};
use hantek2xx2_lib::models::hantek2xx2::{AWG_MAX_LEVEL, AwgReadback, Hantek2xx2, Hantek2xx2Error};

pub const NUM_CHANNELS: usize = 2;

/// Vertical divisions on screen, and device units per division.
pub const V_DIVS: f32 = 8.0;
/// Horizontal divisions on the screen of the device.
pub const H_DIVS: f32 = 12.0;
/// Device units per division, for offsets and trigger level.
pub const UNITS_PER_DIV: f32 = 25.0;

pub type Action = Box<dyn FnOnce(&mut Hantek2xx2) -> Result<(), Hantek2xx2Error> + Send>;

#[derive(Clone, PartialEq)]
pub struct ChannelSettings {
    pub enabled: bool,
    pub coupling: Coupling,
    pub probe: Probe,
    pub scale: Scale,
    /// Vertical position, in divisions from screen centre.
    pub offset_div: f32,
    pub bw_limit: bool,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub function: DeviceFunction,
    pub channels: [ChannelSettings; NUM_CHANNELS],
    pub time_scale: TimeScale,
    /// Horizontal position, in divisions from screen centre.
    pub time_offset_div: f32,
    /// 1-based channel number.
    pub trigger_source: usize,
    pub trigger_slope: TriggerSlope,
    pub trigger_mode: TriggerMode,
    /// Trigger level, in divisions from screen centre.
    pub trigger_level_div: f32,
    /// The roll mode: the signal moves across the screen as it comes, and
    /// nothing waits for a trigger. The device has it from 100 ms/div on.
    pub roll: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let channel = |enabled| ChannelSettings {
            enabled,
            coupling: Coupling::DC,
            probe: Probe::X1,
            scale: Scale::v1,
            offset_div: 0.0,
            bw_limit: false,
        };
        Self {
            function: DeviceFunction::Scope,
            channels: [channel(true), channel(false)],
            time_scale: TimeScale::ms1,
            time_offset_div: 0.0,
            trigger_source: 1,
            trigger_slope: TriggerSlope::Rising,
            trigger_mode: TriggerMode::Auto,
            trigger_level_div: 0.0,
            roll: false,
        }
    }
}

fn div_to_units(div: f32, half_span_divs: f32) -> f32 {
    ((div + half_span_divs) * UNITS_PER_DIV)
        .round()
        .clamp(0.0, 2.0 * half_span_divs * UNITS_PER_DIV)
}

/// Takes over a position the device reports, unless it is the one known
/// here already: the controls round a little differently, and a value that
/// changes by that would be sent to the device again, over and over.
fn take_units(div: &mut f32, units: f32, half_span_divs: f32) {
    if div_to_units(*div, half_span_divs) != units {
        *div = units / UNITS_PER_DIV - half_span_divs;
    }
}

/// The slowest time base without the roll mode is below this.
pub const ROLL_FROM_SECS: f64 = 0.1;

/// The error of the device for something that cannot be done as it is set.
const SETTINGS_CONFLICT: i32 = -221;

/// The step of `steps` that is nearest to `value`, as a ratio: what the
/// device reports is a step, but for how it is written and worked out.
fn nearest<T>(steps: impl Iterator<Item = T>, value: f64, of: impl Fn(&T) -> f64) -> Option<T> {
    let distance = |step: &T| (of(step) / value).ln().abs();
    steps.min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

/// A voltage as a place on the screen, in units from its lower edge, at a
/// V/div. The device keeps positions and the trigger level so.
fn volts_to_units(volts: f64, volts_per_div: f64) -> f32 {
    let span = V_DIVS * UNITS_PER_DIV;
    (span / 2.0 + (volts * f64::from(UNITS_PER_DIV) / volts_per_div).round() as f32)
        .clamp(0.0, span)
}

impl ChannelSettings {
    /// V/div at the tip of the probe, as the device counts.
    pub fn volts_per_div(&self) -> f64 {
        f64::from(self.scale.raw_value()) * f64::from(probe_factor(&self.probe))
    }
}

impl Settings {
    /// Takes over what the device reports now, after `apply` has been used
    /// once.
    ///
    /// But for whether the channels are on if the scope is stopped: it then
    /// reports the channels of the capture it holds. A channel turned on or
    /// off meanwhile, here or with its keys, it does not tell before it is
    /// started. What is known here is the better guess then.
    pub fn follow(&mut self, read: &ScopeSettings) {
        let enabled: Vec<bool> = self.channels.iter().map(|c| c.enabled).collect();
        self.apply(read);
        if read.state == TriggerState::Stopped {
            for (channel, enabled) in self.channels.iter_mut().zip(enabled) {
                channel.enabled = enabled;
            }
        }
    }

    /// Takes over what the device reports. Values this program does not know
    /// are left as they are; they get sent to the device with the next sync.
    pub fn apply(&mut self, read: &ScopeSettings) {
        for (channel, read) in self.channels.iter_mut().zip(&read.channels) {
            channel.enabled = read.on;
            channel.bw_limit = read.bandwidth_limit;
            take_units(
                &mut channel.offset_div,
                volts_to_units(read.offset, read.scale),
                V_DIVS / 2.0,
            );
            channel.coupling = match read.coupling {
                instrument::Coupling::Ac => Coupling::AC,
                instrument::Coupling::Dc => Coupling::DC,
                instrument::Coupling::Ground => Coupling::GND,
            };
            let probe = Probe::my_iter().find(|probe| probe_factor(probe) as u32 == read.probe);
            if let Some(probe) = probe {
                // V/div is told at the tip of the probe.
                let at_input = read.scale / f64::from(read.probe);
                let scale = nearest(Scale::my_iter(), at_input, |it| f64::from(it.raw_value()));
                channel.probe = probe;
                channel.scale = scale.unwrap_or(channel.scale.clone());
            }
        }
        if let Some(scale) = nearest(TimeScale::my_iter(), read.time_scale, |it| {
            it.secs_per_div()
        }) {
            self.time_scale = scale;
        }
        // The device can have its trigger point beyond the edges of the
        // screen, the controls here can not. It tells the time of the
        // middle of the screen, from the trigger.
        let span = H_DIVS * UNITS_PER_DIV;
        let units = (read.time_offset * f64::from(UNITS_PER_DIV) / read.time_scale).round() as f32;
        take_units(
            &mut self.time_offset_div,
            (span / 2.0 - units).clamp(0.0, span),
            H_DIVS / 2.0,
        );
        self.roll = read.time_mode == TimeMode::Roll;
        let source = usize::from(read.trigger.source);
        if (1..=NUM_CHANNELS).contains(&source) {
            self.trigger_source = source;
            // The level is a place on the screen, that of its voltage on
            // the channel it is of.
            let channel = &read.channels[source - 1];
            take_units(
                &mut self.trigger_level_div,
                volts_to_units(read.trigger.level + channel.offset, channel.scale),
                V_DIVS / 2.0,
            );
        }
        self.trigger_slope = match read.trigger.slope {
            instrument::Slope::Rising => TriggerSlope::Rising,
            instrument::Slope::Falling => TriggerSlope::Falling,
            instrument::Slope::Either => TriggerSlope::Both,
        };
        self.trigger_mode = match read.trigger.sweep {
            instrument::Sweep::Auto => TriggerMode::Auto,
            // The single capture is taken from here, with the device in
            // the normal sweep: see `diff`.
            instrument::Sweep::Normal if self.trigger_mode == TriggerMode::Single => {
                TriggerMode::Single
            }
            instrument::Sweep::Normal => TriggerMode::Normal,
            instrument::Sweep::Single => TriggerMode::Single,
        };
    }

    pub fn enabled_channels(&self) -> Vec<usize> {
        (1..=NUM_CHANNELS)
            .filter(|ch| self.channels[ch - 1].enabled)
            .collect()
    }

    /// The settings of the scope as lines, a name, `=` and a value each:
    /// what a preset keeps of them. Not the function of the device.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (idx, channel) in self.channels.iter().enumerate() {
            let ch = idx + 1;
            text += &format!("ch{ch}_enabled={}\n", channel.enabled);
            text += &format!("ch{ch}_scale={}\n", channel.scale);
            text += &format!("ch{ch}_position={}\n", channel.offset_div);
            text += &format!("ch{ch}_probe={}\n", channel.probe);
            text += &format!("ch{ch}_coupling={}\n", channel.coupling);
            text += &format!("ch{ch}_bandwidth_limit={}\n", channel.bw_limit);
        }
        text += &format!("time_scale={}\n", self.time_scale);
        text += &format!("time_position={}\n", self.time_offset_div);
        text += &format!("time_roll={}\n", self.roll);
        text += &format!("trigger_source={}\n", self.trigger_source);
        text += &format!("trigger_slope={}\n", self.trigger_slope);
        text += &format!("trigger_mode={}\n", self.trigger_mode);
        text += &format!("trigger_level={}\n", self.trigger_level_div);
        text
    }

    /// Takes a value of the settings, if `key` is one of them: `None` if
    /// it is not, else whether the value was understood. What is not
    /// understood stays as it is.
    pub fn take(&mut self, key: &str, value: &str) -> Option<bool> {
        fn set<T>(to: &mut T, value: Option<T>) -> bool {
            let understood = value.is_some();
            if let Some(value) = value {
                *to = value;
            }
            understood
        }
        // A position, in divisions from the centre, as far as the screen
        // goes.
        fn position(value: &str, limit: f32) -> Option<f32> {
            let div = value.parse::<f32>().ok()?;
            div.is_finite().then(|| div.clamp(-limit, limit))
        }
        let on = match value {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        };
        for (idx, channel) in self.channels.iter_mut().enumerate() {
            let Some(key) = key.strip_prefix(&format!("ch{}_", idx + 1)) else {
                continue;
            };
            return Some(match key {
                "enabled" => set(&mut channel.enabled, on),
                "scale" => set(&mut channel.scale, value.parse().ok()),
                "position" => set(&mut channel.offset_div, position(value, V_DIVS / 2.0)),
                "probe" => set(&mut channel.probe, value.parse().ok()),
                "coupling" => set(&mut channel.coupling, value.parse().ok()),
                "bandwidth_limit" => set(&mut channel.bw_limit, on),
                _ => return None,
            });
        }
        Some(match key {
            "time_scale" => set(&mut self.time_scale, value.parse().ok()),
            "time_position" => set(&mut self.time_offset_div, position(value, H_DIVS / 2.0)),
            "time_roll" => set(&mut self.roll, on),
            "trigger_source" => set(
                &mut self.trigger_source,
                value
                    .parse()
                    .ok()
                    .filter(|channel| (1..=NUM_CHANNELS).contains(channel)),
            ),
            "trigger_slope" => set(&mut self.trigger_slope, value.parse().ok()),
            "trigger_mode" => set(&mut self.trigger_mode, value.parse().ok()),
            "trigger_level" => set(&mut self.trigger_level_div, position(value, V_DIVS / 2.0)),
            _ => return None,
        })
    }

    /// Makes these, as what the device is taken to have, differ from
    /// `wanted` in the level of the trigger: `diff` then sends that level,
    /// after all else, whatever the device had.
    pub fn forget_trigger_level(&mut self, wanted: &Settings) {
        let span = V_DIVS / 2.0;
        let top = div_to_units(wanted.trigger_level_div, span) == div_to_units(span, span);
        self.trigger_level_div = if top { -span } else { span };
    }

    /// Device commands needed to get from `old` to `self`. With `old == None`
    /// everything is sent.
    pub fn diff(&self, old: Option<&Settings>) -> Vec<Action> {
        let mut actions: Vec<Action> = Vec::new();

        macro_rules! changed {
            ($($field:tt)+) => {
                old.map_or(true, |old| old.$($field)+ != self.$($field)+)
            };
        }

        // Positions count as changed only if the device would see it: the
        // controls round what the device reported a little differently.
        macro_rules! moved {
            ($span:expr, $($field:tt)+) => {
                old.map_or(true, |old| {
                    div_to_units(old.$($field)+, $span) != div_to_units(self.$($field)+, $span)
                })
            };
        }

        if changed!(function) {
            let v = self.function.clone();
            actions.push(Box::new(move |d| d.set_device_function(v)));
        }

        for idx in 0..NUM_CHANNELS {
            let ch = idx as u8 + 1;
            let channel = &self.channels[idx];
            let volts_per_div = channel.volts_per_div();
            if changed!(channels[idx].coupling) {
                let v = match channel.coupling {
                    Coupling::AC => instrument::Coupling::Ac,
                    Coupling::DC => instrument::Coupling::Dc,
                    Coupling::GND => instrument::Coupling::Ground,
                };
                actions.push(Box::new(move |d| Ok(d.instrument().set_coupling(ch, v)?)));
            }
            // With another probe V/div stays the step it is, and is another
            // voltage at the tip: the device is told that one.
            if changed!(channels[idx].probe) {
                let v = probe_factor(&channel.probe) as u32;
                actions.push(Box::new(move |d| Ok(d.instrument().set_probe(ch, v)?)));
            }
            if changed!(channels[idx].scale) || changed!(channels[idx].probe) {
                actions.push(Box::new(move |d| {
                    Ok(d.instrument().set_scale(ch, volts_per_div)?)
                }));
            }
            // After V/div: the device takes the position in volts and
            // keeps it as a place on the screen.
            if moved!(V_DIVS / 2.0, channels[idx].offset_div) {
                let units = div_to_units(channel.offset_div, V_DIVS / 2.0);
                let divs = f64::from(units / UNITS_PER_DIV - V_DIVS / 2.0);
                actions.push(Box::new(move |d| {
                    Ok(d.instrument().set_offset(ch, divs * volts_per_div)?)
                }));
            }
            if changed!(channels[idx].bw_limit) {
                let v = channel.bw_limit;
                actions.push(Box::new(move |d| {
                    Ok(d.instrument().set_bandwidth_limit(ch, v)?)
                }));
            }
            if changed!(channels[idx].enabled) {
                let v = channel.enabled;
                actions.push(Box::new(move |d| {
                    match d.instrument().set_channel_on(ch, v) {
                        // The only channel that is on stays on: what is
                        // read back then tells so.
                        Err(error) if !v && error.code() == Some(SETTINGS_CONFLICT) => Ok(()),
                        other => Ok(other?),
                    }
                }));
            }
        }

        let secs_per_div = self.time_scale.secs_per_div();
        if changed!(time_scale) {
            actions.push(Box::new(move |d| {
                Ok(d.instrument().set_time_scale(secs_per_div)?)
            }));
        }
        // After the time base: a faster one than it is for ends it.
        if changed!(roll) {
            let v = if self.roll {
                TimeMode::Roll
            } else {
                TimeMode::Main
            };
            actions.push(Box::new(move |d| match d.instrument().set_time_mode(v) {
                // Not at this time base: what is read back tells so.
                Err(error) if error.code() == Some(SETTINGS_CONFLICT) => Ok(()),
                other => Ok(other?),
            }));
        }
        if moved!(H_DIVS / 2.0, time_offset_div) {
            // The device takes the time of the middle of the screen, from
            // the trigger.
            let units = div_to_units(self.time_offset_div, H_DIVS / 2.0);
            let divs = f64::from(H_DIVS / 2.0 - units / UNITS_PER_DIV);
            actions.push(Box::new(move |d| {
                Ok(d.instrument().set_time_offset(divs * secs_per_div)?)
            }));
        }
        if changed!(trigger_source) {
            let v = self.trigger_source as u8;
            actions.push(Box::new(move |d| {
                Ok(d.instrument().set_trigger_source(v)?)
            }));
        }
        if changed!(trigger_slope) {
            let v = match self.trigger_slope {
                TriggerSlope::Rising => instrument::Slope::Rising,
                TriggerSlope::Falling => instrument::Slope::Falling,
                TriggerSlope::Both => instrument::Slope::Either,
            };
            actions.push(Box::new(move |d| {
                Ok(d.instrument().set_trigger_slope(v)?)
            }));
        }
        if changed!(trigger_mode) {
            // The single sweep is not set on the device: one capture is
            // taken from here and the scope stopped, and the device would
            // stop under it.
            let v = match self.trigger_mode {
                TriggerMode::Auto => instrument::Sweep::Auto,
                TriggerMode::Normal | TriggerMode::Single => instrument::Sweep::Normal,
            };
            actions.push(Box::new(move |d| Ok(d.instrument().set_sweep(v)?)));
        }
        if moved!(V_DIVS / 2.0, trigger_level_div) {
            // In volts of its channel, which is that many divisions above
            // the middle of the screen.
            let source = &self.channels[self.trigger_source.clamp(1, NUM_CHANNELS) - 1];
            let units = div_to_units(self.trigger_level_div, V_DIVS / 2.0)
                - div_to_units(source.offset_div, V_DIVS / 2.0);
            let volts = f64::from(units / UNITS_PER_DIV) * source.volts_per_div();
            actions.push(Box::new(move |d| {
                Ok(d.instrument().set_trigger_level(volts)?)
            }));
        }

        actions
    }
}

/// Signal generator settings. Unlike [`Settings`] these are never pushed as
/// a whole: they are taken from the device when it is switched to the
/// generator, and changes are sent from then on.
#[derive(Clone, PartialEq, Debug)]
pub struct AwgSettings {
    pub waveform: AwgType,
    pub frequency_hz: u32,
    pub amplitude_v: f32,
    pub offset_v: f32,
    /// The part of a period the square wave is high, in percent: the device
    /// takes whole percents, here and below.
    pub duty_square: u8,
    /// The part of a period the ramp rises.
    pub duty_ramp: u8,
    /// The parts of a period the trapezoid rises, is high and falls. It is
    /// low for the rest.
    pub trap_rise: u8,
    pub trap_high: u8,
    pub trap_fall: u8,
}

impl Default for AwgSettings {
    fn default() -> Self {
        Self {
            waveform: AwgType::Sin,
            frequency_hz: 1000,
            amplitude_v: 1.0,
            offset_v: 0.0,
            duty_square: 50,
            duty_ramp: 50,
            trap_rise: 25,
            trap_high: 25,
            trap_fall: 25,
        }
    }
}

fn percent(part: f32) -> u8 {
    (part * 100.0).round().clamp(0.0, 100.0) as u8
}

fn millivolts(volts: f32) -> f32 {
    (volts * 1000.0).round() / 1000.0
}

impl AwgSettings {
    /// What the device reports.
    pub fn from_readback(read: &AwgReadback) -> Self {
        let rise = percent(read.trap_rise);
        let high = percent(read.trap_high);
        let low = percent(read.trap_low);
        let mut settings = Self {
            waveform: read.awg_type.clone(),
            frequency_hz: read.frequency,
            amplitude_v: read.amplitude,
            offset_v: read.offset,
            duty_square: percent(read.duty_square),
            duty_ramp: percent(read.duty_ramp),
            trap_rise: rise,
            trap_high: high,
            trap_fall: 100u8
                .saturating_sub(rise)
                .saturating_sub(high)
                .saturating_sub(low),
        };
        settings.limit();
        settings
    }

    /// Takes over what was changed on the device since these settings were
    /// sent to it.
    ///
    /// The device cuts the numbers off when reporting, so a value just below
    /// the one sent is the one sent. And it only works out the low part of
    /// the trapezoid when that is set with its own keys: as long as the other
    /// parts are those sent, the falling part is taken to be as well.
    pub fn follow(&mut self, read: &AwgReadback) {
        let read = Self::from_readback(read);
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;

        self.waveform = read.waveform;
        if self.frequency_hz != read.frequency_hz {
            self.frequency_hz = read.frequency_hz;
        }
        if (self.amplitude_v - read.amplitude_v).abs() > 0.0015 {
            self.amplitude_v = read.amplitude_v;
        }
        if (self.offset_v - read.offset_v).abs() > 0.0015 {
            self.offset_v = read.offset_v;
        }
        if !near(self.duty_square, read.duty_square) {
            self.duty_square = read.duty_square;
        }
        if !near(self.duty_ramp, read.duty_ramp) {
            self.duty_ramp = read.duty_ramp;
        }
        if !near(self.trap_rise, read.trap_rise) || !near(self.trap_high, read.trap_high) {
            self.trap_rise = read.trap_rise;
            self.trap_high = read.trap_high;
            self.trap_fall = read.trap_fall;
        }
        self.limit();
    }

    /// Brings the settings within what the device lets choose with its own
    /// keys. It checks nothing of what it is sent.
    pub fn limit(&mut self) {
        let max = self.waveform.max_frequency();
        self.frequency_hz = self.frequency_hz.clamp(1, max);
        self.amplitude_v = millivolts(self.amplitude_v.clamp(0.0, AWG_MAX_LEVEL));
        let room = AWG_MAX_LEVEL - self.amplitude_v;
        self.offset_v = millivolts(self.offset_v.clamp(-room, room));
        self.duty_square = self.duty_square.min(100);
        self.duty_ramp = self.duty_ramp.min(100);
        self.trap_rise = self.trap_rise.min(100);
        self.trap_high = self.trap_high.min(100 - self.trap_rise);
        self.trap_fall = self.trap_fall.min(100 - self.trap_rise - self.trap_high);
    }

    /// The part of a period the trapezoid is low.
    pub fn trap_low(&self) -> u8 {
        100u8
            .saturating_sub(self.trap_rise)
            .saturating_sub(self.trap_high)
            .saturating_sub(self.trap_fall)
    }

    /// Device actions that bring the device from `applied` to `self`; all of
    /// the settings if `applied` is `None`.
    pub fn diff(&self, applied: Option<&Self>) -> Vec<Action> {
        let mut actions: Vec<Action> = Vec::new();
        let changed = |get: fn(&Self) -> f64| applied.is_none_or(|a| get(a) != get(self));

        if applied.is_none_or(|a| a.waveform != self.waveform) {
            let waveform = self.waveform.clone();
            actions.push(Box::new(move |d| d.set_awg_type(waveform)));
        }
        if changed(|s| s.frequency_hz as f64) {
            let frequency = self.frequency_hz;
            actions.push(Box::new(move |d| d.set_awg_frequency(frequency)));
        }
        if changed(|s| s.amplitude_v as f64) {
            let amplitude = self.amplitude_v;
            actions.push(Box::new(move |d| d.set_awg_amplitude(amplitude)));
        }
        if changed(|s| s.offset_v as f64) {
            let offset = self.offset_v;
            actions.push(Box::new(move |d| d.set_awg_offset(offset)));
        }
        if changed(|s| s.duty_square as f64) {
            let duty = self.duty_square as f32 / 100.0;
            actions.push(Box::new(move |d| d.set_awg_duty_square(duty)));
        }
        if changed(|s| s.duty_ramp as f64) {
            let duty = self.duty_ramp as f32 / 100.0;
            actions.push(Box::new(move |d| d.set_awg_duty_ramp(duty)));
        }
        if changed(|s| s.trap_rise as f64)
            || changed(|s| s.trap_high as f64)
            || changed(|s| s.trap_fall as f64)
        {
            let rise = self.trap_rise as f32 / 100.0;
            let high = self.trap_high as f32 / 100.0;
            let fall = self.trap_fall as f32 / 100.0;
            // What the library calls low is the falling part.
            actions.push(Box::new(move |d| d.set_awg_duty_trap(high, fall, rise)));
        }
        actions
    }

    /// The shape of the waveform: its level, -1 to 1, at `phase`, 0 to 1 of a
    /// period. This is how the device computes it. `None` for the arbitrary
    /// waveforms, which only the device knows.
    pub fn shape(&self, phase: f32) -> Option<f32> {
        // From -1 to 1 over `length`, at `at` of it.
        let slope = |at: f32, length: f32| {
            if length > 0.0 {
                -1.0 + 2.0 * at / length
            } else {
                1.0
            }
        };
        match self.waveform {
            AwgType::Square => Some(if phase < self.duty_square as f32 / 100.0 {
                1.0
            } else {
                -1.0
            }),
            AwgType::Ramp => {
                let rise = self.duty_ramp as f32 / 100.0;
                Some(if phase < rise {
                    slope(phase, rise)
                } else {
                    -slope(phase - rise, 1.0 - rise)
                })
            }
            AwgType::Sin => Some((phase * std::f32::consts::TAU).sin()),
            AwgType::Trap => {
                let rise = self.trap_rise as f32 / 100.0;
                let high = self.trap_high as f32 / 100.0;
                let fall = self.trap_fall as f32 / 100.0;
                Some(if phase < rise {
                    slope(phase, rise)
                } else if phase < rise + high {
                    1.0
                } else if phase < rise + high + fall {
                    -slope(phase - rise - high, fall)
                } else {
                    -1.0
                })
            }
            _ => None,
        }
    }
}

pub fn probe_factor(probe: &Probe) -> f32 {
    match probe {
        Probe::X1 => 1.0,
        Probe::X10 => 10.0,
        Probe::X100 => 100.0,
        Probe::X1000 => 1000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hantek2xx2_lib::instrument::{ChannelSettings as Channel, TriggerSettings};

    fn readback(settings: &AwgSettings) -> AwgReadback {
        AwgReadback {
            awg_type: settings.waveform.clone(),
            frequency: settings.frequency_hz,
            amplitude: settings.amplitude_v,
            offset: settings.offset_v,
            duty_square: settings.duty_square as f32 / 100.0,
            duty_ramp: settings.duty_ramp as f32 / 100.0,
            trap_rise: settings.trap_rise as f32 / 100.0,
            trap_high: settings.trap_high as f32 / 100.0,
            trap_low: settings.trap_low() as f32 / 100.0,
        }
    }

    #[test]
    fn settings_as_text() {
        let mut settings = Settings {
            time_scale: TimeScale::us20,
            time_offset_div: -3.2,
            trigger_source: 2,
            trigger_slope: TriggerSlope::Both,
            trigger_mode: TriggerMode::Normal,
            trigger_level_div: 1.48,
            ..Settings::default()
        };
        settings.channels[1].enabled = true;
        settings.channels[1].scale = Scale::mv200;
        settings.channels[1].offset_div = -2.04;
        settings.channels[1].probe = Probe::X10;
        settings.channels[1].coupling = Coupling::AC;
        settings.channels[1].bw_limit = true;
        let mut taken = Settings::default();
        for line in settings.to_text().lines() {
            let (key, value) = line.split_once('=').unwrap();
            assert_eq!(taken.take(key, value), Some(true), "{line}");
        }
        assert!(taken == settings);

        // What is not of the settings is told, what is not understood
        // changes nothing, and positions end where the screen does.
        assert_eq!(taken.take("window", "5 5"), None);
        assert_eq!(taken.take("ch3_enabled", "true"), None);
        assert_eq!(taken.take("ch1_signal", "sine"), None);
        for (key, value) in [
            ("ch1_scale", "v3"),
            ("ch2_enabled", "perhaps"),
            ("ch2_probe", "x2"),
            ("time_scale", "25"),
            ("time_position", "nan"),
            ("trigger_source", "3"),
            ("trigger_mode", "Never"),
        ] {
            assert_eq!(taken.take(key, value), Some(false), "{key}");
        }
        assert!(taken == settings);
        assert_eq!(taken.take("trigger_level", "40"), Some(true));
        assert_eq!(taken.trigger_level_div, V_DIVS / 2.0);
        assert_eq!(taken.take("time_position", "-40"), Some(true));
        assert_eq!(taken.time_offset_div, -H_DIVS / 2.0);
    }

    #[test]
    fn awg_limits() {
        let mut awg = AwgSettings {
            waveform: AwgType::Ramp,
            frequency_hz: 30_000_000,
            amplitude_v: 2.0,
            offset_v: -1.0,
            trap_rise: 60,
            trap_high: 30,
            trap_fall: 30,
            ..AwgSettings::default()
        };
        awg.limit();
        assert_eq!(awg.frequency_hz, 1_000_000);
        assert_eq!(awg.amplitude_v, 2.0);
        assert_eq!(awg.offset_v, -0.5);
        assert_eq!((awg.trap_rise, awg.trap_high, awg.trap_fall), (60, 30, 10));
        assert_eq!(awg.trap_low(), 0);
    }

    #[test]
    fn awg_diff() {
        let awg = AwgSettings::default();
        assert_eq!(awg.diff(None).len(), 7);
        assert!(awg.diff(Some(&awg)).is_empty());
        let mut other = awg.clone();
        other.trap_fall = 10;
        other.frequency_hz = 50;
        assert_eq!(other.diff(Some(&awg)).len(), 2);
    }

    #[test]
    fn awg_readback() {
        let mut awg = AwgSettings::default();
        assert_eq!(AwgSettings::from_readback(&readback(&awg)), awg);

        // Cut off by the device: still what was sent.
        let mut read = readback(&awg);
        read.amplitude = 0.999;
        read.duty_square = 0.49;
        let sent = awg.clone();
        awg.follow(&read);
        assert_eq!(awg, sent);

        // The low part is stale, the other parts are as sent.
        read.trap_low = 0.9;
        awg.follow(&read);
        assert_eq!(awg, sent);

        // Changed with the keys of the device.
        read.trap_rise = 0.1;
        read.trap_high = 0.2;
        read.trap_low = 0.3;
        read.frequency = 440;
        read.awg_type = AwgType::Trap;
        awg.follow(&read);
        assert_eq!((awg.trap_rise, awg.trap_high, awg.trap_fall), (10, 20, 40));
        assert_eq!(awg.frequency_hz, 440);
        assert_eq!(awg.waveform, AwgType::Trap);
    }

    #[test]
    fn awg_shapes() {
        let mut awg = AwgSettings {
            waveform: AwgType::Square,
            duty_square: 25,
            ..AwgSettings::default()
        };
        assert_eq!(awg.shape(0.1), Some(1.0));
        assert_eq!(awg.shape(0.5), Some(-1.0));
        awg.waveform = AwgType::Ramp;
        assert_eq!(awg.shape(0.0), Some(-1.0));
        assert_eq!(awg.shape(0.5), Some(1.0));
        assert_eq!(awg.shape(0.75), Some(0.0));
        awg.waveform = AwgType::Trap;
        assert_eq!(awg.shape(0.125), Some(0.0));
        assert_eq!(awg.shape(0.3), Some(1.0));
        assert_eq!(awg.shape(0.625), Some(0.0));
        assert_eq!(awg.shape(0.9), Some(-1.0));
        awg.waveform = AwgType::Arb2;
        assert_eq!(awg.shape(0.5), None);
    }

    /// What a device reports that is set as these, but for V/div of 2 V
    /// on both channels and the time base of 1 ms.
    fn read() -> ScopeSettings {
        let channel = Channel {
            on: true,
            scale: 2.0,
            offset: 0.0,
            coupling: instrument::Coupling::Dc,
            probe: 1,
            bandwidth_limit: false,
        };
        ScopeSettings {
            channels: [channel, channel],
            time_scale: 1e-3,
            time_offset: 0.0,
            time_mode: TimeMode::Main,
            sample_rate: 100e3,
            trigger: TriggerSettings {
                source: 1,
                slope: instrument::Slope::Rising,
                level: 0.0,
                sweep: instrument::Sweep::Auto,
            },
            state: TriggerState::Stopped,
        }
    }

    #[test]
    fn follow_stopped() {
        let mut read = read();
        let mut settings = Settings::default();
        settings.apply(&read);
        assert!(settings.channels[1].enabled);

        // Turned off here while stopped: the device goes on reporting it.
        settings.channels[1].enabled = false;
        read.channels[0].scale = 5.0;
        settings.follow(&read);
        assert!(!settings.channels[1].enabled);
        assert_eq!(settings.channels[0].scale, Scale::v5);

        // Once it runs it tells.
        read.state = TriggerState::Triggered;
        settings.follow(&read);
        assert!(settings.channels[1].enabled);
    }

    #[test]
    fn takes_what_the_device_reports() {
        let mut read = read();
        // 500 mV/div with a 10X probe, 0 V two divisions below the middle,
        // the trigger 15 V above that: a division above the middle.
        read.channels[1] = Channel {
            scale: 5.0,
            offset: -10.0,
            probe: 10,
            coupling: instrument::Coupling::Ac,
            ..read.channels[1]
        };
        read.trigger = TriggerSettings {
            source: 2,
            slope: instrument::Slope::Either,
            level: 15.0,
            sweep: instrument::Sweep::Normal,
        };
        // The middle of the screen 0.4 ms before the trigger at 200 us/div:
        // the trigger two divisions right of it.
        read.time_scale = 2.0e-4;
        read.time_offset = -4.0e-4;
        let mut settings = Settings::default();
        settings.apply(&read);
        let channel = &settings.channels[1];
        assert_eq!(
            (&channel.scale, &channel.probe),
            (&Scale::mv500, &Probe::X10)
        );
        assert_eq!(
            (channel.offset_div, &channel.coupling),
            (-2.0, &Coupling::AC)
        );
        assert_eq!(
            (&settings.time_scale, settings.time_offset_div),
            (&TimeScale::us200, 2.0)
        );
        assert_eq!(
            (settings.trigger_source, settings.trigger_level_div),
            (2, 1.0)
        );
        assert_eq!(settings.trigger_slope, TriggerSlope::Both);
        assert_eq!(settings.trigger_mode, TriggerMode::Normal);
        assert!(!settings.roll);
        // Nothing is to be sent to a device that is as it reported.
        assert!(settings.diff(Some(&settings.clone())).is_empty());

        // The single capture is taken with the device in the normal sweep.
        settings.trigger_mode = TriggerMode::Single;
        settings.apply(&read);
        assert_eq!(settings.trigger_mode, TriggerMode::Single);
        read.time_mode = TimeMode::Roll;
        read.trigger.sweep = instrument::Sweep::Auto;
        settings.apply(&read);
        assert!(settings.roll);
        assert_eq!(settings.trigger_mode, TriggerMode::Auto);
    }
}
