//! The scope and the generator of the virtual device: what can be set of
//! them, as the firmware keeps it, and captures of signals made here.
//!
//! The settings, their limits and the time bases are those of `src/fpga.rs`,
//! `src/timebase.rs` and `src/awg.rs` of hantek2xx2-fw. The captures are
//! not: where the firmware asks the FPGA, this works out from the clock
//! what the FPGA would have by now. Nothing runs between two commands.

use std::f64::consts::TAU;

use super::virtual_fft::{self as fft, Average, Axis, Window};
use crate::models::{VirtualSignal, VirtualWaveform};

/// Samples of a capture, for each channel.
pub(crate) const DEPTH: usize = 3072;
/// Samples before the trigger at the time bases that do not scan.
const PRE: usize = 1536;
/// The fewest samples before the trigger.
const PRE_LEAST: usize = 40;
/// The edge that triggered is looked for this many samples either way of
/// where the trigger should be.
const EDGE_WINDOW: usize = 16;
const SLOW_SAMPLES_PER_COLUMN: i32 = 4;
/// The byte of a sample in the middle of the screen.
pub(crate) const MIDDLE: i32 = 128;
/// Counts of the screen to a division.
const COUNTS_PER_DIVISION: f64 = 25.0;
/// The vertical position of a channel and the trigger level are this far
/// from the middle of the screen at most, in counts: four divisions.
pub(crate) const VERTICAL_LIMIT: i8 = 100;
pub(crate) const LEVEL_LIMIT: i8 = 100;

/// A trigger level in counts of the screen, within `LEVEL_LIMIT`.
fn level(counts: i32) -> i8 {
    counts.clamp(i32::from(-LEVEL_LIMIT), i32::from(LEVEL_LIMIT)) as i8
}
/// Columns of the screen, 25 to a division, and how far from the middle
/// the trigger can be put: nine divisions.
const COLUMNS: i32 = 300;
pub(crate) const POSITION_LIMIT: i16 = 225;
/// Counts each way of the trigger level the signal has to have been.
const TRIGGER_HYSTERESIS: f64 = 10.0;

pub(crate) const SCALES: usize = 10;
/// V/div at the input, in mV.
pub(crate) const SCALE_MV: [i32; SCALES] = [10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000];
pub(crate) const PROBES: [i32; 4] = [1, 10, 100, 1000];

/// Up to where the inputs let a signal through.
const BANDWIDTH_HZ: f64 = 70e6;
/// And with the bandwidth limit of a channel on, which is 20 MHz by its
/// name. Seen on a device: 10 MHz is 8 % smaller with it, which a single
/// pole here makes of it.
const LIMITED_HZ: f64 = 22e6;
/// How long the scope takes from a capture to the next, with one channel
/// on and with both: from the beginning of one to that of the next at the
/// least, and from its end. Made so that `WAV:FRAM?` gives as many frames
/// a second as were counted on a 2C72 with a signal that triggers and the
/// firmware `384cded`: 23 of one channel and 21 of both, 22 and 21 at
/// 1 ms/div, and 3 at 10 ms/div. The table of `docs/scpi.md` has fewer.
const EVERY_SECS: [f64; 2] = [0.0435, 0.0475];
const RESTART_SECS: f64 = 0.0138;
/// And in the remote mode, which draws no traces: 57 to 62 of one channel
/// and 35 of both, and 23 to 25 at 1 ms/div.
const REMOTE_EVERY_SECS: [f64; 2] = [0.016, 0.0287];
const REMOTE_RESTART_SECS: f64 = 0.012;
/// How long an auto sweep waits for a trigger before it captures without
/// one. The FPGA decides that, and the firmware has no number for it.
/// Seen on a device at 1 ms/div: `TRIG:STAT?` answers `WAIT` 0.5 s after
/// the trigger went away and `AUTO` from 1 s on.
const AUTO_WAIT_SECS: f64 = 0.7;
/// The same from 100 ms/div on, after a capture without a trigger too: the
/// FPGA went on 0.53 s after the samples before the trigger were taken,
/// seen at 1 kS/s and at 500 S/s.
const SCAN_AUTO_WAIT_SECS: f64 = 0.53;
/// And how long after a capture that had none at the faster time bases, in
/// samples and at the least. Seen at 1 ms/div: 18 ms. That it is a number
/// of samples is a guess of `docs/fpga.md` of the firmware.
const AUTO_AGAIN_SAMPLES: f64 = 1500.0;
const AUTO_AGAIN_LEAST_SECS: f64 = 0.018;
/// What the spectrum costs in the remote mode, each capture: with it,
/// `WAV:FRAM?` of one channel gives 39 frames a second at 10 us/div
/// against 50 without, seen on a 2C72 (`docs/scpi.md` of the firmware).
const REMOTE_SPECTRUM_SECS: f64 = 0.0056;
/// The spectrum is made from a capture this often at the most, as the
/// screen is drawn.
const SPECTRUM_SECS: f64 = 0.033;
/// After the time a capture takes and this long without one,
/// `TRIG:STAT?` says `WAIT`.
const WAITING_AFTER_SECS: f64 = 0.3;
/// From 100 ms/div on and in the roll the scope reads what there is of a
/// capture four times a second.
const PART_SECS: f64 = 0.25;
/// How many times a search for the trigger looks at the signal, at the
/// most.
const SEARCH_STEPS_MOST: usize = 20_000;
/// How often the trigger looks at the signal, at the least: not only once
/// a sample at the slow time bases. Seen on a device: 1 kHz triggers at
/// 1 s/div, at 100 S/s.
const LOOK_SECS: f64 = 1e-5;
/// And which part of that, or of the time of a sample, it is: one that no
/// signal has a whole number of periods in, or its edges were never seen.
const LOOK_PART: f64 = 0.763_932_022_5;

/// The time bases, as `src/timebase.rs` of the firmware has them: 34 of
/// them, 5 ns/div to 500 s/div.
pub(crate) mod timebase {
    pub(crate) const COUNT: usize = 34;
    /// 1 ms/div.
    pub(crate) const START: u8 = 16;
    /// From 100 ms/div on a capture is shown while it is taken.
    pub(crate) const SCAN_FROM: u8 = 22;
    pub(crate) const SLOWEST: u8 = COUNT as u8 - 1;
    /// Below 1 us/div one channel that is on alone is sampled twice as
    /// fast.
    pub(crate) const INTERLEAVED_BELOW: u8 = 7;

    fn index(index: u8) -> usize {
        (index as usize).min(COUNT - 1)
    }

    /// The time of a division in ns.
    pub(crate) fn per_division(timebase: u8) -> u64 {
        let step = index(timebase) + 2;
        [1, 2, 5][step % 3] * 10u64.pow(step as u32 / 3)
    }

    /// What the 500 MHz clock is divided by, less one, for each half of
    /// the ADC.
    pub(crate) fn clock(timebase: u8) -> u64 {
        match index(timebase) {
            0..6 => 3,
            6..10 => 4,
            _ => 49,
        }
    }

