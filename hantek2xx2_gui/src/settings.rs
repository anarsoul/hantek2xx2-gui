//! UI-side copy of the device settings.
//!
//! What the controls show. On connect it is taken over from the device; what
//! is changed here goes to the device as the difference to what was applied,
//! and what the device reads back afterwards, changed by its keys or by
//! itself, is taken over again.

use crate::cfg::{
    AwgType, Coupling, DeviceFunction, MaxSampleRate, Probe, Scale, TimeScale, TriggerMode,
    TriggerSlope,
};
use hantek2xx2_lib::instrument::{
    self, Capabilities, Firmware, GeneratorSettings, InstrumentError, Mode, ScopeSettings,
    TimeMode, TriggerState,
};

use crate::device::Device;

pub const NUM_CHANNELS: usize = 2;

/// Vertical divisions on screen, of every device.
pub const V_DIVS: f32 = 8.0;
/// Horizontal divisions of the graph of a spectrum, and of the screen of a
/// Hantek: that of the device connected is [`Settings::h_divs`].
pub const H_DIVS: f32 = 12.0;

pub type Action = Box<dyn FnOnce(&mut Device) -> Result<(), InstrumentError> + Send>;

/// The generator puts out no more than this many volts to either side of
/// zero: half the amplitude, which is the peak-to-peak voltage, and the
/// offset together have to stay within.
pub const AWG_MAX_LEVEL: f32 = 2.5;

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
    /// What the device has that these are of: its screen, its steps, what
    /// there is to choose from. No setting itself.
    pub can: &'static Capabilities,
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
    /// The highest sample rate with one channel on: a setting that the
    /// device keeps, and no part of a preset. 200 MSa/s is the firmware's
    /// default; 250 MSa/s is more than its ADC is made for.
    pub max_rate: MaxSampleRate,
    /// One channel enabled alone is sampled by both halves of the ADC in
    /// turn below 1 us/div, at twice the rate: a setting that the device
    /// keeps, and no part of a preset. Off, the spectrum has no image at
    /// half the sample rate less the signal's frequency.
    pub interleave: bool,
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
            can: Capabilities::of(Firmware::Hantek2xx2),
            function: DeviceFunction::Scope,
            channels: [channel(true), channel(false)],
            time_scale: TimeScale::ms1,
            time_offset_div: 0.0,
            trigger_source: 1,
            trigger_slope: TriggerSlope::Rising,
            trigger_mode: TriggerMode::Auto,
            trigger_level_div: 0.0,
            roll: false,
            max_rate: MaxSampleRate::msa200,
            interleave: true,
        }
    }
}

/// `per_div` are the steps of the device to a division, here and below.
fn div_to_units(div: f32, half_span_divs: f32, per_div: f32) -> f32 {
    ((div + half_span_divs) * per_div)
        .round()
        .clamp(0.0, 2.0 * half_span_divs * per_div)
}

/// Takes over a position the device reports, unless it is the one known
/// here already: the controls round a little differently, and a value that
/// changes by that would be sent to the device again, over and over.
fn take_units(div: &mut f32, units: f32, half_span_divs: f32, per_div: f32) {
    if div_to_units(*div, half_span_divs, per_div) != units {
        *div = units / per_div - half_span_divs;
    }
}

/// The name of [`Settings::max_rate`] among the settings as text.
pub const MAX_RATE_KEY: &str = "max_sample_rate";
/// And of [`Settings::interleave`].
pub const INTERLEAVE_KEY: &str = "interleaved_sampling";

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
fn volts_to_units(volts: f64, volts_per_div: f64, per_div: f32) -> f32 {
    let span = V_DIVS * per_div;
    (span / 2.0 + (volts * f64::from(per_div) / volts_per_div).round() as f32).clamp(0.0, span)
}

impl ChannelSettings {
    /// V/div at the tip of the probe, as the device counts.
    pub fn volts_per_div(&self) -> f64 {
        f64::from(self.scale.raw_value()) * f64::from(probe_factor(&self.probe))
    }
}

impl Settings {
    /// Horizontal divisions on the screen of the device.
    pub fn h_divs(&self) -> f32 {
        self.can.time_divisions as f32
    }

    /// Steps of the device to a division, for positions and the trigger
    /// level.
    pub fn units_per_div(&self) -> f32 {
        self.can.offset_steps_per_division as f32
    }

