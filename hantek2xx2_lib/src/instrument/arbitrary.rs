//! The arbitrary waveforms of the generator as the device plays them: a
//! period of 512 samples, from a loaded table or from the built-in shape
//! of a slot. For a picture of the output: the device has no query for
//! the samples it plays.

use std::f64::consts::TAU;
use std::ops::RangeInclusive;

/// How many samples the device plays a period.
pub const SAMPLES: usize = 512;
/// How many slots there are, numbered 1 to 4: `ARB1` to `ARB4`.
pub const SLOTS: usize = 4;
/// The highest code of a table: the offset plus the amplitude. 0 is the
/// offset less the amplitude.
pub const CODE_MAX: u16 = 4095;
/// How many codes a table has.
pub const POINTS: RangeInclusive<usize> = 2..=1024;

/// The highest sample of the device; the lowest is the same below zero.
const PEAK: i32 = 32767;

/// The period of a table as the device plays it, `SAMPLES` levels from
/// -1 (code 0) to 1 (`CODE_MAX`): each code is held for
/// `SAMPLES / codes.len()` samples, so of 1024 codes every other one is
/// played. Empty without codes.
pub fn table_shape(codes: &[u16]) -> Vec<f64> {
    if codes.is_empty() {
        return Vec::new();
    }
    (0..SAMPLES)
        .map(|i| {
            let code = codes[i * codes.len() / SAMPLES].min(CODE_MAX);
            2.0 * f64::from(code) / f64::from(CODE_MAX) - 1.0
        })
        .collect()
}

/// The built-in shape of a slot, 1 to 4, that it plays while it holds no
/// saved table, as `SAMPLES` levels from -1 to 1. These are the shapes
/// that the stock firmware had in the slots from the factory, which
/// hantek2xx2-fw makes by formula (`awg::slot_sample`), here within 2 of
/// its 65535 steps:
/// 1. Eight steps up, of 64 samples each.
/// 2. The same down.
/// 3. Ten periods of a sine that starts at -45° and decays to `exp(-3)`
///    of its height over the period.
/// 4. Eight pulses of 16 samples, one every 32 from sample 128, up to the
///    highest and down again; the lowest between them.
pub fn builtin_shape(slot: usize) -> Option<Vec<f64>> {
    if !(1..=SLOTS).contains(&slot) {
        return None;
    }
    Some(
        (0..SAMPLES)
            .map(|i| f64::from(builtin_sample(slot, i)) / f64::from(PEAK))
            .collect(),
    )
}

/// The levels of the pulses of slot 4, 0.32, 0.60, 0.847 and 1 of the
/// span from the lowest, and the same again down.
const PULSES: [i32; 8] = [-11796, 6553, 22740, 32767, 32767, 22740, 6553, -11796];

/// The sample `i` of slot `slot`, from -32767 to 32767.
fn builtin_sample(slot: usize, i: usize) -> i32 {
    // The device does it in whole numbers, and steps by 9362.
    let steps = -PEAK + (2 * PEAK / 7) * (i / 64) as i32;
    match slot {
        1 => steps,
        2 => -steps,
        3 => {
            // Its sine is a table cut to whole numbers.
            let phase = (10 * i + SAMPLES - SAMPLES / 8) % SAMPLES;
            let sine = (f64::from(PEAK) * (TAU * phase as f64 / SAMPLES as f64).sin()).trunc();
            let decay = (-3.0 * i as f64 / SAMPLES as f64).exp();
            (decay * sine).trunc() as i32
        }
        _ => match i.checked_sub(128) {
            Some(at) if at / 32 < PULSES.len() && at % 32 < 16 => PULSES[at / 32],
            _ => -PEAK,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Samples that the firmware's test of `awg::slot_sample` has: those
    /// of the stock firmware's slots.
    #[test]
    fn builtin() {
        let samples: [&[(usize, i32)]; 4] = [
            &[
                (0, -32767),
                (63, -32767),
                (64, -23405),
                (200, -4681),
                (383, 14043),
                (511, 32767),
            ],
            &[
                (0, 32767),
                (63, 32767),
                (64, 23405),
                (200, 4681),
                (383, -14043),
                (511, -32767),
            ],
            &[
                (0, -23169),
                (7, 2313),
                (13, 21990),
                (100, -16084),
                (250, -7563),
                (511, -1293),
            ],
            &[
                (0, -32767),
                (127, -32767),
                (128, -11796),
                (143, -11796),
                (144, -32767),
                (160, 6553),
                (239, 32767),
                (240, -32767),
                (256, 32767),
                (383, -32767),
            ],
        ];
        for (slot, samples) in (1..).zip(samples) {
            let shape = builtin_shape(slot).unwrap();
            assert_eq!(shape.len(), SAMPLES);
            for &(i, sample) in samples {
                let made = builtin_sample(slot, i);
                let within = if slot == 3 { 2 } else { 0 };
                assert!(
                    (made - sample).abs() <= within,
                    "slot {slot}, sample {i}: {made}, not {sample}"
                );
            }
            assert!(shape.iter().all(|level| (-1.0..=1.0).contains(level)));
        }
        assert!(builtin_shape(0).is_none());
        assert!(builtin_shape(5).is_none());
    }

    #[test]
    fn table() {
        assert!(table_shape(&[]).is_empty());
        let shape = table_shape(&[0, CODE_MAX]);
        assert_eq!(shape.len(), SAMPLES);
        assert_eq!((shape[0], shape[255]), (-1.0, -1.0));
        assert_eq!((shape[256], shape[511]), (1.0, 1.0));
        // Of 1024 codes, every other one.
        let codes: Vec<u16> = (0..1024)
            .map(|i| if i % 2 == 0 { 0 } else { CODE_MAX })
            .collect();
        assert!(table_shape(&codes).iter().all(|&level| level == -1.0));
        assert_eq!(table_shape(&[2048, 2048])[0], 2.0 * 2048.0 / 4095.0 - 1.0);
    }
}
