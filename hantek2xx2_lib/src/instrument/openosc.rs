//! What is different with OpenOSC: what `SYST:CAP?` and `ACQ:SETT?` tell,
//! which part of a record is read, and the multimeter.
//!
//! From `src/scpi` of the firmware, version 0.23.28, and tried on the
//! emulator that `tests.rs` names, which runs that code of 0.23.10. Nothing
//! of it was seen on a device.

pub(super) mod meter;

use super::{
    ChannelSettings, Coupling, Fields, Result, ScopeSettings, Slope, Sweep, TimeMode, TriggerState,
};
use crate::instrument::TriggerSettings;

/// The divisions that the screen of the device is wide. `TIM:OFFS` is the
/// time of its middle, and the trigger is on it.
pub(super) const TIME_DIVISIONS: f64 = 10.0;
/// The device rolls from here on, with the auto sweep and if `ACQ:ROLL`
/// lets it.
pub(super) const ROLL_FROM: f64 = 0.2;
/// As many samples of a channel are read as they are. Of more than these,
/// only the lowest and the highest of each stretch are.
const SAMPLES_MOST: u32 = 4096;
/// How many stretches there are then at the most. Two bytes each: a
/// channel is never more than [`SAMPLES_MOST`] bytes.
const STRETCHES: u32 = SAMPLES_MOST / 2;
/// Samples beyond each edge of the screen, where there are more than are
/// read as they are: for the curve through those at the edge.
const MARGIN: u32 = 16;

/// The value of `key` in the reply to `SYST:CAP?`,
/// `MODEL=ZT703S,FW=0.23.10,CHAN=2`.
pub(super) fn capability<'a>(reply: &'a str, key: &str) -> Option<&'a str> {
    reply.split(',').find_map(|field| {
        let (name, value) = field.split_once('=')?;
        (name.trim() == key).then_some(value.trim())
    })
}

/// The queries that [`settings`] takes the replies of.
pub(super) const SETTINGS: &str = "ACQ:SETT?;ACQ:SRAT?;TRIG:SWE?;TRIG:STAT?";

pub(super) fn settings(reply: &str) -> Result<ScopeSettings> {
    let mut line = Fields::new(reply);
    let group = line.text()?;
    let sample_rate = line.number()?;
    let sweep = line.with(Sweep::parse)?;
    let state = line.with(TriggerState::parse)?;

    let mut fields = Fields::split(group, '|');
    let time_scale = fields.number()?;
    let time_offset = fields.number()?;
    let source = fields.with(|field| match field {
        "CHAN1" => Some(1),
        "CHAN2" => Some(2),
        _ => None,
    })?;
    let slope = fields.with(Slope::parse)?;
    let level = fields.number()?;
    // Noise rejection, the trigger position, which is the time offset in
    // percent, and the depth.
    for _ in 0..3 {
        fields.text()?;
    }
    let roll = fields.flag()?;
    // Interleaved sampling.
    fields.text()?;
    let mut channel = || -> Result<ChannelSettings> {
        Ok(ChannelSettings {
            on: fields.flag()?,
            coupling: fields.with(Coupling::parse)?,
            probe: fields.number()?.round() as u32,
            scale: fields.number()?,
            offset: fields.number()?,
            bandwidth_limit: false,
        })
    };
    let channels = [channel()?, channel()?];

    let rolls = rolls(roll, time_scale, sweep);
    Ok(ScopeSettings {
        channels,
        time_scale,
        time_offset,
        time_mode: if rolls {
            TimeMode::Roll
        } else {
            TimeMode::Main
        },
        sample_rate,
        max_sample_rate: None,
        interleave: None,
        trigger: TriggerSettings {
            source,
            slope,
            level,
            sweep,
        },
        // The normal sweep tells `RUN` too, before it waits.
        state: match state {
            TriggerState::Roll if !rolls => TriggerState::Waiting,
            state => state,
        },
    })
}

/// Whether the device rolls, set so and running.
pub(super) fn rolls(allowed: bool, time_scale: f64, sweep: Sweep) -> bool {
    allowed && sweep == Sweep::Auto && time_scale >= ROLL_FROM * (1.0 - 1e-6)
}

