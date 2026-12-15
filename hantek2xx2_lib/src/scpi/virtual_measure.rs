//! What is measured of the samples of one channel: the levels, the RMS
//! and, from its edges, the period, the duty cycle and the rise and
//! fall times. In counts and samples, without floats; what a count and
//! a sample are is the caller's.
//!
//! The edges are those through the middle between the least and the
//! greatest sample, whatever the trigger level is, with a hysteresis of
//! an eighth of the signal each way. The rise time is from 10 % to 90 %
//! of the way from the least to the greatest sample, so an overshoot
//! makes it shorter than it is; there is no top and base of a
//! histogram.
//!
//! This is `src/measure.rs` of hantek2xx2-fw, so that `WAV:MEAS?` and
//! `MEAS:ITEM?` of the virtual device answer what the firmware would of
//! the same samples. The measurements of the GUI are its own.

/// A signal of fewer counts from its least to its greatest sample has
/// no edges: it is noise.
const FLAT: u32 = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Measured {
    pub min: u8,
    pub max: u8,
    /// In tenths of a count.
    pub mean: i32,
    /// About the count `zero`, in tenths of a count.
    pub rms: u32,
    /// About the mean, in tenths of a count.
    pub ac_rms: u32,
    /// A sample is 0 or 255: the signal may go further than the range.
    pub clipped: bool,
    /// How many rising edges there are.
    pub edges: u16,
    /// The mean distance of the rising edges, in hundredths of a sample.
    /// `None` with fewer than two.
    pub period: Option<u32>,
    /// How much of the time between the first and the last rising edge
    /// the signal is above its middle, in tenths of a percent.
    pub duty: Option<u16>,
    /// The mean time from 10 % to 90 % of the rising edges, in
    /// hundredths of a sample, and from 90 % to 10 % of the falling
    /// ones. `None` if no edge is whole.
    pub rise: Option<u32>,
    pub fall: Option<u32>,
}

/// Where a line from `before` at the sample `i - 1` to `after` at `i`
/// is at `level`, in hundredths of a sample. The three are in the same
/// unit, and `level` is between the two.
fn crossing(i: usize, before: i32, after: i32, level: i32) -> u32 {
    let part = if after == before {
        0
    } else {
        (level - before) * 100 / (after - before)
    };
    (i as u32 - 1) * 100 + part.clamp(0, 100) as u32
}

/// The mean of a sum of `n`, `None` of none.
fn mean_of(sum: u64, n: u32) -> Option<u32> {
    (n > 0).then(|| (sum / u64::from(n)) as u32)
}

/// Measures `samples`, of which there is one at least. `zero` is the
/// count that is 0 V.
pub(crate) fn measure(samples: &[u8], zero: i32) -> Measured {
    let mut measured = levels(samples, zero);
    edges(samples, &mut measured);
    measured
}

/// The levels alone.
fn levels(samples: &[u8], zero: i32) -> Measured {
    let n = samples.len().max(1) as u64;
    let mut min = u8::MAX;
    let mut max = u8::MIN;
    let mut sum = 0u64;
    let mut squares = 0u64;
    for &s in samples {
        min = min.min(s);
        max = max.max(s);
        sum += u64::from(s);
        let from_zero = i64::from(s) - i64::from(zero);
        squares += (from_zero * from_zero) as u64;
    }
    // In hundredths of a count, for the difference of two squares.
    let mean = (sum * 100 / n) as i64;
    let mean_square = squares * 10_000 / n;
    let dc = mean - i64::from(zero) * 100;
    Measured {
        min,
        max,
        mean: (mean / 10) as i32,
        rms: (mean_square.isqrt() / 10) as u32,
        ac_rms: (mean_square.saturating_sub((dc * dc) as u64).isqrt() / 10) as u32,
        clipped: min == u8::MIN || max == u8::MAX,
        edges: 0,
        period: None,
        duty: None,
        rise: None,
        fall: None,
    }
}

