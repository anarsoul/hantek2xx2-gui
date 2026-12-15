//! Fewer points than a capture has, for `WAV:POIN` and `WAV:ENV?`, by
//! the rules of OpenOSC: the points asked for are put into buckets of
//! the same number of samples each, the least number that makes no more
//! buckets than were asked for, and a bucket is sent as its first
//! sample, as its least and its greatest, or as these two and its mean.
//! The last bucket may have fewer samples than the others.
//!
//! This is `src/reduce.rs` of the firmware.

use std::ops::Range;

/// What is sent of a bucket.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Its first sample.
    Stride,
    /// Its least and its greatest sample.
    Peak,
    /// The same and its mean: 256 times the distance from 128, with the
    /// sign, the low byte first.
    Mean,
}

impl Mode {
    /// As `WAV:POIN:MODE?` answers it.
    pub const fn name(self) -> &'static str {
        match self {
            Mode::Stride => "STR",
            Mode::Peak => "PEAK",
            Mode::Mean => "MEAN",
        }
    }

    /// The type in the preamble, the second field.
    pub const fn kind(self) -> u8 {
        match self {
            Mode::Stride => 0,
            Mode::Peak => 1,
            Mode::Mean => 2,
        }
    }

    /// The bytes of a bucket.
    pub const fn bytes(self) -> usize {
        match self {
            Mode::Stride => 1,
            Mode::Peak => 2,
            Mode::Mean => 4,
        }
    }
}

/// How the samples `range` are sent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reduction {
    pub range: Range<usize>,
    /// The samples of a bucket.
    pub stride: usize,
    pub mode: Mode,
}

impl Reduction {
    /// Every sample of `range` as it is.
    pub fn none(range: Range<usize>) -> Self {
        Self {
            range,
            stride: 1,
            mode: Mode::Stride,
        }
    }

    /// `points` buckets of `range` at the most. With 0 every sample is
    /// sent as it is, whatever the mode.
    pub fn new(range: Range<usize>, points: usize, mode: Mode) -> Self {
        if points == 0 {
            return Self::none(range);
        }
        let stride = range.len().div_ceil(points).max(1);
        Self {
            range,
            stride,
            mode,
        }
    }

    /// The number of buckets.
    pub fn count(&self) -> usize {
        self.range.len().div_ceil(self.stride)
    }

    /// The number of bytes of them all.
    pub fn bytes(&self) -> usize {
        self.count() * self.mode.bytes()
    }

    /// The samples are sent as they are.
    pub fn is_none(&self) -> bool {
        self.stride == 1 && self.mode == Mode::Stride
    }

    /// Writes the buckets from the one numbered `from` on into `out`, as
    /// many as there are and fit. How many bytes these are.
    pub fn fill(&self, samples: &[u8], from: usize, out: &mut [u8]) -> usize {
        let size = self.mode.bytes();
        let samples = &samples[self.range.clone()];
        let mut written = 0;
        let buckets = samples.chunks(self.stride).skip(from);
        for (bucket, out) in buckets.zip(out.chunks_exact_mut(size)) {
            if self.mode == Mode::Stride {
                out[0] = bucket[0];
            } else {
                let (mut min, mut max, mut sum) = (u8::MAX, u8::MIN, 0i32);
                for &s in bucket {
                    min = min.min(s);
                    max = max.max(s);
                    sum += i32::from(s) - 128;
                }
                out[0] = min;
                out[1] = max;
                if self.mode == Mode::Mean {
                    // Towards 0, as OpenOSC has it.
                    let mean = (sum * 256 / bucket.len() as i32) as i16;
                    out[2..4].copy_from_slice(&mean.to_le_bytes());
                }
            }
            written += size;
        }
        written
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of it, `room` bytes at a time.
    fn all(reduction: &Reduction, samples: &[u8], room: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut out = vec![0; room];
        loop {
            let from = bytes.len() / reduction.mode.bytes();
            let n = reduction.fill(samples, from, &mut out);
            if n == 0 {
                return bytes;
            }
            bytes.extend_from_slice(&out[..n]);
        }
    }

    #[test]
    fn no_points_is_every_sample() {
        for mode in [Mode::Stride, Mode::Peak, Mode::Mean] {
            let r = Reduction::new(2..7, 0, mode);
            assert!(r.is_none());
            assert_eq!((r.count(), r.bytes(), r.mode.kind()), (5, 5, 0));
            assert_eq!(all(&r, &[9, 9, 1, 2, 3, 4, 5, 9], 4), [1, 2, 3, 4, 5]);
        }
    }

    #[test]
    fn never_more_points_than_asked_for() {
        for len in 1..=3072 {
            for points in [100, 101, 320, 400, 1500, 3071, 3072, 524_288] {
                let r = Reduction::new(0..len, points, Mode::Peak);
                assert!(r.count() <= points && r.count() >= 1);
                // No smaller bucket would do.
                assert!(r.stride == 1 || len.div_ceil(r.stride - 1) > points);
                assert!((r.count() - 1) * r.stride < len);
            }
        }
        let r = Reduction::new(0..3072, 1500, Mode::Peak);
        assert_eq!((r.stride, r.count(), r.bytes()), (3, 1024, 2048));
    }

    #[test]
    fn every_nth_sample() {
        let samples: Vec<u8> = (0..10).collect();
        let r = Reduction::new(1..10, 4, Mode::Stride);
        assert_eq!((r.stride, r.count()), (3, 3));
        assert_eq!(all(&r, &samples, 64), [1, 4, 7]);
        assert_eq!(all(&r, &samples, 2), [1, 4, 7]);
    }

    #[test]
    fn pairs_keep_a_narrow_pulse() {
        let mut samples = [100; 12];
        samples[7] = 200;
        samples[11] = 3;
        let r = Reduction::new(0..12, 3, Mode::Peak);
        assert_eq!(all(&r, &samples, 5), [100, 100, 100, 200, 3, 100]);
        // One sample a bucket is still a pair.
        let r = Reduction::new(6..8, 100, Mode::Peak);
        assert!(!r.is_none());
        assert_eq!(all(&r, &samples, 64), [100, 100, 200, 200]);
    }

    #[test]
    fn the_mean_has_a_sign_and_goes_towards_zero() {
        let r = Reduction::new(0..5, 2, Mode::Mean);
        // -1, -1 and 0 from 128, then 127 and -128.
        let bytes = all(&r, &[127, 127, 128, 255, 0], 7);
        let mean = |i: usize| i16::from_le_bytes([bytes[4 * i + 2], bytes[4 * i + 3]]);
        assert_eq!((bytes[0], bytes[1], mean(0)), (127, 128, -170));
        assert_eq!((bytes[4], bytes[5], mean(1)), (0, 255, -128));
        // The ends of the range fit.
        for (s, expected) in [(0, -32768), (255, 32512)] {
            let r = Reduction::new(0..3072, 1, Mode::Mean);
            let bytes = all(&r, &[s; 3072], 4);
            assert_eq!(i16::from_le_bytes([bytes[2], bytes[3]]), expected);
        }
    }
}