/// The record that the device takes or holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Record {
    pub samples: u32,
    /// The time between two samples, in s.
    pub interval: f64,
    /// s/div.
    pub time_scale: f64,
    /// The time of the middle of the screen, in s from the trigger.
    pub time_offset: f64,
    /// The record grows, and its newest sample is at the right edge.
    pub roll: bool,
}

/// The part of a record that is read with each frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Window {
    record: Record,
    /// The first sample, counted from 0, and how many.
    first: u32,
    count: u32,
    /// How many stretches they are sent as; 0 for the samples as they are.
    stretches: u32,
}

impl Window {
    /// The screen and half as much again to each side, or less of that
    /// where it is more samples than are read as they are.
    pub fn of(record: Record) -> Self {
        let screen = (TIME_DIVISIONS * record.time_scale / record.interval)
            .round()
            .clamp(1.0, f64::from(record.samples.max(1))) as u32;
        let margin = if screen * 2 <= SAMPLES_MOST {
            screen / 2
        } else {
            MARGIN
        };
        let left = if record.roll {
            record.samples - screen
        } else {
            // The trigger is at the same part of the record as of the
            // screen, so there is as much of it before the screen.
            (record.trigger_part() * f64::from(record.samples - screen)).round() as u32
        };
        let first = left.saturating_sub(margin);
        let end = (left + screen + margin).min(record.samples);
        let count = end - first;
        Self {
            record,
            first,
            count,
            stretches: if count > SAMPLES_MOST { STRETCHES } else { 0 },
        }
    }

    pub fn rolls(&self) -> bool {
        self.record.roll
    }

    /// The time between two samples of the record.
    pub fn interval(&self) -> f64 {
        self.record.interval
    }

    /// Whether the record is as long as the screen: one that rolls is not
    /// from the beginning.
    pub fn fills_the_screen(&self) -> bool {
        let screen = TIME_DIVISIONS * self.record.time_scale;
        !self.record.roll || f64::from(self.record.samples) * self.record.interval >= 0.999 * screen
    }

    /// What has the device send it.
    pub fn line(&self) -> String {
        format!(
            "WAV:POIN:MODE PEAK;WAV:STAR {};WAV:STOP {};WAV:POIN {}",
            self.first + 1,
            self.first + self.count,
            self.stretches,
        )
    }

    /// The time of the first point, where the device does not tell it: a
    /// record without a trigger begins at 0 for it. The points are placed
    /// as if the trigger was where it is set to be, and in the roll mode so
    /// that the newest is one interval before 0, as hantek2xx2-fw does.
    pub fn origin(&self, points: usize, increment: f64, told: f64) -> f64 {
        if self.record.roll {
            return -(points as f64) * increment;
        }
        let first = f64::from(self.first) * self.record.interval;
        if (told - first).abs() < self.record.interval / 2.0 {
            first + self.record.start()
        } else {
            told
        }
    }

    /// Whether points that are so far apart and begin there are those of
    /// this window: not after a key of the device changed the time base or
    /// moved the trigger. The trigger is found to some samples.
    pub fn matches(&self, increment: f64, origin: f64) -> bool {
        let stride = match self.stretches {
            0 => 1,
            most => self.count.div_ceil(most),
        };
        let expected = self.record.interval * f64::from(stride);
        if (increment / expected - 1.0).abs() > 1e-4 {
            return false;
        }
        let begins = f64::from(self.first) * self.record.interval + self.record.start();
        let near = (32.0 * self.record.interval).max(0.02 * self.record.time_scale);
        self.record.roll || (origin - begins).abs() <= near
    }
}

impl Record {
    /// How much of the record, and of the screen, is before the trigger.
    fn trigger_part(&self) -> f64 {
        (0.5 - self.time_offset / (TIME_DIVISIONS * self.time_scale)).clamp(0.0, 1.0)
    }