/// Adds to `measured`, which `levels` made of the same samples, what
/// their edges tell.
fn edges(samples: &[u8], measured: &mut Measured) {
    let (min, max) = (measured.min, measured.max);
    let span = u32::from(max.saturating_sub(min));
    if span < FLAT {
        return;
    }

    // In tenths of a count.
    let (low, high) = (10 * i32::from(min), 10 * i32::from(max));
    let middle = (low + high) / 2;
    let hysteresis = (high - low) / 8;
    let (tenth, ninth) = (low + (high - low) / 10, high - (high - low) / 10);

    // Above the middle and the hysteresis, below them, or not known yet.
    let mut is_high: Option<bool> = None;
    // The last crossings of the middle, of 10 % upwards and of 90 %
    // downwards: where an edge began if it goes on to the other side.
    let mut through_middle = None;
    let mut from_low = None;
    let mut from_high = None;
    // An edge that is through the middle and not yet at its end: where
    // it began.
    let mut rising: Option<u32> = None;
    let mut falling: Option<u32> = None;
    let (mut first, mut last) = (0, 0);
    let mut edges = 0u32;
    // The time above the middle since the last rising edge, and of the
    // periods before it.
    let mut fell: Option<u32> = None;
    let mut above = 0u64;
    let (mut rise, mut rises) = (0u64, 0u32);
    let (mut fall, mut falls) = (0u64, 0u32);

    let mut before = 10 * i32::from(samples[0]);
    for (i, &s) in samples.iter().enumerate().skip(1) {
        let s = 10 * i32::from(s);
        let up = |level: i32| before < level && s >= level;
        let down = |level: i32| before > level && s <= level;
        if up(tenth) {
            from_low = Some(crossing(i, before, s, tenth));
        }
        if down(ninth) {
            from_high = Some(crossing(i, before, s, ninth));
        }
        if up(middle) && is_high != Some(true) || down(middle) && is_high != Some(false) {
            through_middle = Some(crossing(i, before, s, middle));
        }
        // The ends of the edges, which may be in the step that began
        // them.
        if up(ninth)
            && let Some(began) = rising.take()
        {
            rise += u64::from(crossing(i, before, s, ninth).saturating_sub(began));
            rises += 1;
        }
        if down(tenth)
            && let Some(began) = falling.take()
        {
            fall += u64::from(crossing(i, before, s, tenth).saturating_sub(began));
            falls += 1;
        }
        if s >= middle + hysteresis && is_high != Some(true) {
            // A rising edge, if the signal was seen below before.
            if is_high == Some(false)
                && let Some(at_middle) = through_middle
            {
                if edges == 0 {
                    first = at_middle;
                } else if let Some(fell) = fell.take() {
                    above += u64::from(fell.saturating_sub(last));
                }
                last = at_middle;
                edges += 1;
                rising = from_low.take();
                if up(ninth)
                    && let Some(began) = rising.take()
                {
                    rise += u64::from(crossing(i, before, s, ninth).saturating_sub(began));
                    rises += 1;
                }
            }
            is_high = Some(true);
            falling = None;
        } else if s <= middle - hysteresis && is_high != Some(false) {
            if is_high == Some(true)
                && let Some(at_middle) = through_middle
            {
                if edges > 0 {
                    fell = Some(at_middle);
                }
                falling = from_high.take();
                if down(tenth)
                    && let Some(began) = falling.take()
                {
                    fall += u64::from(crossing(i, before, s, tenth).saturating_sub(began));
                    falls += 1;
                }
            }
            is_high = Some(false);
            rising = None;
        }
        before = s;
    }

    measured.edges = edges.min(u32::from(u16::MAX)) as u16;
    if edges >= 2 && last > first {
        measured.period = Some((last - first) / (edges - 1));
        measured.duty = Some((above * 1000 / u64::from(last - first)).min(1000) as u16);
    }
    measured.rise = mean_of(rise, rises);
    measured.fall = mean_of(fall, falls);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(samples: &[u8], zero: i32) -> Measured {
        measure(samples, zero)
    }

    #[test]
    fn square() {
        // 100 samples a period, 25 of them high, between 28 and 128.
        let samples: Vec<u8> = (0..1000)
            .map(|i| if (i + 10) % 100 < 25 { 128 } else { 28 })
            .collect();
        let m = of(&samples, 28);
        assert_eq!((m.min, m.max), (28, 128));
        assert_eq!(m.mean, 530);
        assert_eq!(m.edges, 10);
        assert_eq!(m.period, Some(10_000));
        assert_eq!(m.duty, Some(250));
        // A step between two samples: 80 % of one sample.
        assert_eq!(m.rise, Some(80));
        assert_eq!(m.fall, Some(80));
        // The root of a quarter of 100 squared.
        assert_eq!(m.rms, 500);
        assert!(!m.clipped);
    }

    #[test]
    fn slow_edges() {
        // A trapezoid: 20 samples up, 30 high, 20 down, 30 low.
        let wave = |i: usize| -> u8 {
            match i % 100 {
                p @ 0..20 => 50 + 5 * p as u8,
                20..50 => 150,
                p @ 50..70 => 150 - 5 * (p as u8 - 50),
                _ => 50,
            }
        };
        let samples: Vec<u8> = (0..950).map(wave).collect();
        let m = of(&samples, 50);
        assert_eq!(m.period, Some(10_000));
        assert_eq!(m.rise, Some(1600));
        assert_eq!(m.fall, Some(1600));
        // Above the middle from sample 10 to sample 60.
        assert_eq!(m.duty, Some(500));
    }

    #[test]
    fn sine() {
        let samples: Vec<u8> = (0..3072)
            .map(|i| {
                let phase = i as f64 * core::f64::consts::TAU / 123.4;
                (128.0 + 100.0 * phase.sin()).round() as u8
            })
            .collect();
        let m = of(&samples, 128);
        let period = m.period.unwrap();
        assert!((12_330..=12_350).contains(&period), "{period}");
        let duty = m.duty.unwrap();
        assert!((495..=505).contains(&duty), "{duty}");
        // 100 / sqrt(2), in tenths.
        assert!((700..=714).contains(&m.rms), "{}", m.rms);
        assert!((700..=714).contains(&m.ac_rms), "{}", m.ac_rms);
        // 10 % to 90 % of a sine is 29.5 % of its period.
        let rise = m.rise.unwrap();
        assert!((3_550..=3_750).contains(&rise), "{rise}");
        let fall = m.fall.unwrap();
        assert!((3_550..=3_750).contains(&fall), "{fall}");
    }

    #[test]
    fn noise_at_the_middle() {
        // A slow ramp up with a zigzag of 6 counts on it, as the two
        // halves of the ADC make: one edge, not many.
        let samples: Vec<u8> = (0..240)
            .map(|i| {
                let ramp = match i % 200 {
                    p @ 0..100 => 40 + p,
                    _ => 40,
                };
                (ramp + if i % 2 == 0 { 3 } else { 0 }) as u8
            })
            .collect();
        let m = of(&samples, 40);
        assert_eq!(m.edges, 1);
        assert_eq!(m.period, None);
    }

    #[test]
    fn flat_and_clipped() {
        let m = of(&[100, 101, 99, 100, 102, 100], 90);
        assert_eq!((m.edges, m.period, m.rise), (0, None, None));
        assert_eq!(m.rms, 103);
        let m = of(&[0, 255, 0, 255], 0);
        assert!(m.clipped);
        // A DC level has no AC part.
        let m = of(&[150; 16], 100);
        assert_eq!((m.rms, m.ac_rms, m.mean), (500, 0, 1500));
    }

    #[test]
    fn part_of_a_capture() {
        let samples: Vec<u8> = (0..300)
            .map(|i| if i % 50 < 25 { 200 } else { 20 })
            .collect();
        let m = measure(&samples[60..260], 20);
        assert_eq!(m.period, Some(5_000));
        assert_eq!(m.edges, 4);
    }
}
