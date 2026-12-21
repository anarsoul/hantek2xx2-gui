//! A capture as `WAV:FRAM?` sends it: all channels that are on, of one
//! capture, each with its preamble.
//!
//! The bytes of the block are a line with the number of the capture and
//! the number of channels, a line `CHAN<n>,<preamble>` for each channel,
//! and then the points of the channels, one after the other. The form is
//! that of OpenOSC, which the firmware took. hantek2xx2-fw has three
//! fields more in the first line, as OpenOSC Panel asks: the points that
//! the capture has so far, their interval and those of a whole capture.
//! With `WAV:STAR 1`, `WAV:STOP 3072` and `WAV:POIN 0`, as
//! [`crate::instrument::Instrument`] sets them, the preambles tell the
//! same, so they are not read.

use std::fmt;

/// What turns the points of a channel into volts and seconds: the fields
/// of `WAV:PRE?` that tell something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preamble {
    pub points: usize,
    /// The time between two points, in s.
    pub x_increment: f64,
    /// The time of the first point, in s from the trigger. The device
    /// has 0 here for a capture that was taken without a trigger:
    /// [`crate::instrument::Instrument::frame`] places such a one.
    pub x_origin: f64,
    /// The volts of a count.
    pub y_increment: f64,
    /// Where 0 V is, in counts from `y_reference`.
    pub y_origin: f64,
    pub y_reference: f64,
}

impl Preamble {
    /// From the ten fields as the device writes them.
    pub fn parse(text: &str) -> Option<Self> {
        let mut fields = [0.0f64; 10];
        let mut given = text.split(',');
        for field in &mut fields {
            *field = given.next()?.trim().parse().ok()?;
        }
        if given.next().is_some() || fields[2] < 0.0 || fields[2].fract() != 0.0 {
            return None;
        }
        Some(Self {
            points: fields[2] as usize,
            x_increment: fields[4],
            x_origin: fields[5],
            y_increment: fields[7],
            y_origin: fields[8],
            y_reference: fields[9],
        })
    }

    /// The voltage of a point, at the tip of the probe.
    pub fn volts(&self, point: u8) -> f64 {
        (f64::from(point) - self.y_origin - self.y_reference) * self.y_increment
    }

    /// The time of the point `index`, in s from the trigger.
    pub fn seconds(&self, index: usize) -> f64 {
        self.x_origin + index as f64 * self.x_increment
    }
}

/// A channel of a frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameChannel {
    /// 1 or 2.
    pub channel: u8,
    pub preamble: Preamble,
    /// The samples, or, where `highs` is not empty, the lowest sample of
    /// each of the stretches that the points are then.
    pub points: Vec<u8>,
    /// The highest sample of each stretch, as many as there are points:
    /// OpenOSC sends more samples than were asked for so, and so does
    /// `WAV:POIN` with its modes `PEAK` and `MEAN`, whose mean is not
    /// kept. Empty if the points are the samples.
    pub highs: Vec<u8>,
    /// The time between two samples as they were captured, in s: less than
    /// `x_increment` where a point is a stretch of them.
    pub sample_interval: f64,
}

/// One capture.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// The number of the capture. It wraps around: another number is
    /// another capture, and no more can be told from it.
    pub sequence: u32,
    /// The channels that were on, CH1 first.
    pub channels: Vec<FrameChannel>,
}

/// Why the bytes of a block are no frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameError(&'static str);

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the frame of the capture is not valid: {}", self.0)
    }
}

impl std::error::Error for FrameError {}