    /// The time of the first sample, in s from the trigger.
    fn start(&self) -> f64 {
        -self.trigger_part() * f64::from(self.samples.saturating_sub(1)) * self.interval
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(samples: u32, interval: f64, time_scale: f64, time_offset: f64) -> Record {
        Record {
            samples,
            interval,
            time_scale,
            time_offset,
            roll: false,
        }
    }

    #[test]
    fn settings_as_the_emulator_tells_them() {
        let reply = "1e-3|2.5e-3|CHAN1|POS|0|1|2.5e+1|3.2768e+4|1|0|1|DC|1e+0|5e-1|0\
            |0|AC|1e+1|2.5e+1|-5e+0|EDGE|GRE|1e-6|1e-5|-3.75e-1|0;3.2767e+6;AUTO;TD";
        let settings = settings(reply).unwrap();
        assert_eq!(settings.time_scale, 1e-3);
        assert_eq!(settings.time_offset, 2.5e-3);
        assert_eq!(settings.time_mode, TimeMode::Main);
        assert_eq!(settings.sample_rate, 3.2767e6);
        assert_eq!(settings.state, TriggerState::Triggered);
        assert_eq!(settings.trigger.slope, Slope::Rising);
        assert!(settings.channels[0].on && !settings.channels[1].on);
        let second = settings.channels[1];
        assert_eq!(
            (second.probe, second.scale, second.offset),
            (10, 25.0, -5.0)
        );
        assert_eq!(second.coupling, Coupling::Ac);
        assert!(super::settings("NAN;1;AUTO;TD").is_err());
    }

    #[test]
    fn capabilities_by_their_names() {
        let reply = "MODEL=ZT703S,FW=0.23.10,CHAN=2,GEN=DAC,DATA=WAVE;ENV";
        assert_eq!(capability(reply, "MODEL"), Some("ZT703S"));
        assert_eq!(capability(reply, "DATA"), Some("WAVE;ENV"));
        assert_eq!(capability(reply, "CHA"), None);
    }

    #[test]
    fn window_of_a_record_that_is_the_screen() {
        // 1 ms/div: the record is the ten divisions and no more.
        let window = Window::of(record(32768, 1e-2 / 32767.0, 1e-3, 0.0));
        assert_eq!((window.first, window.count), (0, 32768));
        assert_eq!(
            window.line(),
            "WAV:POIN:MODE PEAK;WAV:STAR 1;WAV:STOP 32768;WAV:POIN 2048"
        );
    }

    #[test]
    fn window_of_a_record_longer_than_the_screen() {
        // 1 us/div at 100 MSa/s: 1000 samples of the 32768 are the screen.
        let window = Window::of(record(32768, 1e-8, 1e-6, 0.0));
        assert_eq!(window.count, 2000);
        assert_eq!(window.stretches, 0);
        // The trigger is in the middle of both.
        assert!((i64::from(window.first) - (16384 - 1000)).abs() <= 1);
        // With the trigger at the left edge the record begins with it, and
        // at the right edge it ends with it.
        assert_eq!(Window::of(record(32768, 1e-8, 1e-6, 5e-6)).first, 0);
        let right = Window::of(record(32768, 1e-8, 1e-6, -5e-6));
        assert_eq!(right.first + right.count, 32768);
    }

    #[test]
    fn rolling_shows_the_newest() {
        let mut grown = record(5000, 1e-3, 0.2, 0.0);
        grown.roll = true;
        let window = Window::of(grown);
        assert_eq!(window.first + window.count, 5000);
        assert!(window.fills_the_screen());
        assert_eq!(window.origin(10, 1e-3, 0.0), -1e-2);
        // Fewer than the screen is wide.
        grown.samples = 300;
        let window = Window::of(grown);
        assert_eq!((window.first, window.count), (0, 300));
        assert!(!window.fills_the_screen());
    }

    #[test]
    fn points_without_a_trigger_are_placed() {
        let window = Window::of(record(32768, 1e-8, 1e-6, 0.0));
        let untold = f64::from(window.first) * 1e-8;
        let placed = window.origin(2000, 1e-8, untold);
        assert!((placed + 1e-5).abs() < 2e-8, "{placed}");
        assert_eq!(window.origin(2000, 1e-8, -9.99e-6), -9.99e-6);
        assert!(window.matches(1e-8, placed));
        assert!(!window.matches(2e-8, placed));
        assert!(!window.matches(1e-8, placed + 5e-6));
    }
}