    /// Of so many clocks of the ADC, and one more, one is kept.
    pub(crate) fn divider(timebase: u8) -> u64 {
        match index(timebase) {
            0..8 => 0,
            8 => 1,
            9 => 4,
            _ => per_division(timebase) / 10_000 - 1,
        }
    }

    /// Time from one sample of a channel to the next in ps with the two
    /// dividers of the clock; half of it with the interleaved sampling.
    pub(crate) fn period(clock: u64, divider: u64, interleaved: bool) -> u64 {
        let period = 2000 * (clock + 1) * (divider + 1);
        if interleaved { period / 2 } else { period }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Coupling {
    Dc,
    Ac,
    Gnd,
}

impl Coupling {
    pub(crate) const ALL: [Self; 3] = [Self::Dc, Self::Ac, Self::Gnd];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Dc => "DC",
            Self::Ac => "AC",
            Self::Gnd => "GND",
        }
    }
}

/// What is set for one channel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Input {
    pub on: bool,
    pub coupling: Coupling,
    /// V/div, 0 (10 mV/div) to 9 (10 V/div).
    pub scale: u8,
    /// Where 0 V is on the screen, in counts above the middle.
    pub position: i8,
    /// The attenuation of the probe, as an index of `PROBES`.
    pub probe: u8,
    /// The bandwidth limit of 20 MHz.
    pub limit: bool,
}

impl Input {
    pub(crate) fn probe(&self) -> i32 {
        PROBES[usize::from(self.probe).min(PROBES.len() - 1)]
    }

    /// V/div in mV at the tip of the probe.
    pub(crate) fn division_mv(&self) -> i32 {
        SCALE_MV[usize::from(self.scale).min(SCALES - 1)] * self.probe()
    }

    /// Counts of the screen for a volt at the tip of the probe.
    fn counts_per_volt(&self) -> f64 {
        COUNTS_PER_DIVISION * 1000.0 / f64::from(self.division_mv())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Slope {
    Rising,
    Falling,
    Either,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sweep {
    Auto,
    Normal,
    Single,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Trigger {
    pub source: u8,
    pub slope: Slope,
    pub sweep: Sweep,
    /// In counts of the screen above its middle: it stays where it is
    /// when its channel is moved.
    pub level: i8,
}

/// What the scope is doing, as `TRIG:STAT?` tells it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    Stopped,
    Waiting,
    Auto,
    Triggered,
    Roll,
}

/// How fast each half of the ADC may be clocked, by the grades of the
/// AD9288, as the firmware's `RateLimit`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RateLimit {
    /// No limit: 125 MSa/s for each half below 500 ns/div.
    Off,
    /// 100 MSa/s for each half: 200 MSa/s with one channel.
    Grade100,
    /// 71.4 MSa/s for each half (500 MHz / 7): 142.9 MSa/s.
    Grade80,
    /// 38.5 MSa/s for each half (500 MHz / 13): 76.9 MSa/s.
    Grade40,
}

impl RateLimit {
    /// The fastest first.
    pub(crate) const ALL: [Self; 4] = [Self::Off, Self::Grade100, Self::Grade80, Self::Grade40];

    /// The least that the 500 MHz clock is divided by, both dividers
    /// together, for a half of the ADC.
    const fn least_division(self) -> u64 {
        match self {
            Self::Off => 1,
            Self::Grade100 => 5,
            Self::Grade80 => 7,
            Self::Grade40 => 13,
        }
    }

    /// The highest sample rate with one channel, in Sa/s: 250 MSa/s
    /// without a limit, the fastest time base.
    pub(crate) const fn max_rate(self) -> i64 {
        match self {
            Self::Off => 250_000_000,
            _ => 1_000_000_000 / self.least_division() as i64,
        }
    }
}

/// What the screen shows, as `TIM:MODE` sets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum View {
    /// The traces over the time.
    Yt,
    /// From `timebase::SCAN_FROM` on.
    Roll,
    /// Channel 2 over channel 1, with both channels on.
    Xy,
    /// The spectrum of the one channel that is on.
    Fft,
}

/// What can be set of the scope.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Settings {
    pub channels: [Input; 2],
    /// Time base, as `timebase` counts them: 16 is 1 ms/div.
    pub timebase: u8,
    pub view: View,
    /// How fast each half of the ADC may be clocked.
    pub rate_limit: RateLimit,
    /// One channel that is on alone is sampled by both halves of the ADC
    /// in turn below 1 us/div, at twice the rate; off, by one half.
    pub interleave: bool,
    pub trigger: Trigger,
    /// Where the trigger is on the screen, in columns right of the
    /// middle.
    pub position: i16,
    /// The spectrum on a logarithmic frequency scale.
    pub log_frequency: bool,
    pub fft_window: Window,
    /// How many spectra are averaged, of `fft::AVERAGES`: 1 is none,
    /// `fft::MAX_HOLD` max hold.
    pub fft_average: u8,
    /// The level of the top of the grid of the spectrum, in hundredths of
    /// a dBV at the tip of the probe.
    pub fft_reference: i16,
    /// dB/div of the spectrum, of `fft::SCALES`.
    pub fft_scale: u8,
}

impl Settings {
    /// The settings at start and after `*RST`: channel 1 alone, DC,
    /// 500 mV/div, 1 ms/div, and the trigger on its rising edge at 1 V,
    /// auto sweep.
    pub(crate) const START: Self = Self {
        channels: [
            Input {
                on: true,
                coupling: Coupling::Dc,
                scale: 5,
                position: 0,
                probe: 0,
                limit: false,
            },
            Input {
                on: false,
                coupling: Coupling::Dc,
                scale: 5,
                position: 0,
                probe: 0,
                limit: false,
            },
        ],
        timebase: timebase::START,
        view: View::Yt,
        rate_limit: RateLimit::Grade100,
        interleave: true,
        trigger: Trigger {
            source: 0,
            slope: Slope::Rising,
            sweep: Sweep::Auto,
            level: 50,
        },
        position: 0,
        log_frequency: false,
        fft_window: Window::Hann,
        fft_average: 1,
        // `fft::top_dbv` at 500 mV/div with a 1X probe.
        fft_reference: 1000,
        fft_scale: 10,
    };

    pub(crate) fn roll(&self) -> bool {
        self.view == View::Roll
    }

    pub(crate) fn fft(&self) -> bool {
        self.view == View::Fft
    }

    /// The channel of the spectrum: the one that is on.
    pub(crate) fn spectrum_channel(&self) -> usize {
        usize::from(!self.channels[0].on)
    }

    /// The level of the top of the grid of the spectrum in hundredths of
    /// a dBV, and the hundredths of a dB of a count of the screen.
    pub(crate) fn fft_grid(&self) -> (i32, i32) {
        (
            i32::from(self.fft_reference),
            fft::count_cdb(self.fft_scale),
        )
    }

