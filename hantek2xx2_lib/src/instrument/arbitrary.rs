//! The arbitrary waveforms of the generator as the device plays them: a
//! period of 512 samples, from a table. For a picture of the output: the
//! device has no query for the samples it plays, only for the tables,
//! and for the built-in shape of a slot as a table of 512 codes
//! ([`super::Instrument::arbitrary_slot`]).

use std::ops::RangeInclusive;

/// How many samples the device plays a period.
pub const SAMPLES: usize = 512;
/// How many slots there are, numbered 1 to 4: `ARB1` to `ARB4`.
pub const SLOTS: usize = 4;
/// The highest code of a table: the offset plus half the amplitude. 0 is
/// the offset less half the amplitude.
pub const CODE_MAX: u16 = 4095;
/// How many codes a table has.
pub const POINTS: RangeInclusive<usize> = 2..=1024;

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

#[cfg(test)]
mod tests {
    use super::*;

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