    /// Whether the roll mode is to be had as it is set.
    pub fn can_roll(&self) -> bool {
        self.slow_enough_to_roll()
            && (!self.can.rolls_by_itself || self.trigger_mode == TriggerMode::Auto)
    }

    fn slow_enough_to_roll(&self) -> bool {
        self.time_scale.secs_per_div() >= self.can.roll_from * (1.0 - 1e-6)
    }

    /// Brings what the device does not have to what is nearest of what it
    /// has: a preset may be of another device.
    pub fn fit(&mut self) {
        let can = self.can;
        for channel in &mut self.channels {
            if !can.couplings.contains(&channel.coupling.library()) {
                channel.coupling = Coupling::DC;
            }
            let factor = f64::from(probe_factor(&channel.probe));
            if let Some(probe) = nearest(Probe::offered(can), factor, |it| {
                f64::from(probe_factor(it))
            }) {
                channel.probe = probe;
            }
            let scale = f64::from(channel.scale.raw_value());
            if let Some(scale) = nearest(Scale::offered(can), scale, |it| f64::from(it.raw_value()))
            {
                channel.scale = scale;
            }
            channel.bw_limit &= can.bandwidth_limit;
        }
        let time_scale = self.time_scale.secs_per_div();
        if let Some(scale) = nearest(TimeScale::offered(can), time_scale, |it| it.secs_per_div()) {
            self.time_scale = scale;
        }
        let limit = self.h_divs() / 2.0;
        self.time_offset_div = self.time_offset_div.clamp(-limit, limit);
        if !can.slopes.contains(&self.trigger_slope.library()) {
            self.trigger_slope = TriggerSlope::Rising;
        }
        if let Some(rate) = nearest(MaxSampleRate::offered(can), self.max_rate.rate(), |it| {
            it.rate()
        }) {
            self.max_rate = rate;
        }
    }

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
        let (can, units_per_div) = (self.can, self.units_per_div());
        for (channel, read) in self.channels.iter_mut().zip(&read.channels) {
            channel.enabled = read.on;
            channel.bw_limit = read.bandwidth_limit;
            take_units(
                &mut channel.offset_div,
                volts_to_units(read.offset, read.scale, units_per_div),
                V_DIVS / 2.0,
                units_per_div,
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
                let scale = nearest(Scale::offered(can), at_input, |it| {
                    f64::from(it.raw_value())
                });
                channel.probe = probe;
                channel.scale = scale.unwrap_or(channel.scale.clone());
            }
        }
        if let Some(scale) = nearest(TimeScale::offered(can), read.time_scale, |it| {
            it.secs_per_div()
        }) {
            self.time_scale = scale;
        }
        // The device can have its trigger point beyond the edges of the
        // screen, the controls here can not. It tells the time of the
        // middle of the screen, from the trigger.
        let half = self.h_divs() / 2.0;
        let span = 2.0 * half * units_per_div;
        let units = (read.time_offset * f64::from(units_per_div) / read.time_scale).round() as f32;
        take_units(
            &mut self.time_offset_div,
            (span / 2.0 - units).clamp(0.0, span),
            half,
            units_per_div,
        );
        self.roll = read.time_mode == TimeMode::Roll;
        if let Some(rate) = read.max_sample_rate {
            let offered = MaxSampleRate::offered(self.can);
            if let Some(rate) = nearest(offered, rate, |it| it.rate()) {
                self.max_rate = rate;
            }
        }
        if let Some(on) = read.interleave {
            self.interleave = on;
        }
        let source = usize::from(read.trigger.source);
        if (1..=NUM_CHANNELS).contains(&source) {
            self.trigger_source = source;
            // The level is a place on the screen, that of its voltage on
            // the channel it is of.
            let channel = &read.channels[source - 1];
            take_units(
                &mut self.trigger_level_div,
                volts_to_units(
                    read.trigger.level + channel.offset,
                    channel.scale,
                    units_per_div,
                ),
                V_DIVS / 2.0,
                units_per_div,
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
        text += &format!("{MAX_RATE_KEY}={}\n", self.max_rate);
        text += &format!("{INTERLEAVE_KEY}={}\n", self.interleave);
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
        let half = self.h_divs() / 2.0;
        Some(match key {
            "time_scale" => set(&mut self.time_scale, value.parse().ok()),
            "time_position" => set(&mut self.time_offset_div, position(value, half)),
            "time_roll" => set(&mut self.roll, on),
            MAX_RATE_KEY => set(
                &mut self.max_rate,
                value
                    .parse()
                    .ok()
                    .filter(|rate| MaxSampleRate::offered(self.can).any(|it| it == *rate)),
            ),
            INTERLEAVE_KEY => set(&mut self.interleave, on.filter(|_| self.can.interleave)),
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
        let units = |div: f32| div_to_units(div, span, wanted.units_per_div());
        let top = units(wanted.trigger_level_div) == units(span);
        self.trigger_level_div = if top { -span } else { span };
    }

    /// Moves the trigger level with its channel, as the firmware does: where
    /// the position or V/div of the trigger source is another than in
    /// `applied` and the level is not, the level keeps its voltage, up to
    /// the edge of the screen. `diff` then sends it, which OpenOSC and the
    /// firmware before this was done need: they keep the level as a place
    /// on the screen.
    pub fn carry_trigger_level(&mut self, applied: &Settings) {
        let span = V_DIVS / 2.0;
        let per_div = self.units_per_div();
        let units = |div: f32| div_to_units(div, span, per_div);
        if self.trigger_source != applied.trigger_source
            || units(self.trigger_level_div) != units(applied.trigger_level_div)
        {
            return;
        }
        let source = self.trigger_source.clamp(1, NUM_CHANNELS) - 1;
        let (old, new) = (&applied.channels[source], &self.channels[source]);
        if units(old.offset_div) == units(new.offset_div) && old.scale == new.scale {
            return;
        }
        // In units, rounded half way away from 0, as the firmware does.
        let above = ((units(applied.trigger_level_div) - units(old.offset_div))
            * old.scale.raw_value()
            / new.scale.raw_value())
        .round();
        let level = (units(new.offset_div) + above) / per_div - span;
        self.trigger_level_div = level.clamp(-span, span);
    }

    /// The channel the device triggers on: the source, or the other
    /// channel while the source is off, as the firmware does.
    fn trigger_channel(&self) -> usize {
        let source = self.trigger_source.clamp(1, NUM_CHANNELS);
        if self.channels[source - 1].enabled {
            return source;
        }
        (1..=NUM_CHANNELS)
            .find(|&ch| self.channels[ch - 1].enabled)
            .unwrap_or(source)
    }

    /// Device commands needed to get from `old` to `self`. With `old == None`
    /// everything is sent.
    pub fn diff(&self, old: Option<&Settings>) -> Vec<Action> {
        let mut actions: Vec<Action> = Vec::new();
        let units_per_div = self.units_per_div();
        let half = self.h_divs() / 2.0;
        let div_to_units = |div: f32, span: f32| div_to_units(div, span, units_per_div);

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
            let mode = self.function.mode();
            actions.push(Box::new(move |d| {
                // The remote mode is of the scope.
                if mode != Mode::Scope {
                    d.set_remote(false)?;
                }
                d.set_mode(mode)
            }));
        }

        for idx in 0..NUM_CHANNELS {
            let ch = idx as u8 + 1;
            let channel = &self.channels[idx];
            let volts_per_div = channel.volts_per_div();
            if changed!(channels[idx].coupling) {
                let v = channel.coupling.library();
                actions.push(Box::new(move |d| d.set_coupling(ch, v)));
            }
            // With another probe V/div stays the step it is, and is another
            // voltage at the tip: the device is told that one.
            if changed!(channels[idx].probe) {
                let v = probe_factor(&channel.probe) as u32;
                actions.push(Box::new(move |d| d.set_probe(ch, v)));
            }
            if changed!(channels[idx].scale) || changed!(channels[idx].probe) {
                actions.push(Box::new(move |d| d.set_scale(ch, volts_per_div)));
            }
            // After V/div: the device takes the position in volts and
            // keeps it as a place on the screen.
            if moved!(V_DIVS / 2.0, channels[idx].offset_div) {
                let units = div_to_units(channel.offset_div, V_DIVS / 2.0);
                let divs = f64::from(units / units_per_div - V_DIVS / 2.0);
                actions.push(Box::new(move |d| d.set_offset(ch, divs * volts_per_div)));
            }
            if changed!(channels[idx].bw_limit) {
                let v = channel.bw_limit;
                actions.push(Box::new(move |d| d.set_bandwidth_limit(ch, v)));
            }
            if changed!(channels[idx].enabled) {
                let v = channel.enabled;
                actions.push(Box::new(move |d| {
                    match d.set_channel_on(ch, v) {
                        // The only channel that is on stays on: what is
                        // read back then tells so.
                        Err(error) if !v && error.code() == Some(SETTINGS_CONFLICT) => Ok(()),
                        other => other,
                    }
                }));
            }
        }

        if changed!(max_rate) && !self.can.max_sample_rates.is_empty() {
            let rate = self.max_rate.rate();
            actions.push(Box::new(move |d| d.set_max_sample_rate(rate)));
        }
        if changed!(interleave) && self.can.interleave {
            let v = self.interleave;
            actions.push(Box::new(move |d| d.set_interleave(v)));
        }
        let secs_per_div = self.time_scale.secs_per_div();
        if changed!(time_scale) {
            actions.push(Box::new(move |d| d.set_time_scale(secs_per_div)));
        }
        // After the time base: a faster one than it is for ends it. Where
        // the device rolls by itself it is told only where it would: that
        // it does not else is not to keep it from it later.
        if changed!(roll) && (!self.can.rolls_by_itself || self.can_roll()) {
            let v = if self.roll {
                TimeMode::Roll
            } else {
                TimeMode::Main
            };
            actions.push(Box::new(move |d| match d.set_time_mode(v) {
                // Not at this time base: what is read back tells so.
                Err(error) if error.code() == Some(SETTINGS_CONFLICT) => Ok(()),
                other => other,
            }));
        }
        if moved!(half, time_offset_div) {
            // The device takes the time of the middle of the screen, from
            // the trigger.
            let units = div_to_units(self.time_offset_div, half);
            let divs = f64::from(half - units / units_per_div);
            actions.push(Box::new(move |d| d.set_time_offset(divs * secs_per_div)));
        }
        if changed!(trigger_source) {
            let v = self.trigger_source as u8;
            actions.push(Box::new(move |d| match d.set_trigger_source(v) {
                // A channel that is off, as a preset may have it: the
                // device triggers on the other, and what is read back
                // tells so.
                Err(error) if error.code() == Some(SETTINGS_CONFLICT) => Ok(()),
                other => other,
            }));
        }
        if changed!(trigger_slope) {
            let v = self.trigger_slope.library();
            actions.push(Box::new(move |d| d.set_trigger_slope(v)));
        }
        if changed!(trigger_mode) {
            // The single sweep is not set on the device: one capture is
            // taken from here, and the device would stop under it.
            let v = match self.trigger_mode {
                TriggerMode::Auto => instrument::Sweep::Auto,
                TriggerMode::Normal | TriggerMode::Single => instrument::Sweep::Normal,
            };
            actions.push(Box::new(move |d| d.set_sweep(v)));
        }
        if moved!(V_DIVS / 2.0, trigger_level_div) {
            // In volts of its channel, which is that many divisions above
            // the middle of the screen. Those of a source that is off
            // would be out of the range of the channel the device
            // triggers on then, or another place on its screen.
            let source = &self.channels[self.trigger_channel() - 1];
            let units = div_to_units(self.trigger_level_div, V_DIVS / 2.0)
                - div_to_units(source.offset_div, V_DIVS / 2.0);
            let volts = f64::from(units / units_per_div) * source.volts_per_div();
            actions.push(Box::new(move |d| d.set_trigger_level(volts)));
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
    /// The peak-to-peak voltage, as the device's screen has it.
    pub amplitude_vpp: f32,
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
            amplitude_vpp: 2.0,
            offset_v: 0.0,
            duty_square: 50,
            duty_ramp: 50,
            trap_rise: 25,
            trap_high: 25,
            trap_fall: 25,
        }
    }
}

fn millivolts(volts: f32) -> f32 {
    (volts * 1000.0).round() / 1000.0
}

/// The device keeps the peak in mV: the amplitude has steps of 2 mV.
fn amplitude_step(volts: f32) -> f32 {
    (volts * 500.0).round() / 500.0
}

impl AwgSettings {
    /// What the device reports.
    pub fn from_readback(read: &GeneratorSettings) -> Self {
        let percent = |value: f64| value.round().clamp(0.0, 100.0) as u8;
        let mut settings = Self {
            waveform: AwgType::of(read.waveform),
            frequency_hz: read.frequency.round() as u32,
            amplitude_vpp: read.amplitude as f32,
            offset_v: read.offset as f32,
            duty_square: percent(read.duty_cycle),
            duty_ramp: percent(read.symmetry),
            trap_rise: percent(read.rise),
            trap_high: percent(read.high),
            trap_fall: percent(read.fall),
        };
        settings.limit();
        settings
    }

    /// Takes over what was changed on the device since these settings were
    /// sent to it.
    ///
    /// A value next to the one sent is the one sent: the device may round
    /// what it reports another way than it is rounded here. Not so the
    /// amplitude, which both keep in steps of 2 mV: the next step is
    /// another value, set with the keys of the device.
    pub fn follow(&mut self, read: &GeneratorSettings) {
        let read = Self::from_readback(read);
        let near = |a: u8, b: u8| a.abs_diff(b) <= 1;

        self.waveform = read.waveform;
        if self.frequency_hz != read.frequency_hz {
            self.frequency_hz = read.frequency_hz;
        }
        if (self.amplitude_vpp - read.amplitude_vpp).abs() > 0.001 {
            self.amplitude_vpp = read.amplitude_vpp;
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
        self.amplitude_vpp = amplitude_step(self.amplitude_vpp.clamp(0.0, 2.0 * AWG_MAX_LEVEL));
        let room = AWG_MAX_LEVEL - self.amplitude_vpp / 2.0;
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
            let waveform = self.waveform.waveform();
            actions.push(Box::new(move |d| d.set_waveform(waveform)));
        }
        if changed(|s| s.frequency_hz as f64) {
            let frequency = f64::from(self.frequency_hz);
            actions.push(Box::new(move |d| d.set_frequency(frequency)));
        }
        // The device refuses an amplitude that does not fit to the offset
        // it has, and the other way round: the amplitude first if it gets
        // smaller, so that each fits to what the device has by then.
        let amplitude = f64::from(self.amplitude_vpp);
        let offset = f64::from(self.offset_v);
        let mut levels: Vec<Action> = Vec::new();
        if changed(|s| s.amplitude_vpp as f64) {
            levels.push(Box::new(move |d| d.set_amplitude(amplitude)));
        }
        if changed(|s| s.offset_v as f64) {
            levels.push(Box::new(move |d| d.set_generator_offset(offset)));
        }
        if applied.is_some_and(|a| a.amplitude_vpp < self.amplitude_vpp) {
            levels.reverse();
        }
        actions.extend(levels);
        if changed(|s| s.duty_square as f64) {
            let duty = f64::from(self.duty_square);
            actions.push(Box::new(move |d| d.set_duty_cycle(duty)));
        }
        if changed(|s| s.duty_ramp as f64) {
            let duty = f64::from(self.duty_ramp);
            actions.push(Box::new(move |d| d.set_symmetry(duty)));
        }
        if changed(|s| s.trap_rise as f64)
            || changed(|s| s.trap_high as f64)
            || changed(|s| s.trap_fall as f64)
        {
            let rise = f64::from(self.trap_rise);
            let high = f64::from(self.trap_high);
            let fall = f64::from(self.trap_fall);
            actions.push(Box::new(move |d| d.set_trapezoid(rise, high, fall)));
        }
        actions
    }

    /// The shape of the waveform: its level, -1 to 1, at `phase`, 0 to 1 of a
    /// period. This is how the device computes it.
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
            // Its table is on the device.
            _ => None,
        }
    }
}