    /// The frequencies along the screen with the spectrum.
    pub(crate) fn axis(&self) -> Axis {
        Axis::new(
            1_000_000_000_000_000 / self.sample_period().max(1),
            self.log_frequency,
        )
    }

    /// Leaves the X-Y mode if not both channels are on, the spectrum if
    /// both are, and the roll if the time base has none.
    pub(crate) fn keep_view(&mut self) {
        let both = self.channels.iter().all(|c| c.on);
        if (self.view == View::Xy && !both)
            || (self.view == View::Fft && both)
            || (self.view == View::Roll && self.timebase < timebase::SCAN_FROM)
        {
            self.view = View::Yt;
        }
    }

    /// Shows the spectrum of channel `keep`, or of the other one if that
    /// is off, and turns the other off.
    pub(crate) fn show_spectrum(&mut self, keep: usize) {
        let keep = if self.channels[keep.min(1)].on {
            keep.min(1)
        } else {
            1 - keep.min(1)
        };
        self.channels[1 - keep].on = false;
        self.view = View::Fft;
    }

    /// Puts the top of the grid of the spectrum just above the level of a
    /// sine of four divisions of its channel, as `Enter` does.
    fn place_spectrum(&mut self) {
        let top = fft::top_dbv(self.channels[self.spectrum_channel()].division_mv());
        self.fft_reference = top.clamp(
            i32::from(fft::REFERENCE_LOWEST),
            i32::from(fft::REFERENCE_HIGHEST),
        ) as i16;
    }

    /// Of the settings, those that an acquisition is taken with: another
    /// of these starts it anew, as the firmware's `Fpga::apply` does. Not
    /// what is only of how a capture is shown.
    pub(crate) fn acquisition(&self) -> Self {
        Self {
            view: if self.roll() { View::Roll } else { View::Yt },
            log_frequency: false,
            fft_window: Window::Hann,
            fft_average: 1,
            fft_reference: 0,
            fft_scale: 0,
            ..*self
        }
    }

    /// The channel the trigger is on: the one wanted if it is on, the
    /// other if not.
    pub(crate) fn trigger_channel(&self) -> usize {
        let wanted = usize::from(self.trigger.source).min(1);
        if self.channels[wanted].on {
            wanted
        } else {
            1 - wanted
        }
    }

    /// The trigger level in mV at the tip of the probe.
    pub(crate) fn trigger_level_mv(&self) -> i32 {
        let input = &self.channels[self.trigger_channel()];
        (i32::from(self.trigger.level) - i32::from(input.position)) * input.division_mv() / 25
    }

    /// Moves channel `ch` to `position`. The trigger level of that
    /// channel moves with it and keeps its voltage, unless it would go
    /// past `LEVEL_LIMIT`, where it stops: as the firmware does.
    pub(crate) fn set_position(&mut self, ch: usize, position: i8) {
        let position = position.clamp(-VERTICAL_LIMIT, VERTICAL_LIMIT);
        if ch == self.trigger_channel() {
            let shift = i32::from(position) - i32::from(self.channels[ch].position);
            self.trigger.level = level(i32::from(self.trigger.level) + shift);
        }
        self.channels[ch].position = position;
    }

    /// Sets V/div of channel `ch`, an index of `SCALE_MV`. The trigger
    /// level of that channel keeps its voltage, to the nearest count,
    /// unless it would go past `LEVEL_LIMIT`: as the firmware does.
    pub(crate) fn set_scale(&mut self, ch: usize, scale: u8) {
        let scale = scale.min(SCALES as u8 - 1);
        let input = &self.channels[ch];
        if ch == self.trigger_channel() && scale != input.scale {
            let position = i32::from(input.position);
            let above = i32::from(self.trigger.level) - position;
            let (old, new) = (
                SCALE_MV[usize::from(input.scale).min(SCALES - 1)],
                SCALE_MV[usize::from(scale)],
            );
            let product = above * old;
            // To the nearest, half way away from 0.
            let above = (product + product.signum() * new / 2) / new;
            self.trigger.level = level(position + above);
        }
        self.channels[ch].scale = scale;
    }

    fn interleaved(&self) -> bool {
        self.interleave
            && !self.channels.iter().all(|c| c.on)
            && self.timebase < timebase::INTERLEAVED_BELOW
    }

    /// The two dividers of the clock: those of the time base, or, where
    /// they would clock a half of the ADC faster than `rate_limit` lets
    /// it, the divider of the limit and no second one, as the firmware's
    /// `Settings::clock`.
    pub(crate) fn clock(&self) -> (u64, u64) {
        let clock = timebase::clock(self.timebase);
        let divider = timebase::divider(self.timebase);
        let least = self.rate_limit.least_division();
        if (clock + 1) * (divider + 1) < least {
            (least - 1, 0)
        } else {
            (clock, divider)
        }
    }

    /// Time from one sample of a channel to the next in ps.
    pub(crate) fn sample_period(&self) -> u64 {
        let (clock, divider) = self.clock();
        timebase::period(clock, divider, self.interleaved())
    }

    fn sample_secs(&self) -> f64 {
        self.sample_period() as f64 * 1e-12
    }

    /// How many samples of a capture are before the trigger: the half,
    /// and from 100 ms/div on what is left of the trigger on the screen
    /// and a little more.
    fn pre(&self) -> usize {
        if self.timebase < timebase::SCAN_FROM {
            return PRE;
        }
        let columns = COLUMNS / 2 + i32::from(self.position);
        (columns * SLOW_SAMPLES_PER_COLUMN + 2 * EDGE_WINDOW as i32).max(PRE_LEAST as i32) as usize
    }
}

/// The wave types of the generator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Wave {
    Square,
    Ramp,
    Sine,
    Trapezoid,
}

impl Wave {
    /// The highest frequency that can be set, in Hz. The lowest is 1 Hz.
    fn max_frequency(self) -> u32 {
        match self {
            Self::Square => 10_000_000,
            Self::Ramp => 1_000_000,
            Self::Sine => 25_000_000,
            Self::Trapezoid => 5_000_000,
        }
    }
}

/// A number of the generator that can be set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Parameter {
    /// In Hz.
    Frequency,
    /// The peak, in mV.
    Amplitude,
    /// In mV.
    Offset,
    /// In percent, as the rest.
    Duty,
    Symmetry,
    Rise,
    High,
    Fall,
}

/// What a model without a generator has of them: the test signal.
pub(crate) const TEST_PARAMETERS: [Parameter; 2] = [Parameter::Frequency, Parameter::Duty];
/// The amplitude and the offset together are no more than this, in mV.
const GENERATOR_LEVEL_LIMIT: i32 = 2500;

/// What is set of the generator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Generator {
    pub output: bool,
    pub wave: Wave,
    pub frequency: u32,
    /// The peak, in mV.
    pub amplitude: u16,
    pub offset: i16,
    pub duty: u8,
    pub symmetry: u8,
    /// Rise, high and fall of the trapezoid, in percent.
    pub trapezoid: [u8; 3],
}