impl Frame {
    /// From the bytes of the block that `WAV:FRAM?` answers.
    pub fn parse(bytes: &[u8]) -> Result<Self, FrameError> {
        // The lines are split off at their ends, not by a length: a
        // preamble is as long as its numbers are.
        fn line<'a>(rest: &mut &'a [u8]) -> Result<&'a str, FrameError> {
            let end = rest
                .iter()
                .position(|&b| b == b'\n')
                .ok_or(FrameError("a line has no end"))?;
            let (line, after) = rest.split_at(end);
            *rest = &after[1..];
            std::str::from_utf8(line).map_err(|_| FrameError("a line is not text"))
        }

        let mut rest = bytes;
        let head = line(&mut rest)?;
        // Fields after the two known here may follow.
        let mut head = head.split(',');
        let sequence = head.next().unwrap_or_default();
        let count = head
            .next()
            .ok_or(FrameError("the first line has no channel count"))?;
        let sequence = sequence
            .trim()
            .parse()
            .map_err(|_| FrameError("the sequence number is not a number"))?;
        let count: usize = count
            .trim()
            .parse()
            .map_err(|_| FrameError("the channel count is not a number"))?;
        if !(1..=2).contains(&count) {
            return Err(FrameError("the channel count is not 1 or 2"));
        }
        let mut channels = Vec::with_capacity(count);
        let mut widths = Vec::with_capacity(count);
        for _ in 0..count {
            let (name, preamble) = line(&mut rest)?
                .split_once(',')
                .ok_or(FrameError("a channel has no preamble"))?;
            let channel = match name.trim() {
                "CHAN1" => 1,
                "CHAN2" => 2,
                _ => return Err(FrameError("the channel name is unknown")),
            };
            // The second field is the type: the bytes of a point. 1 is the
            // lowest and the highest sample of each stretch, 2 these and
            // their mean as a 16-bit number.
            let width = match preamble.split(',').nth(1).map(str::trim) {
                Some("0") => 1,
                Some("1") => 2,
                Some("2") => 4,
                _ => return Err(FrameError("the type of a channel is unknown")),
            };
            let preamble =
                Preamble::parse(preamble).ok_or(FrameError("a preamble is not valid"))?;
            channels.push(FrameChannel {
                channel,
                sample_interval: preamble.x_increment,
                preamble,
                points: Vec::new(),
                highs: Vec::new(),
            });
            widths.push(width);
        }
        let total: usize = channels
            .iter()
            .zip(&widths)
            .map(|(c, &width)| c.preamble.points * width)
            .sum();
        if rest.len() != total {
            return Err(FrameError(
                "the number of points does not match the preambles",
            ));
        }
        for (channel, width) in channels.iter_mut().zip(widths) {
            let (points, after) = rest.split_at(channel.preamble.points * width);
            if width == 1 {
                channel.points = points.to_vec();
            } else {
                channel.points = points.iter().step_by(width).copied().collect();
                channel.highs = points.iter().skip(1).step_by(width).copied().collect();
            }
            rest = after;
        }
        Ok(Self { sequence, channels })
    }

    /// The channel `channel`, 1 or 2, if it was on.
    pub fn channel(&self, channel: u8) -> Option<&FrameChannel> {
        self.channels.iter().find(|c| c.channel == channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_example_of_the_firmware() {
        let mut bytes = b"4711,2\n\
            CHAN1,0,0,4,1,1.0e-05,-1.536e-02,0,2.0e-02,0,128\n\
            CHAN2,0,0,4,1,1.0e-05,-1.536e-02,0,4.0e-02,-25,128\n"
            .to_vec();
        // A point may be the byte that ends a line.
        bytes.extend([128, 10, 228, 28, 103, 10, 10, 78]);
        let frame = Frame::parse(&bytes).unwrap();
        assert_eq!(frame.sequence, 4711);
        assert_eq!(frame.channels.len(), 2);
        let first = frame.channel(1).unwrap();
        assert_eq!(first.points, [128, 10, 228, 28]);
        assert_eq!(first.preamble.volts(228), 2.0);
        assert_eq!(first.preamble.seconds(0), -1.536e-2);
        let second = frame.channel(2).unwrap();
        assert_eq!(second.points, [103, 10, 10, 78]);
        assert_eq!(second.preamble.volts(103), 0.0);
        assert_eq!(second.preamble.volts(78), -1.0);
    }

    #[test]
    fn first_line_of_openosc_panel() {
        let mut bytes = b"4711,2,3072,1.0e-05,3072\n\
            CHAN1,0,0,2,1,1.0e-05,-1.536e-02,0,2.0e-02,0,128\n\
            CHAN2,0,0,2,1,1.0e-05,-1.536e-02,0,4.0e-02,-25,128\n"
            .to_vec();
        bytes.extend([1, 2, 3, 4]);
        let frame = Frame::parse(&bytes).unwrap();
        assert_eq!(frame.sequence, 4711);
        assert_eq!(frame.channel(1).unwrap().points, [1, 2]);
        assert_eq!(frame.channel(2).unwrap().points, [3, 4]);
        // Fields that later versions may add are left alone.
        let more = b"8,1,1,1e-5,3072,x,y\nCHAN1,0,0,1,1,1e-5,0,0,1,0,128\na";
        assert_eq!(Frame::parse(more).unwrap().sequence, 8);
    }

    #[test]
    fn lowest_and_highest_of_stretches() {
        let frame = Frame::parse(
            b"7,2\nCHAN1,0,1,2,1,1e-5,0,0,1,0,128\nCHAN2,0,0,3,1,1e-5,0,0,1,0,128\n\x01\x09\x02\x08abc",
        )
        .unwrap();
        assert_eq!(frame.channels[0].points, [1, 2]);
        assert_eq!(frame.channels[0].highs, [9, 8]);
        assert_eq!(frame.channels[1].points, *b"abc");
        assert!(frame.channels[1].highs.is_empty());
    }

    #[test]
    fn lowest_highest_and_mean() {
        // The mean, 0x0100 and 0xff00, is left out.
        let frame =
            Frame::parse(b"7,1\nCHAN1,0,2,2,1,1e-5,0,0,1,0,128\n\x01\x09\x00\x01\x02\x08\x00\xff")
                .unwrap();
        assert_eq!(frame.channels[0].points, [1, 2]);
        assert_eq!(frame.channels[0].highs, [9, 8]);
    }

    #[test]
    fn refuses_what_is_no_frame() {
        let one = "CHAN2,0,0,2,1,1.0e-05,0,0,2.0e-02,0,128\n";
        assert!(Frame::parse(format!("7,1\n{one}ab").as_bytes()).is_ok());
        for bad in [
            "".to_string(),
            "7,1".to_string(),
            format!("7,1\n{one}a"),
            format!("7,1\n{one}abc"),
            format!("7,2\n{one}ab"),
            format!("7,3\n{one}ab"),
            format!("x,1\n{one}ab"),
            format!("7\n{one}ab"),
            format!("7,x,3072,1e-5,3072\n{one}ab"),
            "7,1\nCHAN3,0,0,2,1,1.0e-05,0,0,2.0e-02,0,128\nab".to_string(),
            "7,1\nCHAN1,0,0,2,1,1.0e-05,0,0,2.0e-02,0\nab".to_string(),
            "7,1\nCHAN1,0,0,NAN,1,1.0e-05,0,0,2.0e-02,0,128\nab".to_string(),
            "7,1\nCHAN1,0,3,2,1,1.0e-05,0,0,2.0e-02,0,128\nab".to_string(),
            "7,1\nCHAN1,0,2,2,1,1.0e-05,0,0,2.0e-02,0,128\nabcd".to_string(),
        ] {
            assert!(Frame::parse(bad.as_bytes()).is_err(), "{bad:?}");
        }
    }
}