pub fn probe_factor(probe: &Probe) -> f32 {
    match probe {
        Probe::X1 => 1.0,
        Probe::X10 => 10.0,
        Probe::X20 => 20.0,
        Probe::X50 => 50.0,
        Probe::X100 => 100.0,
        Probe::X200 => 200.0,
        Probe::X500 => 500.0,
        Probe::X1000 => 1000.0,
        Probe::X10000 => 10000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulator::Simulator;
    use hantek2xx2_lib::instrument::{ChannelSettings as Channel, TriggerSettings};

    fn readback(settings: &AwgSettings) -> GeneratorSettings {
        GeneratorSettings {
            waveform: settings.waveform.waveform(),
            frequency: f64::from(settings.frequency_hz),
            amplitude: f64::from(settings.amplitude_vpp),
            offset: f64::from(settings.offset_v),
            duty_cycle: f64::from(settings.duty_square),
            symmetry: f64::from(settings.duty_ramp),
            rise: f64::from(settings.trap_rise),
            high: f64::from(settings.trap_high),
            fall: f64::from(settings.trap_fall),
            output: false,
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
            interleave: false,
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
        assert_eq!(taken.take(MAX_RATE_KEY, "msa142_9"), Some(true));
        assert_eq!(taken.max_rate, MaxSampleRate::msa142_9);
        assert_eq!(taken.trigger_level_div, V_DIVS / 2.0);
        assert_eq!(taken.take("time_position", "-40"), Some(true));
        assert_eq!(taken.time_offset_div, -H_DIVS / 2.0);
    }

    fn openosc() -> Settings {
        Settings {
            can: Capabilities::of(Firmware::OpenOsc),
            ..Settings::default()
        }
    }

    #[test]
    fn fitted_to_another_device() {
        let mut settings = openosc();
        settings.channels[0].scale = Scale::mv10;
        settings.channels[0].coupling = Coupling::GND;
        settings.channels[0].bw_limit = true;
        settings.channels[1].probe = Probe::X20;
        settings.time_scale = TimeScale::s500;
        settings.time_offset_div = 6.0;
        settings.trigger_slope = TriggerSlope::Both;
        settings.fit();
        assert_eq!(settings.channels[0].scale, Scale::mv20);
        assert_eq!(settings.channels[0].coupling, Coupling::DC);
        assert!(!settings.channels[0].bw_limit);
        assert_eq!(settings.channels[1].probe, Probe::X20);
        assert_eq!(settings.time_scale, TimeScale::s20);
        assert_eq!(settings.time_offset_div, 5.0);
        assert_eq!(settings.trigger_slope, TriggerSlope::Rising);

        settings.can = Capabilities::of(Firmware::Hantek2xx2);
        settings.fit();
        assert_eq!(settings.channels[1].probe, Probe::X10);

        // One that fits stays as it is.
        let mut hantek = Settings {
            time_offset_div: 6.0,
            time_scale: TimeScale::ns5,
            ..Settings::default()
        };
        let before = hantek.clone();
        hantek.fit();
        assert!(hantek == before);
    }

    #[test]
    fn trigger_level_moves_with_its_channel() {
        let applied = Settings {
            trigger_level_div: 1.0,
            ..Settings::default()
        };
        // A move of the source: the level goes with it, and is sent.
        let mut settings = applied.clone();
        settings.channels[0].offset_div = -2.0;
        settings.carry_trigger_level(&applied);
        assert_eq!(settings.trigger_level_div, -1.0);
        assert_eq!(settings.diff(Some(&applied)).len(), 2);
        // Up to the edge of the screen.
        let mut settings = applied.clone();
        settings.channels[0].offset_div = 3.6;
        settings.carry_trigger_level(&applied);
        assert_eq!(settings.trigger_level_div, V_DIVS / 2.0);
        // Another V/div: the level keeps its voltage, 1 V, two divisions
        // at 500 mV/div.
        let mut settings = applied.clone();
        settings.channels[0].scale = Scale::mv500;
        settings.carry_trigger_level(&applied);
        assert_eq!(settings.trigger_level_div, 2.0);
        // Not when the level was moved too, as by a preset, nor with the
        // other channel.
        let mut settings = applied.clone();
        settings.channels[0].offset_div = -2.0;
        settings.trigger_level_div = 0.0;
        settings.carry_trigger_level(&applied);
        assert_eq!(settings.trigger_level_div, 0.0);
        let mut settings = applied.clone();
        settings.channels[1].offset_div = -2.0;
        settings.carry_trigger_level(&applied);
        assert_eq!(settings.trigger_level_div, 1.0);
    }

    #[test]
    fn rolling_by_itself() {
        let mut settings = openosc();
        settings.time_scale = TimeScale::ms100;
        assert!(!settings.can_roll());
        settings.time_scale = TimeScale::ms200;
        assert!(settings.can_roll());
        settings.trigger_mode = TriggerMode::Normal;
        assert!(!settings.can_roll());

        // That it does not roll now is not told: it is not to be kept
        // from it later.
        let rolling = Settings {
            roll: true,
            ..settings.clone()
        };
        assert!(settings.diff(Some(&rolling)).is_empty());
        settings.trigger_mode = TriggerMode::Auto;
        let rolling = Settings {
            roll: true,
            ..settings.clone()
        };
        assert_eq!(settings.diff(Some(&rolling)).len(), 1);
    }

    #[test]
    fn awg_limits() {
        let mut awg = AwgSettings {
            waveform: AwgType::Ramp,
            frequency_hz: 30_000_000,
            amplitude_vpp: 4.0,
            offset_v: -1.0,
            trap_rise: 60,
            trap_high: 30,
            trap_fall: 30,
            ..AwgSettings::default()
        };
        awg.limit();
        assert_eq!(awg.frequency_hz, 1_000_000);
        assert_eq!(awg.amplitude_vpp, 4.0);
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

    /// The device takes every step from one pair of amplitude and offset
    /// to another, whichever of them makes room for the other.
    #[test]
    fn awg_levels_in_order() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let mut device = Device::connect_any(&simulator.address).unwrap();
        let mut applied = AwgSettings::default();
        for action in applied.diff(None) {
            action(&mut device).unwrap();
        }
        for (amplitude_vpp, offset_v) in [(1.0, 2.0), (4.0, 0.0), (1.0, -2.0), (2.0, 0.5)] {
            let next = AwgSettings {
                amplitude_vpp,
                offset_v,
                ..applied.clone()
            };
            for action in next.diff(Some(&applied)) {
                action(&mut device).unwrap();
            }
            let read = device.generator_settings().unwrap();
            assert_eq!(
                (read.amplitude as f32, read.offset as f32),
                (amplitude_vpp, offset_v)
            );
            applied = next;
        }
    }

    /// A preset that triggers on a channel that is off: the device
    /// refuses it and triggers on the other, and that is no failure. The
    /// level is the same place on the screen, in volts of that channel:
    /// 4 div of CH2 at 1 V/div would be out of CH1's range at 0.5 V/div.
    #[test]
    fn trigger_source_that_is_off() {
        let Some(simulator) = Simulator::start(&[]) else {
            return;
        };
        let mut device = Device::connect_any(&simulator.address).unwrap();
        let mut applied = Settings::default();
        applied.apply(&device.scope_settings().unwrap());
        assert!(!applied.channels[1].enabled);
        let mut scaled = applied.clone();
        scaled.channels[0].scale = Scale::mv500;
        scaled.channels[0].offset_div = 0.0;
        scaled.channels[1].scale = Scale::v1;
        for action in scaled.diff(Some(&applied)) {
            action(&mut device).unwrap();
        }
        applied.apply(&device.scope_settings().unwrap());
        let preset = Settings {
            trigger_source: 2,
            trigger_level_div: V_DIVS / 2.0,
            ..applied.clone()
        };
        for action in preset.diff(Some(&applied)) {
            action(&mut device).unwrap();
        }
        let trigger = device.scope_settings().unwrap().trigger;
        assert_eq!(trigger.source, 1);
        assert_eq!(trigger.level, 2.0);
        assert!(device.errors().unwrap().is_empty());
    }

    #[test]
    fn awg_readback() {
        let mut awg = AwgSettings::default();
        assert_eq!(AwgSettings::from_readback(&readback(&awg)), awg);

        // Cut off by the device: still what was sent.
        let mut read = readback(&awg);
        read.offset = 0.001;
        read.duty_cycle = 49.0;
        let sent = awg.clone();
        awg.follow(&read);
        assert_eq!(awg, sent);

        // One step of the amplitude, 2 mV, is another value.
        read.amplitude = 1.998;
        awg.follow(&read);
        assert_eq!(awg.amplitude_vpp, 1.998);

        // Changed with the keys of the device.
        read.rise = 10.0;
        read.high = 20.0;
        read.fall = 40.0;
        read.frequency = 440.0;
        read.waveform = instrument::Waveform::Trapezoid;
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
            max_sample_rate: Some(250e6),
            interleave: Some(true),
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
        // As the device tells it, with seven digits.
        read.max_sample_rate = Some(7.692307e7);
        read.interleave = Some(false);
        read.trigger.sweep = instrument::Sweep::Auto;
        settings.apply(&read);
        assert!(settings.roll && settings.max_rate == MaxSampleRate::msa76_9);
        assert!(!settings.interleave);
        let mut other = settings.clone();
        other.max_rate = MaxSampleRate::msa250;
        assert_eq!(other.diff(Some(&settings)).len(), 1);
        other.interleave = true;
        assert_eq!(other.diff(Some(&settings)).len(), 2);
        assert_eq!(settings.trigger_mode, TriggerMode::Auto);
    }
}