impl Generator {
    /// At start and after `*RST`: a square wave of 1 kHz, 2 V, without an
    /// offset, the output off.
    pub(crate) const START: Self = Self {
        output: false,
        wave: Wave::Square,
        frequency: 1000,
        amplitude: 2000,
        offset: 0,
        duty: 50,
        symmetry: 50,
        trapezoid: [20, 40, 20],
    };

    /// Makes it what a model without a generator can put out, the test
    /// signal: the frequency and the duty cycle as they are, the rest a
    /// square wave from 0 V to 2 V with the output on.
    pub(crate) fn limit(&mut self) {
        *self = Self {
            output: true,
            frequency: self.frequency.min(Wave::Square.max_frequency()),
            amplitude: 1000,
            offset: 1000,
            duty: self.duty,
            ..Self::START
        };
    }

    fn valid(&self) -> bool {
        (1..=self.wave.max_frequency()).contains(&self.frequency)
            && i32::from(self.amplitude) + i32::from(self.offset).abs() <= GENERATOR_LEVEL_LIMIT
            && self.duty <= 100
            && self.symmetry <= 100
            && self.trapezoid.iter().map(|&p| u32::from(p)).sum::<u32>() <= 100
    }

    pub(crate) fn get(&self, parameter: Parameter) -> i32 {
        match parameter {
            Parameter::Frequency => self.frequency as i32,
            Parameter::Amplitude => i32::from(self.amplitude),
            Parameter::Offset => i32::from(self.offset),
            Parameter::Duty => i32::from(self.duty),
            Parameter::Symmetry => i32::from(self.symmetry),
            Parameter::Rise => i32::from(self.trapezoid[0]),
            Parameter::High => i32::from(self.trapezoid[1]),
            Parameter::Fall => i32::from(self.trapezoid[2]),
        }
    }

    /// Sets a parameter, if that value can be set with the others as
    /// they are.
    pub(crate) fn set(&mut self, parameter: Parameter, value: i32) -> Result<(), ()> {
        let mut new = *self;
        let percent = u8::try_from(value).map_err(|_| ());
        match parameter {
            Parameter::Frequency => new.frequency = u32::try_from(value).map_err(|_| ())?,
            Parameter::Amplitude => new.amplitude = u16::try_from(value).map_err(|_| ())?,
            Parameter::Offset => new.offset = i16::try_from(value).map_err(|_| ())?,
            Parameter::Duty => new.duty = percent?,
            Parameter::Symmetry => new.symmetry = percent?,
            Parameter::Rise => new.trapezoid[0] = percent?,
            Parameter::High => new.trapezoid[1] = percent?,
            Parameter::Fall => new.trapezoid[2] = percent?,
        }
        if !new.valid() {
            return Err(());
        }
        *self = new;
        Ok(())
    }

    /// Another wave type, and the frequency no higher than it can be for
    /// that one.
    pub(crate) fn set_wave(&mut self, wave: Wave) {
        self.wave = wave;
        self.frequency = self.frequency.min(wave.max_frequency());
    }

    /// The wave at `phase` of a period, 0 to 1: from -1 to 1.
    fn shape(&self, phase: f64) -> f64 {
        let part = |percent: u8| f64::from(percent) / 100.0;
        match self.wave {
            Wave::Square => {
                if phase < part(self.duty) {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Ramp => {
                let rise = part(self.symmetry);
                if phase < rise {
                    2.0 * phase / rise - 1.0
                } else {
                    1.0 - 2.0 * (phase - rise) / (1.0 - rise).max(1e-9)
                }
            }
            Wave::Sine => (TAU * phase).sin(),
            Wave::Trapezoid => {
                let [rise, high, fall] = self.trapezoid.map(part);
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
        }
    }

    /// The frequency that comes out, in Hz: the firmware gives the FPGA
    /// a step of the phase, of which 2^32 at 250 MHz are a period. 1 Hz
    /// is 0.9895 Hz so, seen on a device.
    fn real_frequency(&self) -> f64 {
        const CLOCK_HZ: u64 = 250_000_000;
        let step = (u64::from(self.frequency) << 32) / CLOCK_HZ;
        step as f64 * CLOCK_HZ as f64 / (1u64 << 32) as f64
    }

    /// The mean of the wave, from -1 to 1.
    fn shape_mean(&self) -> f64 {
        let part = |percent: u8| f64::from(percent) / 100.0;
        match self.wave {
            Wave::Square => 2.0 * part(self.duty) - 1.0,
            Wave::Trapezoid => {
                let [rise, high, fall] = self.trapezoid.map(part);
                high - (1.0 - rise - high - fall)
            }
            Wave::Ramp | Wave::Sine => 0.0,
        }
    }
}

/// What comes out of the socket of the generator.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Output {
    pub generator: Generator,
    /// Whether the device has a generator. One without puts out 0 V where
    /// the wave is below its middle and 2 V where it is above, whatever
    /// else is set, the output too.
    pub real: bool,
}

impl Output {
    /// The lowest and the highest it gets, in volts; `None` if it is off.
    fn levels(&self) -> Option<(f64, f64)> {
        if !self.real {
            return Some((0.0, 2.0));
        }
        let generator = &self.generator;
        let (offset, amplitude) = (
            f64::from(generator.offset) / 1000.0,
            f64::from(generator.amplitude) / 1000.0,
        );
        generator
            .output
            .then_some((offset - amplitude, offset + amplitude))
    }

    fn at(&self, secs: f64) -> f64 {
        let Some((low, high)) = self.levels() else {
            return 0.0;
        };
        let phase = (self.generator.real_frequency() * secs).rem_euclid(1.0);
        let shape = self.generator.shape(phase);
        if self.real {
            (low + high) / 2.0 + (high - low) / 2.0 * shape
        } else if shape > 0.0 {
            high
        } else {
            low
        }
    }

    fn mean(&self) -> f64 {
        let Some((low, high)) = self.levels() else {
            return 0.0;
        };
        let mean = if self.real {
            self.generator.shape_mean()
        } else {
            2.0 * f64::from(self.generator.duty) / 100.0 - 1.0
        };
        (low + high) / 2.0 + (high - low) / 2.0 * mean
    }
}

/// The samples of a capture, as `WAV:PRE?` and `WAV:DATA?` give them.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Capture {
    /// What the capture was taken with.
    pub settings: Settings,
    /// Of each channel; empty for one that was off.
    pub samples: [Vec<u8>; 2],
    /// How many of the samples there are.
    pub points: usize,
    /// Which of the samples the trigger is. Past the last one in the
    /// roll, which has no trigger.
    pub trigger: i32,
    /// The acquisition it is of, as `Scope` counts them: a scan has
    /// many parts.
    acquisition: u64,
}

impl Capture {
    /// Takes the settings of `now` that are only of how a capture is
    /// shown, the probes and those of the spectrum, as the firmware's
    /// `Capture::show_as` does: a capture that is held while stopped is
    /// shown and sent with them.
    pub(crate) fn show_as(&mut self, now: &Settings) {
        let settings = &mut self.settings;
        settings.log_frequency = now.log_frequency;
        settings.fft_window = now.fft_window;
        settings.fft_average = now.fft_average;
        settings.fft_reference = now.fft_reference;
        settings.fft_scale = now.fft_scale;
        for (of, now) in settings.channels.iter_mut().zip(&now.channels) {
            of.probe = now.probe;
        }
    }

    /// The first of the `fft::POINTS` samples about the trigger that the
    /// spectrum is of, if the capture has them all, as the firmware's
    /// `to_spectrum` takes them. In the roll, whose trigger is past the
    /// last sample, that comes to the newest ones once there are
    /// `DEPTH`, which is a guess: the firmware takes them by `pre`.
    fn spectrum_samples(&self) -> Option<usize> {
        let first = (self.trigger.max(0) as usize)
            .saturating_sub(fft::POINTS / 2)
            .min(DEPTH - fft::POINTS);
        (first + fft::POINTS <= self.points).then_some(first)
    }

    /// Finds the edge that triggered, as `capture_to` in `src/fpga.rs` of
    /// the firmware does: the one nearest to sample `pre`, where the
    /// trigger is then, at the sample before or after the crossing that is
    /// nearer to the level. Without one it is `pre`.
    fn find_trigger(&mut self) {
        let settings = &self.settings;
        let pre = settings.pre();
        let samples = &self.samples[settings.trigger_channel()];
        let level = (MIDDLE + i32::from(settings.trigger.level)) as u8;
        let crosses = |i: usize| {
            let (before, after) = (samples[i - 1], samples[i]);
            let rising = before < level && after >= level;
            let falling = before > level && after <= level;
            match settings.trigger.slope {
                Slope::Rising => rising,
                Slope::Falling => falling,
                Slope::Either => rising || falling,
            }
        };
        let edge = (pre - EDGE_WINDOW..pre + EDGE_WINDOW)
            .filter(|&i| crosses(i))
            .min_by_key(|&i| i.abs_diff(pre));
        self.trigger = edge.map_or(pre, |i| {
            let to_level = u16::from(level.abs_diff(samples[i - 1]));
            let step = u16::from(samples[i].abs_diff(samples[i - 1]));
            if to_level * 2 < step { i - 1 } else { i }
        }) as i32;
    }
}

/// The average of the spectra of the captures, as the firmware's
/// `SpectrumAverage`: with the settings it is of, which start it anew when
/// they change.
pub(crate) struct Spectrum {
    pub bins: Average,
    /// The settings, as `key` has them.
    pub of: Settings,
    /// The acquisition a part of which went in: no other part does.
    counted: Option<u64>,
    /// The number of the capture that went in last.
    pub sequence: u32,
    /// When a spectrum was made last, in seconds of the signals.
    made: f64,
}

impl Spectrum {
    const fn new() -> Self {
        Self {
            bins: Average::new(),
            of: Settings::START,
            counted: None,
            sequence: 0,
            made: f64::NEG_INFINITY,
        }
    }

    /// Of the settings, those that change the levels of a spectrum: not
    /// the view, the position, the trigger, the frequency scale, where the
    /// spectrum is on the screen, nor the probes, as the levels are in
    /// counts.
    pub(crate) fn key(settings: &Settings) -> Settings {
        Settings {
            channels: settings.channels.map(|c| Input { probe: 0, ..c }),
            view: View::Fft,
            position: 0,
            trigger: Settings::START.trigger,
            log_frequency: false,
            fft_reference: 0,
            fft_scale: 0,
            ..*settings
        }
    }

    /// Whether there is a spectrum of `settings`, those of now, for
    /// `WAV:SPEC?`.
    pub(crate) fn of_now(&self, settings: &Settings) -> bool {
        self.bins.count() > 0 && Self::key(settings) == self.of
    }

    /// Takes the spectrum of a capture into the average: a capture that
    /// is new, numbered `sequence`, or the one that is held if the
    /// settings changed. One channel alone has a spectrum.
    fn take(&mut self, capture: &Capture, sequence: u32, now: f64, every: bool) {
        let settings = &capture.settings;
        let [on0, on1] = settings.channels.map(|c| c.on);
        if on0 == on1 {
            return;
        }
        let key = Self::key(settings);
        let changed = key != self.of;
        let new = sequence != self.sequence && self.counted != Some(capture.acquisition);
        if !changed && !(new && (every || now - self.made >= SPECTRUM_SECS)) {
            return;
        }
        let Some(first) = capture.spectrum_samples() else {
            return;
        };
        let samples = &capture.samples[settings.spectrum_channel()];
        let mut buf = [0u8; fft::BYTES];
        fft::spectrum(&mut buf, settings.fft_window, |n| {
            i32::from(samples[first + n])
        });
        if changed {
            self.of = key;
            self.bins.clear();
        }
        self.sequence = sequence;
        self.counted = Some(capture.acquisition);
        self.made = now;
        match settings.fft_average {
            fft::MAX_HOLD => self.bins.hold(&mut buf),
            n => self.bins.add(&mut buf, n),
        }
    }
}

/// How far the search for the trigger is.
#[derive(Clone, Copy)]
struct Search {
    at: f64,
    /// Whether the signal has been far enough below and above the level:
    /// the hysteresis.
    state: (bool, bool),
}

impl Search {
    fn from(at: f64) -> Self {
        Self {
            at,
            state: (false, false),
        }
    }
}

/// An acquisition that runs.
struct Acquisition {
    settings: Settings,
    /// When it was started, in seconds of the signals.
    began: f64,
    /// Up to where the trigger was looked for.
    search: Search,
    /// When the trigger came, and whether it was one or the auto sweep
    /// gave up waiting. With it, the capture: the signals are known
    /// ahead, the points are given out as their time comes.
    triggered: Option<(f64, bool, Capture)>,
    /// What the scope read of it last, where it reads a capture while it
    /// is taken: the scan and the roll. And which of its reads that was.
    shown: Option<Capture>,
    part: u64,
    /// Since when it is to be taken without a trigger: `TFOR`.
    forced: Option<f64>,
    /// Its number: one more than the one before.
    number: u64,
}

pub(crate) struct Scope {
    pub settings: Settings,
    pub running: bool,
    pub signals: [VirtualSignal; 2],
    acquisition: Acquisition,
    /// The last capture that is complete, or what there was of one when
    /// the scope was stopped.
    held: Option<Capture>,
    state: State,
    /// Counts the captures that were read: another number is another
    /// capture. What there is of a scan or of the roll is one each time
    /// it is read.
    sequence: u32,
    /// When the last capture was complete, or the scope began to run.
    last: f64,
    /// The last capture was taken without a trigger.
    untriggered: bool,
    /// The remote mode: the traces are not drawn, and a capture is read
    /// as soon as it is complete.
    pub remote: bool,
    /// Of the captures, with the spectrum on the screen.
    pub spectrum: Spectrum,
    /// For the noise.
    random: u64,
}

impl Scope {
    pub(crate) fn new(now: f64) -> Self {
        let settings = Settings::START;
        Self {
            settings,
            running: true,
            signals: [VirtualSignal::default_of(1), VirtualSignal::default_of(2)],
            acquisition: Acquisition {
                settings,
                began: now,
                search: Search::from(now),
                triggered: None,
                shown: None,
                part: 0,
                forced: None,
                number: 0,
            },
            held: None,
            state: State::Waiting,
            sequence: 0,
            last: now,
            untriggered: false,
            remote: false,
            spectrum: Spectrum::new(),
            random: 0x9e37_79b9_7f4a_7c15,
        }
    }

    pub(crate) fn state(&self) -> State {
        self.state
    }

    /// The number of the capture that is held.
    pub(crate) fn sequence(&self) -> u32 {
        self.sequence
    }

    /// Starts an acquisition with what is set now.
    pub(crate) fn restart(&mut self, now: f64) {
        self.acquisition = Acquisition {
            settings: self.settings,
            began: now,
            search: Search::from(now),
            triggered: None,
            shown: None,
            part: 0,
            forced: None,
            number: self.acquisition.number + 1,
        };
    }

    /// Has the acquisition that runs take its capture without a trigger.
    /// False while the scope is stopped.
    pub(crate) fn force(&mut self, now: f64) -> bool {
        if self.running && self.acquisition.forced.is_none() {
            self.acquisition.forced = Some(now);
        }
        self.running
    }

    pub(crate) fn run(&mut self, now: f64) {
        self.running = true;
        self.state = State::Waiting;
        self.last = now;
        self.untriggered = false;
        self.restart(now);
    }

    /// Stops, and keeps what was read of the capture that was being
    /// taken.
    pub(crate) fn stop(&mut self, now: f64, output: &Output) {
        if !self.running {
            return;
        }
        self.pause(now, output);
        self.running = false;
        self.state = State::Stopped;
    }

    /// Keeps what was read of the capture that is being taken, for the
    /// time the scope stands still: with the multimeter or the generator
    /// on the screen.
    pub(crate) fn pause(&mut self, now: f64, output: &Output) {
        self.advance(now, output);
        if self.running
            && let Some(shown) = self.acquisition.shown.take()
        {
            self.held = Some(shown);
        }
    }

    /// The capture that is held, without looking for a newer one.
    pub(crate) fn held(&self) -> Option<Capture> {
        self.held.clone()
    }

    /// Drops the capture that is held, as the zero calibration and the
    /// auto set do.
    pub(crate) fn forget(&mut self) {
        self.held = None;
    }

    /// The input of a channel at `secs`, in volts at the tip of the
    /// probe, as its coupling lets it through, without noise.
    fn volts(&self, settings: &Settings, channel: usize, secs: f64, output: &Output) -> f64 {
        let coupling = settings.channels[channel].coupling;
        if coupling == Coupling::Gnd {
            return 0.0;
        }
        let signal = &self.signals[channel];
        let ac = coupling == Coupling::Ac;
        let offset = if ac { 0.0 } else { signal.offset };
        // A single pole where the input ends.
        let bandwidth = if settings.channels[channel].limit {
            LIMITED_HZ
        } else {
            BANDWIDTH_HZ
        };
        match signal.waveform {
            VirtualWaveform::Off => 0.0,
            VirtualWaveform::Sine => {
                let ratio = signal.frequency / bandwidth;
                let passed = signal.amplitude / (1.0 + ratio * ratio).sqrt();
                offset + passed / 2.0 * (TAU * signal.frequency * secs - ratio.atan()).sin()
            }
            VirtualWaveform::Square => {
                let phase = (signal.frequency * secs).rem_euclid(1.0);
                // Each edge goes towards its level as fast as the input
                // allows.
                let (level, since) = if phase < 0.5 {
                    (1.0, phase)
                } else {
                    (-1.0, phase - 0.5)
                };
                let left = (-TAU * bandwidth * since / signal.frequency.max(1e-9)).exp();
                offset + signal.amplitude / 2.0 * level * (1.0 - 2.0 * left)
            }
            VirtualWaveform::Generator => output.at(secs) - if ac { output.mean() } else { 0.0 },
        }
    }

    /// Where on the screen a channel is at `secs`, in counts above the
    /// middle.
    fn counts(&self, settings: &Settings, channel: usize, secs: f64, output: &Output) -> f64 {
        let input = &settings.channels[channel];
        f64::from(input.position)
            + self.volts(settings, channel, secs, output) * input.counts_per_volt()
    }

    /// Noise of about 1 RMS: the sum of a few even ones.
    fn noise(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..4 {
            sum += self.uniform() - 0.5;
        }
        // Four of a variance of 1/12 each.
        sum * 3f64.sqrt()
    }

    /// A number from 0 to 1.
    fn uniform(&mut self) -> f64 {
        // xorshift64.
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }

    /// `count` samples of every channel that is on, the first at `from`.
    fn samples(
        &mut self,
        settings: &Settings,
        from: f64,
        count: usize,
        output: &Output,
    ) -> [Vec<u8>; 2] {
        let step = settings.sample_secs();
        let mut samples = [Vec::new(), Vec::new()];
        for (channel, samples) in samples.iter_mut().enumerate() {
            if !settings.channels[channel].on {
                continue;
            }
            let noise = f64::from(self.signals[channel].noise);
            samples.reserve(count);
            for index in 0..count {
                let secs = from + index as f64 * step;
                let sample = f64::from(MIDDLE)
                    + self.counts(settings, channel, secs, output)
                    + self.noise() * noise;
                samples.push(sample.round().clamp(0.0, 255.0) as u8);
            }
        }
        samples
    }

    /// When the signal of the trigger channel crosses the level as the
    /// slope wants it, from where `search` is up to `to`. `search` goes on
    /// with it: what the signal was before is known at the next call.
    fn crossing(
        &self,
        settings: &Settings,
        search: &mut Search,
        to: f64,
        output: &Output,
    ) -> Option<f64> {
        let step = settings.sample_secs().min(LOOK_SECS) * LOOK_PART;
        let steps = ((to - search.at) / step) as usize;
        // Not every step of a long time at a fast time base: every
        // so-manieth, and every one only between the two that the
        // signal crossed the level between. An edge of a signal that is
        // back before the next one looked at is missed so.
        let stride = steps.div_ceil(SEARCH_STEPS_MOST).max(1);
        let coarse = step * stride as f64;
        let from = search.at;
        let found = self.crossing_in(settings, from, to, coarse, &mut search.state, output);
        let Some((at, before)) = found else {
            let looked = ((to - from) / coarse).max(0.0) as usize;
            search.at = from + looked as f64 * coarse;
            return None;
        };
        let at = if stride == 1 {
            at
        } else {
            let mut state = before;
            self.crossing_in(settings, at - coarse, at, step, &mut state, output)
                .map_or(at, |(at, _)| at)
        };
        // Where between the last two looks: the samples are placed by it.
        let source = settings.trigger_channel();
        let level = f64::from(settings.trigger.level);
        let above = |secs: f64| self.counts(settings, source, secs, output) >= level;
        let (mut early, mut late) = (at - step, at);
        let after = above(late);
        for _ in 0..8 {
            let middle = (early + late) / 2.0;
            if above(middle) == after {
                late = middle;
            } else {
                early = middle;
            }
        }
        Some(late)
    }

    /// How far before sample `pre` the edge is that triggered, in samples.
    ///
    /// Seen on a 2C72, 300 captures at each of several time bases: up to
    /// 1 us/div and at 10 us/div, where every sample of the ADC is kept,
    /// anywhere from 1 to 3 samples with one channel on, of which the FPGA
    /// takes pairs, and from 1 to 2 with both. At 2 us/div and 5 us/div,
    /// where one of 2 and of 5 is kept, less. So the trigger is a clock of
    /// the ADC late. At 100 kS/s that is next to nothing, and the edge at
    /// `pre` or one before, as `docs/fpga.md` of the firmware has it.
    fn edge_before(&mut self, settings: &Settings) -> f64 {
        let both = settings.channels.iter().all(|c| c.on);
        let per_pair = if both { 1.0 } else { 2.0 };
        let delay = 1.0 / (settings.clock().1 + 1) as f64;
        delay + per_pair * self.uniform()
    }

    /// The first time from `from` to `to`, `step` apart, at which the
    /// signal of the trigger's channel has crossed the level in the
    /// direction of the slope, and what `state` was a step before it.
    /// `state` is whether the signal has been far enough below and above
    /// the level: the hysteresis.
    fn crossing_in(
        &self,
        settings: &Settings,
        from: f64,
        to: f64,
        step: f64,
        state: &mut (bool, bool),
        output: &Output,
    ) -> Option<(f64, (bool, bool))> {
        let source = settings.trigger_channel();
        let level = f64::from(settings.trigger.level);
        let rising = settings.trigger.slope != Slope::Falling;
        let falling = settings.trigger.slope != Slope::Rising;
        let mut before = self.counts(settings, source, from, output);
        let steps = ((to - from) / step) as usize;
        for index in 1..=steps {
            let secs = from + index as f64 * step;
            let now = self.counts(settings, source, secs, output);
            let was = *state;
            state.0 |= before <= level - TRIGGER_HYSTERESIS;
            state.1 |= before >= level + TRIGGER_HYSTERESIS;
            let crossed = (rising && state.0 && before < level && now >= level)
                || (falling && state.1 && before > level && now <= level);
            if crossed {
                return Some((secs, was));
            }
            before = now;
        }
        None
    }

    /// Brings the scope to where it would be at `now`: the captures, and
    /// the spectrum of them.
    pub(crate) fn advance(&mut self, now: f64, output: &Output) {
        self.acquire(now, output);
        self.take_spectrum(now);
    }

    /// With the spectrum on the screen, makes that of the capture that
    /// is held if it is new or the settings changed, as the firmware does
    /// for the screen, or in the remote mode for `WAV:SPEC?`: at most every
    /// `SPECTRUM_SECS`, but the last of a single sweep. While the scope
    /// runs without it, the average starts anew: max hold is not to keep
    /// the peaks of before.
    fn take_spectrum(&mut self, now: f64) {
        if !self.settings.fft() {
            if self.running {
                self.spectrum.bins.clear();
            }
            return;
        }
        let shown = self.acquisition.shown.as_ref().filter(|_| self.running);
        let Some(capture) = shown.or(self.held.as_ref()) else {
            return;
        };
        let mut capture = capture.clone();
        capture.show_as(&self.settings);
        let every = !self.running;
        self.spectrum.take(&capture, self.sequence, now, every);
    }

    /// Looks for the trigger of the acquisition that runs, and once its
    /// capture is complete holds that and starts the next, or stops after
    /// a single sweep.
    fn acquire(&mut self, now: f64, output: &Output) {
        if !self.running {
            return;
        }
        let settings = self.acquisition.settings;
        if settings.roll() {
            self.state = State::Roll;
            self.read_part(now, output);
            return;
        }
        let step = settings.sample_secs();
        let window = DEPTH as f64 * step;
        let pre = settings.pre();
        if self.acquisition.triggered.is_none() {
            let armed = self.acquisition.began + pre as f64 * step;
            if now >= armed {
                let auto = settings.trigger.sweep == Sweep::Auto;
                let patience = if settings.timebase >= timebase::SCAN_FROM {
                    SCAN_AUTO_WAIT_SECS
                } else if self.untriggered {
                    (AUTO_AGAIN_SAMPLES * step).clamp(AUTO_AGAIN_LEAST_SECS, AUTO_WAIT_SECS)
                } else {
                    AUTO_WAIT_SECS
                };
                let give_up = armed + patience;
                let mut search = self.acquisition.search;
                search.at = search.at.max(armed);
                let to = if auto { now.min(give_up) } else { now };
                let forced = self.acquisition.forced.map(|at| at.max(armed));
                let to = forced.map_or(to, |at| to.min(at));
                let found = match self.crossing(&settings, &mut search, to, output) {
                    Some(at) => Some((at, true)),
                    None if forced.is_some_and(|at| now >= at) => forced.map(|at| (at, false)),
                    None if auto && now >= give_up => Some((give_up, false)),
                    None => None,
                };
                self.acquisition.search = search;
                if let Some((at, real)) = found {
                    let edge = pre as f64 - self.edge_before(&settings);
                    let from = at - edge * step;
                    let mut capture = Capture {
                        settings,
                        samples: self.samples(&settings, from, DEPTH, output),
                        points: DEPTH,
                        trigger: pre as i32,
                        acquisition: self.acquisition.number,
                    };
                    capture.find_trigger();
                    self.acquisition.triggered = Some((at, real, capture));
                }
            }
        }
        match &self.acquisition.triggered {
            Some((at, real, capture)) => {
                let real = *real;
                self.state = if real { State::Triggered } else { State::Auto };
                let complete = at + (DEPTH - pre) as f64 * step;
                if now >= complete {
                    self.held = Some(capture.clone());
                    self.sequence = self.sequence.wrapping_add(1);
                    self.last = complete;
                    self.untriggered = !real;
                    if settings.trigger.sweep == Sweep::Single {
                        self.running = false;
                        self.state = State::Stopped;
                    } else {
                        let (every, restart) = if self.remote {
                            (REMOTE_EVERY_SECS, REMOTE_RESTART_SECS)
                        } else {
                            (EVERY_SECS, RESTART_SECS)
                        };
                        let both = settings.channels.iter().all(|c| c.on);
                        let mut every = every[usize::from(both)];
                        if self.remote && self.settings.fft() {
                            every += REMOTE_SPECTRUM_SECS;
                        }
                        let next = (complete + restart).max(self.acquisition.began + every);
                        self.restart(now.max(next).min(now + every));
                    }
                } else if settings.timebase >= timebase::SCAN_FROM {
                    self.read_part(now, output);
                }
            }
            None if now - self.last > window + WAITING_AFTER_SECS => {
                self.state = State::Waiting;
            }
            None => {}
        }
    }

    /// Reads what there is of a capture that is not complete, as the
    /// scope does four times a second where it shows that: in the scan
    /// from 100 ms/div on once the trigger came, and in the roll.
    fn read_part(&mut self, now: f64, output: &Output) {
        let settings = self.acquisition.settings;
        let step = settings.sample_secs();
        let began = self.acquisition.began;
        let part = ((now - began) / PART_SECS).max(0.0) as u64;
        if part == self.acquisition.part {
            return;
        }
        // When it was read.
        let read = began + part as f64 * PART_SECS;
        let capture = if settings.roll() {
            let points = (((read - began) / step) as usize).min(DEPTH);
            // The newest sample is one period before the read.
            let from = read - points as f64 * step;
            Capture {
                settings,
                samples: self.samples(&settings, from, points, output),
                points,
                trigger: points as i32,
                acquisition: self.acquisition.number,
            }
        } else {
            let Some((at, _, capture)) = &self.acquisition.triggered else {
                return;
            };
            if read < *at {
                return;
            }
            let points = (settings.pre() + ((read - at) / step) as usize).min(DEPTH);
            // Not before the edge can be looked for.
            if points < settings.pre() + EDGE_WINDOW {
                return;
            }
            let mut capture = capture.clone();
            capture.points = points;
            for samples in &mut capture.samples {
                samples.truncate(points);
            }
            capture
        };
        if capture.points == 0 {
            return;
        }
        self.acquisition.part = part;
        self.acquisition.shown = Some(capture);
        self.sequence = self.sequence.wrapping_add(1);
    }

    /// The capture that the scope holds at `now`, which `WAV:PRE?`,
    /// `WAV:DATA?` and `WAV:FRAM?` are of. While a scan has no trigger
    /// yet, it is still the capture before it: seen on a device.
    pub(crate) fn capture(&mut self, now: f64, output: &Output) -> Option<Capture> {
        self.advance(now, output);
        if self.running
            && let Some(shown) = &self.acquisition.shown
        {
            return Some(shown.clone());
        }
        self.held.clone()
    }

    /// When the capture that is being taken is complete, if that is
    /// known: for waiting no longer than needed.
    pub(crate) fn complete_at(&self) -> Option<f64> {
        let settings = &self.acquisition.settings;
        let (at, _, _) = self.acquisition.triggered.as_ref()?;
        Some(at + (DEPTH - settings.pre()) as f64 * settings.sample_secs())
    }

    /// What a channel gets: its frequency, from its lowest to its
    /// highest, and around which it is, in volts. `None` for no signal.
    fn signal(&self, channel: usize, output: &Output) -> Option<(f64, f64, f64)> {
        let signal = &self.signals[channel];
        let (frequency, amplitude, middle) = match signal.waveform {
            VirtualWaveform::Off => return None,
            VirtualWaveform::Generator => {
                let (low, high) = output.levels()?;
                (
                    output.generator.real_frequency(),
                    high - low,
                    (low + high) / 2.0,
                )
            }
            _ => (signal.frequency, signal.amplitude, signal.offset),
        };
        (amplitude > 0.0 && frequency > 0.0).then_some((frequency, amplitude, middle))
    }

    /// Whether the input of a channel is at 0 V, as the zero calibration
    /// needs it.
    pub(crate) fn grounded(&self, channel: usize, output: &Output) -> bool {
        match self.signals[channel].waveform {
            VirtualWaveform::Off => true,
            VirtualWaveform::Generator => output.levels().is_none(),
            _ => self.signals[channel].amplitude == 0.0 && self.signals[channel].offset == 0.0,
        }
    }

    /// What `AUT` does: V/div and the position of every channel that is
    /// on and has a signal, six divisions at the most, or three with both
    /// channels on, channel 1 above channel 2; the fastest time base that
    /// shows three periods; the trigger half way up the signal, auto
    /// sweep; and runs. `false`, and nothing changed, if no channel that
    /// is on has a signal.
    ///
    /// The firmware finds these from captures, and what it comes to with
    /// a given signal was not compared: the numbers here are those of
    /// "What `AUT` sets" in its `docs/scpi.md`. The trigger stays on its
    /// channel if that has a signal, and goes to the one that has
    /// otherwise; the slope stays.
    pub(crate) fn auto_set(&mut self, now: f64, output: &Output) -> bool {
        let mut new = self.settings;
        let both = new.channels.iter().all(|c| c.on);
        let divisions = if both { 3.0 } else { 6.0 };
        let mut found: [Option<(f64, f64)>; 2] = [None; 2];
        for channel in 0..2 {
            if !new.channels[channel].on {
                continue;
            }
            let Some((frequency, amplitude, middle)) = self.signal(channel, output) else {
                continue;
            };
            // Where the middle of the signal goes, in counts.
            let place = match (both, channel) {
                (false, _) => 0.0,
                (true, 0) => 2.0 * COUNTS_PER_DIVISION,
                (true, _) => -2.0 * COUNTS_PER_DIVISION,
            };
            let input = &mut new.channels[channel];
            // The smallest V/div that has the signal on that many
            // divisions and its zero within reach of the position.
            for scale in 0..SCALES as u8 {
                input.scale = scale;
                let volts = f64::from(input.division_mv()) / 1000.0;
                let position = place - middle * input.counts_per_volt();
                if amplitude <= divisions * volts && position.abs() <= f64::from(VERTICAL_LIMIT) {
                    break;
                }
            }
            let position = place - middle * input.counts_per_volt();
            let limit = f64::from(VERTICAL_LIMIT);
            input.position = position.round().clamp(-limit, limit) as i8;
            let level = f64::from(input.position) + middle * input.counts_per_volt();
            found[channel] = Some((frequency, level));
        }
        let wanted = new.trigger_channel();
        let source = if found[wanted].is_some() {
            wanted
        } else {
            1 - wanted
        };
        let Some((frequency, level)) = found[source] else {
            return false;
        };
        let limit = f64::from(LEVEL_LIMIT);
        new.trigger.source = source as u8;
        new.trigger.level = level.round().clamp(-limit, limit) as i8;
        new.trigger.sweep = Sweep::Auto;
        // Three periods on the twelve divisions, or more.
        let period_ns = 1e9 / frequency;
        new.timebase = (0..timebase::COUNT as u8)
            .find(|&t| timebase::per_division(t) as f64 * 12.0 >= 3.0 * period_ns * (1.0 - 1e-9))
            .unwrap_or(timebase::SLOWEST);
        new.keep_view();
        if new.fft() {
            new.place_spectrum();
        }
        self.settings = new;
        self.held = None;
        self.run(now);
        true
    }
}
