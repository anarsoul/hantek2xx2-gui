//! The oscilloscope screen: decoding of captured data and painting.

use std::borrow::Cow;

use eframe::egui::{
    self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2,
    vec2,
};

use crate::histogram::{self, Histogram};
use crate::settings::{Settings, V_DIVS};
use hantek2xx2_lib::scpi::{Frame, FrameChannel};

/// Sample value at the vertical centre of the screen.
const ZERO_LEVEL: f32 = 128.0;

pub const CHANNEL_COLORS: [Color32; 2] = [
    Color32::from_rgb(0xf5, 0xd5, 0x47),
    Color32::from_rgb(0x4f, 0xc3, 0xf7),
];

const BACKGROUND: Color32 = Color32::from_rgb(0x0b, 0x0f, 0x12);
const GRID: Color32 = Color32::from_rgb(0x2a, 0x33, 0x3a);
const AXIS: Color32 = Color32::from_rgb(0x55, 0x63, 0x6e);
const TEXT: Color32 = Color32::from_rgb(0xc8, 0xd0, 0xd6);
pub const CURSOR_COLOR: Color32 = Color32::from_rgb(0xe8, 0x8a, 0xd8);
pub const MATH_COLOR: Color32 = Color32::from_rgb(0xff, 0x8a, 0x65);

/// The channel number of the trace that is computed from the channels.
pub const MATH_CHANNEL: usize = 3;

#[derive(Clone)]
pub struct Trace {
    /// 1-based channel number.
    pub channel: usize,
    /// The samples on the screen, in divisions from its vertical centre.
    pub divs: Vec<f32>,
    /// Samples per horizontal division.
    pub per_div: f32,
    /// Where the first sample is, in divisions from the left edge of the
    /// screen. Not on it if the edge is between two samples: a little to the
    /// left then.
    pub start_div: f32,
    /// The curve through the samples, `curve_step` points from one sample
    /// to the next, the first one on the first sample. Empty if the samples
    /// are close enough to do without.
    pub curve: Vec<f32>,
    pub curve_step: usize,
    /// All the samples of the capture, those beyond the screen included.
    pub whole: Vec<f32>,
    /// Which of `whole` is the first of `divs`.
    pub first: usize,
    /// Some of the samples on the screen are at the end of what the device
    /// captures, 0 or 255: the signal may go further, and its levels are
    /// more than they seem.
    pub clipped: bool,
    /// The samples are not those of the capture, but the lowest and the
    /// highest of each stretch of them, two for each.
    pub peaks: Option<Peaks>,
}

/// What a trace has beside the lowest and the highest samples of stretches.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Peaks {
    /// The samples of the capture to a division.
    pub per_div: f32,
    /// The signal goes up and down within the stretches: the trace is a
    /// band, of which nothing can be told but how high it is.
    pub band: bool,
}

/// The trace is a band if the stretches are as high as this in the mean, in
/// divisions and as a part of all that the trace spans: some ten of them to
/// a period. Less in divisions is noise.
const BAND_DIVS: f32 = 0.25;
const BAND_PART: f32 = 0.2;

/// Samples this many per division or more need no curve between them.
const DENSE_PER_DIV: f32 = 100.0;

/// How many samples on each side of a point of the curve take part in it.
const KERNEL_REACH: isize = 8;

/// sin(pi x) / (pi x)
fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let x = x * std::f32::consts::PI;
        x.sin() / x
    }
}

/// The signal between the samples `first` to `first + count - 1`, with
/// `step` points from one sample to the next.
///
/// A signal that has nothing at half the sample rate and above is the sum of
/// a sin(x)/x around each of its samples. That reaches endlessly far, so it
/// is cut off, softly, after `KERNEL_REACH` samples: the Lanczos kernel. The
/// samples before `first` and after the last take part, as far as there are
/// any.
fn interpolate(samples: &[f32], first: usize, count: usize, step: usize) -> Vec<f32> {
    if count == 0 || step == 0 || first + count > samples.len() {
        return Vec::new();
    }
    let last = samples.len() as isize - 1;
    // The weights are the same for every point at the same place between
    // two samples: they are made once for each such place, not for each
    // point, which is two sines for every sample that takes part in it.
    const TAPS: usize = 2 * KERNEL_REACH as usize;
    let kernels: Vec<[f32; TAPS]> = (1..step)
        .map(|place| {
            let fraction = place as f32 / step as f32;
            let mut kernel = [0.0; TAPS];
            for (weight, tap) in kernel.iter_mut().zip((1 - KERNEL_REACH)..=KERNEL_REACH) {
                let distance = fraction - tap as f32;
                *weight = sinc(distance) * sinc(distance / KERNEL_REACH as f32);
            }
            // The cut off kernel does not quite add up to one.
            let sum: f32 = kernel.iter().sum();
            kernel.map(|weight| weight / sum)
        })
        .collect();
    let reach = KERNEL_REACH as usize;
    (0..(count - 1) * step + 1)
        .map(|point| {
            let base = first + point / step;
            if point % step == 0 {
                return samples[base];
            }
            let kernel = &kernels[point % step - 1];
            if base + 1 >= reach && base + reach < samples.len() {
                let taps = &samples[base + 1 - reach..=base + reach];
                return taps.iter().zip(kernel).map(|(s, w)| s * w).sum();
            }
            // Near an end of the samples: the one at the end stands for
            // those there are none of beyond it.
            kernel
                .iter()
                .zip((1 - KERNEL_REACH)..=KERNEL_REACH)
                .map(|(weight, tap)| {
                    samples[(base as isize + tap).clamp(0, last) as usize] * weight
                })
                .sum()
        })
        .collect()
}

impl Trace {
    pub fn min_max_mean(&self) -> Option<(f32, f32, f32)> {
        if self.divs.is_empty() {
            return None;
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        let mut sum = 0.0;
        for &v in &self.divs {
            min = min.min(v);
            max = max.max(v);
            sum += v;
        }
        Some((min, max, sum / self.divs.len() as f32))
    }

    /// Where `values` are on the screen if there are `per_div` of them to
    /// the division, the first one on the first sample: in divisions, from
    /// the left edge and from the vertical centre.
    fn placed<'a>(&self, values: &'a [f32], per_div: f32) -> impl Iterator<Item = [f32; 2]> + 'a {
        let start_div = self.start_div;
        values
            .iter()
            .enumerate()
            .map(move |(i, &div)| [start_div + i as f32 / per_div, div])
    }

    /// Whether the signal is too fast for what there is of the capture: see
    /// [`Peaks::band`].
    pub fn is_band(&self) -> bool {
        self.peaks.is_some_and(|peaks| peaks.band)
    }

    /// What a spectrum is made of: all the samples, evenly apart, and how
    /// many there are to a division. Of stretches it is the middle between
    /// the lowest and the highest: one after the other they are not where
    /// the signal was at even times, and that has lines of its own.
    pub fn even(&self) -> (Cow<'_, [f32]>, f32) {
        if self.peaks.is_none() {
            return (Cow::Borrowed(&self.whole), self.per_div);
        }
        let (pairs, _) = self.whole.as_chunks::<2>();
        let middles = pairs.iter().map(|[a, b]| (a + b) / 2.0).collect();
        (Cow::Owned(middles), self.per_div / 2.0)
    }

    /// The samples of the capture to a division, which may be more than the
    /// trace has.
    pub fn captured_per_div(&self) -> f32 {
        self.peaks.map_or(self.per_div, |peaks| peaks.per_div)
    }

    /// This trace with a value at each time that `other`, of the same
    /// capture, has a sample at, for what takes the two together sample by
    /// sample. The channels need not be sampled at the same time: a Hantek
    /// takes channel 2 half a clock of its ADC before channel 1, and the x
    /// origins tell. Between two samples it is the straight line. The trace
    /// itself if there is nothing to move.
    pub fn at_times_of(&self, other: &Trace) -> Cow<'_, Trace> {
        // How many samples later than its own the times of `other` are.
        let later = (other.start_div - self.start_div) * self.per_div + self.first as f32
            - other.first as f32;
        if later.abs() < 1e-3
            || !later.is_finite()
            || self.per_div != other.per_div
            || self.whole.len() != other.whole.len()
            || self.peaks.is_some()
        {
            return Cow::Borrowed(self);
        }
        let (steps, part) = (later.floor() as isize, later - later.floor());
        let last = self.whole.len() as isize - 1;
        let sample = |at: isize| self.whole[at.clamp(0, last) as usize];
        let whole: Vec<f32> = (0..=last)
            .map(|at| {
                let (before, after) = (sample(at + steps), sample(at + steps + 1));
                before + (after - before) * part
            })
            .collect();
        let shown = other.first..other.first + other.divs.len();
        Cow::Owned(Trace {
            channel: self.channel,
            divs: whole[shown].to_vec(),
            per_div: self.per_div,
            start_div: other.start_div,
            curve: interpolate(&whole, other.first, other.divs.len(), other.curve_step),
            curve_step: other.curve_step,
            whole,
            first: other.first,
            clipped: self.clipped,
            peaks: None,
        })
    }

    /// Where the samples are on the screen.
    pub fn samples(&self) -> impl Iterator<Item = [f32; 2]> + '_ {
        self.placed(&self.divs, self.per_div)
    }

    /// Halfway between the least and the most of the samples on the
    /// screen: where a trigger level is passed by all there is of the
    /// signal.
    pub fn middle(&self) -> Option<f32> {
        let least = self.divs.iter().copied().reduce(f32::min)?;
        let most = self.divs.iter().copied().reduce(f32::max)?;
        Some((least + most) / 2.0)
    }

    /// The line that is drawn for the trace: with `smooth` the curve
    /// through the samples if there is one, straight from sample to sample
    /// otherwise.
    pub fn line(&self, smooth: bool) -> impl Iterator<Item = [f32; 2]> + '_ {
        if smooth && !self.curve.is_empty() {
            self.placed(&self.curve, self.per_div * self.curve_step as f32)
        } else {
            self.placed(&self.divs, self.per_div)
        }
    }
}

/// The lowest and the highest sample of each stretch as one row, two to a
/// stretch, in the order the signal has passed them: the highest first
/// where it falls.
fn in_order(lows: &[u8], highs: &[u8]) -> Vec<u8> {
    let count = lows.len().min(highs.len());
    let middle = |at: usize| i32::from(lows[at]) + i32::from(highs[at]);
    (0..count)
        .flat_map(|at| {
            let rises = middle((at + 1).min(count - 1)) >= middle(at.saturating_sub(1));
            if rises {
                [lows[at], highs[at]]
            } else {
                [highs[at], lows[at]]
            }
        })
        .collect()
}

/// Whether these, two to a stretch, are a band: see [`Peaks::band`].
fn is_band(divs: &[f32]) -> bool {
    let (pairs, _) = divs.as_chunks::<2>();
    let least = divs.iter().copied().fold(f32::INFINITY, f32::min);
    let most = divs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = pairs.iter().map(|[a, b]| (a - b).abs()).sum();
    let mean = sum / pairs.len().max(1) as f32;
    mean > BAND_DIVS && mean > BAND_PART * (most - least)
}

/// The traces of a frame as the screen shows them with these settings.
pub fn decode(frame: &Frame, settings: &Settings) -> Vec<Trace> {
    let can = settings.can;
    let div_of = |channel: &FrameChannel, raw: u8| {
        let nominal = (raw as f32 - ZERO_LEVEL) / can.counts_per_division as f32;
        if !can.calibrated_counts {
            return nominal;
        }
        // By its volts: the counts to a division are not quite the same for
        // each channel and V/div.
        match settings
            .channels
            .get(usize::from(channel.channel).wrapping_sub(1))
        {
            Some(of) => (channel.preamble.volts(raw) / of.volts_per_div()) as f32 + of.offset_div,
            None => nominal,
        }
    };
    place(
        frame,
        settings.time_scale.secs_per_div(),
        settings.time_offset_div,
        settings.roll,
        settings.h_divs(),
        div_of,
    )
}

/// As [`decode`], of a Hantek.
#[cfg(test)]
pub fn decode_at(frame: &Frame, secs_per_div: f64, time_offset_div: f32, roll: bool) -> Vec<Trace> {
    let div_of = |_: &FrameChannel, raw: u8| (raw as f32 - ZERO_LEVEL) / 25.0;
    place(frame, secs_per_div, time_offset_div, roll, 12.0, div_of)
}

/// The traces of a frame, one for each of its channels, as a screen
/// `h_divs` wide shows them with `secs_per_div` and the trigger `time_offset_div`
/// divisions right of its centre, or in the roll mode, where the newest
/// sample is at the right edge.
///
/// A frame has more samples than the screen shows, and may have fewer:
/// what is beyond the screen is left out, but for its part in the curve
/// through the samples that are on it.
fn place(
    frame: &Frame,
    secs_per_div: f64,
    time_offset_div: f32,
    roll: bool,
    h_divs: f32,
    div_of: impl Fn(&FrameChannel, u8) -> f32,
) -> Vec<Trace> {
    frame
        .channels
        .iter()
        .filter(|channel| channel.preamble.x_increment > 0.0)
        .map(|channel| {
            let preamble = &channel.preamble;
            let stretches = !channel.highs.is_empty();
            let (points, increment, origin) = if stretches {
                // The two of a stretch at a quarter and at three quarters
                // of it.
                (
                    Cow::Owned(in_order(&channel.points, &channel.highs)),
                    preamble.x_increment / 2.0,
                    preamble.x_origin + preamble.x_increment / 4.0,
                )
            } else {
                (
                    Cow::Borrowed(&channel.points),
                    preamble.x_increment,
                    preamble.x_origin,
                )
            };
            // Of each value once: there are no more than 256.
            let levels: Vec<f32> = (0..=u8::MAX).map(|raw| div_of(channel, raw)).collect();
            let divs: Vec<f32> = points.iter().map(|&raw| levels[raw as usize]).collect();
            let per_div = (secs_per_div / increment) as f32;
            // The time at the left edge of the screen, from the trigger,
            // or in the roll mode from the sample that comes next.
            let left_secs = if roll {
                -f64::from(h_divs) * secs_per_div
            } else {
                -f64::from(h_divs / 2.0 + time_offset_div) * secs_per_div
            };
            // In samples, the edges of the screen need not be on one. But
            // one that is to be there is, whatever the division made of it.
            let edge = (left_secs - origin) / increment;
            let edge = if (edge - edge.round()).abs() < 1e-3 {
                edge.round()
            } else {
                edge
            } as f32;
            let left = edge.max(0.0);
            let right = edge + h_divs * per_div;
            let first = left.floor() as usize;
            let end = (right.ceil().max(0.0) as usize + 1).min(divs.len());
            let first = first.min(end);
            let clipped = points[first..end]
                .iter()
                .any(|&raw| raw == u8::MIN || raw == u8::MAX);
            let curve_step = if per_div < DENSE_PER_DIV {
                (DENSE_PER_DIV / per_div).ceil() as usize
            } else {
                0
            };
            Trace {
                channel: usize::from(channel.channel),
                curve: interpolate(&divs, first, end - first, curve_step),
                curve_step,
                divs: divs[first..end].to_vec(),
                per_div,
                start_div: (first as f32 - edge) / per_div,
                peaks: stretches.then(|| Peaks {
                    per_div: (secs_per_div / channel.sample_interval) as f32,
                    band: is_band(&divs[first..end]),
                }),
                whole: divs,
                first,
                clipped,
            }
        })
        .collect()
}

/// A frame for the tests: channels of `points`, `per_div` of them to a
/// division at 1 s/div, their middle at the trigger.
#[cfg(test)]
pub fn test_frame(channels: &[(u8, Vec<u8>)], per_div: f64) -> Frame {
    use hantek2xx2_lib::scpi::Preamble;
    Frame {
        sequence: 1,
        channels: channels
            .iter()
            .map(|(channel, points)| FrameChannel {
                channel: *channel,
                preamble: Preamble {
                    points: points.len(),
                    x_increment: 1.0 / per_div,
                    x_origin: -((points.len() / 2) as f64) / per_div,
                    y_increment: 0.04,
                    y_origin: 0.0,
                    y_reference: 128.0,
                },
                points: points.clone(),
                highs: Vec::new(),
                sample_interval: 1.0 / per_div,
            })
            .collect(),
    }
}

/// How far past an edge of the screen a sample is beyond it, in
/// divisions: one on the edge is not.
const BEYOND: f32 = 0.02;

/// The arrows that tell a trace is beyond an edge are no closer to one
/// another than this, in points.
const ARROW_SPACING: f32 = 24.0;

/// Where a trace is beyond the top and beyond the bottom of a screen
/// `h_divs` wide: the middle of each run of its samples that are, in
/// divisions from the left edge.
fn beyond(trace: &Trace, h_divs: f32) -> [Vec<f32>; 2] {
    let limit = V_DIVS / 2.0 + BEYOND;
    let mut runs = [Vec::new(), Vec::new()];
    let mut open: [Option<[f32; 2]>; 2] = [None; 2];
    for [x, div] in trace.samples() {
        if !(0.0..=h_divs).contains(&x) {
            continue;
        }
        let is = [div > limit, div < -limit];
        for side in 0..2 {
            match (&mut open[side], is[side]) {
                (Some([_, to]), true) => *to = x,
                (None, true) => open[side] = Some([x, x]),
                (Some([from, to]), false) => {
                    runs[side].push((*from + *to) / 2.0);
                    open[side] = None;
                }
                (None, false) => {}
            }
        }
    }
    for side in 0..2 {
        if let Some([from, to]) = open[side] {
            runs[side].push((from + to) / 2.0);
        }
    }
    runs
}

pub struct Marker {
    /// 1-based channel number, selects the colour.
    pub channel: usize,
    /// Position in divisions from the vertical centre.
    pub div: f32,
    /// What it is at, told next to it while it is pointed at or dragged.
    pub told: String,
}

/// What a marker is at, on the screen next to it, `right` for one at the
/// right edge: above its line, below it where that is off the screen.
fn tell(painter: &Painter, rect: Rect, y: f32, right: bool, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(12.0), color);
    let size = galley.size();
    let x = if right {
        rect.right() - 6.0 - size.x
    } else {
        rect.left() + 6.0
    };
    let above = y - 4.0 - size.y;
    let at = pos2(x, if above < rect.top() { y + 4.0 } else { above });
    painter.rect_filled(Rect::from_min_size(at, size).expand(2.0), 2.0, BACKGROUND);
    painter.galley(at, galley, color);
}

pub struct ScreenInfo<'a> {
    pub traces: &'a [Trace],
    /// The trace computed from those, if there is one.
    pub math: Option<&'a Trace>,
    /// Horizontal divisions shown.
    pub h_divs: usize,
    /// Steps of the device to a division: what is dragged goes by them.
    pub units_per_div: f32,
    /// Zero level of each enabled channel, shown on the left edge.
    pub offsets: &'a [Marker],
    /// Trigger level, shown on the right edge.
    pub trigger: Option<Marker>,
    /// Horizontal position of the trigger point, in divisions from the
    /// centre, shown on the top edge.
    pub time_div: f32,
    /// Time cursors, in divisions from the centre, if shown.
    pub cursors_time: Option<[f32; 2]>,
    /// Level cursors, in divisions from the centre, if shown.
    pub cursors_level: Option<[f32; 2]>,
    /// Draw the curve through the samples where a trace has one, not
    /// straight lines from sample to sample.
    pub smooth: bool,
    /// The traces of the captures before, as a picture of all the
    /// divisions of the screen: see [`crate::retain`].
    pub retained: Option<egui::TextureId>,
    /// The last capture is in that picture, in a colour for how often its
    /// places are passed: it is not drawn over it in the colour of its
    /// channel.
    pub retained_alone: bool,
    /// How often each trace is at each level, drawn in a strip right of
    /// the screen; by the logarithm of that with `histogram_log`.
    pub histogram: Option<&'a Histogram>,
    pub histogram_log: bool,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
    /// The traces are of no device any more: drawn dim.
    pub stale: bool,
}

/// What the user moved on the screen, in divisions from the centre.
#[derive(Default)]
pub struct ScreenAction {
    /// 1-based channel number and its new position.
    pub channel_offset: Option<(usize, f32)>,
    pub trigger_level: Option<f32>,
    pub time_div: Option<f32>,
    /// Which of the time cursors and its new position.
    pub cursor_time: Option<(usize, f32)>,
    /// Which of the voltage cursors and its new position.
    pub cursor_level: Option<(usize, f32)>,
    /// What of the screen the pointer is over, for the wheel.
    pub over: Option<Over>,
    /// Where on the graticule the pointer is, across and up from its
    /// centre.
    pub pointer: Option<[f32; 2]>,
}

/// What of a screen the pointer is over.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Over {
    Screen,
    /// The marker of a channel, 1-based, at the left edge.
    Channel(usize),
}

/// Width of the strip of the histogram, and the room left for the marker
/// of the trigger level between it and the graticule.
const HISTOGRAM_WIDTH: f32 = 90.0;
const MARKER_ROOM: f32 = 20.0;

/// The bars of the histogram, from the left edge of its strip, at the
/// levels of the screen: the longest of all as wide as the strip. On a
/// background of their own, nothing under them. Dim as the traces are
/// if they are `stale`.
fn draw_histogram(painter: &Painter, strip: Rect, histogram: &Histogram, log: bool, stale: bool) {
    painter.rect_filled(strip, 0.0, HISTOGRAM_BACKGROUND);
    let div_h = strip.height() / V_DIVS;
    let y_of = |div: f32| strip.center().y - div * div_h;
    let grid = Stroke::new(1.0, GRID);
    for i in 1..V_DIVS as usize {
        painter.hline(strip.x_range(), strip.top() + i as f32 * div_h, grid);
    }
    painter.hline(strip.x_range(), strip.center().y, Stroke::new(1.0, AXIS));
    let bars: Vec<(usize, Vec<histogram::Bar>)> = histogram
        .traces()
        .iter()
        .map(|counts| (counts.channel, counts.bars(div_h)))
        .collect();
    let longest = bars
        .iter()
        .flat_map(|(_, bars)| bars.iter().map(histogram::density))
        .fold(0.0, f32::max);
    // Opaque enough to read, and two channels show through each other.
    let alpha = if bars.len() > 1 { 0.75 } else { 1.0 };
    for (channel, bars) in &bars {
        let color = color_of(*channel).gamma_multiply(if stale { STALE * alpha } else { alpha });
        for bar in bars {
            let length = histogram::length(bar, longest, log) * strip.width();
            if length <= 0.0 {
                continue;
            }
            // At least two points high, or the rare level and the one
            // a signal settles at would not be seen.
            let (top, bottom) = (y_of(bar.to), y_of(bar.from));
            let middle = (top + bottom) / 2.0;
            let half = ((bottom - top) / 2.0).max(1.0);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(strip.left(), (middle - half).max(strip.top())),
                    pos2(strip.left() + length, (middle + half).min(strip.bottom())),
                ),
                0.0,
                color,
            );
        }
    }
    painter.rect_stroke(strip, 0.0, Stroke::new(1.0, AXIS), StrokeKind::Outside);
}

/// Behind the histogram: a little lighter than the screen, to tell the
/// strip from it.
const HISTOGRAM_BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x17, 0x1c);

/// Samples at least this far apart, in points, are marked with a dot.
const DOT_SPACING: f32 = 6.0;

/// Half the width of the strip along a cursor that takes the mouse.
const CURSOR_REACH: f32 = 5.0;

/// Half the size of the area around a marker that takes the mouse.
const HANDLE_REACH: f32 = 9.0;

/// Makes the marker at `at` draggable along one axis. Returns the size to
/// draw it at and, if the user moved it, the pointer position: `None` in it
/// stands for a double click, the request to centre the marker.
fn handle(
    ui: &egui::Ui,
    name: impl egui::AsIdSalt,
    at: Rect,
    vertical: bool,
) -> (f32, Option<Option<Pos2>>) {
    let response = ui
        .interact(at, ui.scope_id().with(name), Sense::click_and_drag())
        .on_hover_and_drag_cursor(if vertical {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        });
    let scale = if response.hovered() || response.dragged() {
        1.5
    } else {
        1.0
    };
    let moved = if response.double_clicked() {
        Some(None)
    } else if response.dragged() {
        response.interact_pointer_pos().map(Some)
    } else {
        None
    };
    (scale, moved)
}

/// Positions the device can take are multiples of a unit.
fn snap(div: f32, limit: f32, units_per_div: f32) -> f32 {
    ((div * units_per_div).round() / units_per_div).clamp(-limit, limit)
}

/// The colour of a trace that is of no device any more: the capture
/// stays on the screen when the device is gone, and is not to look as
/// if it still came in.
pub fn stale(color: Color32) -> Color32 {
    color.gamma_multiply(STALE)
}

/// How much of its colour a trace of no device keeps.
const STALE: f32 = 0.4;

pub fn color_of(channel: usize) -> Color32 {
    if channel == MATH_CHANNEL {
        MATH_COLOR
    } else {
        CHANNEL_COLORS[(channel - 1) % CHANNEL_COLORS.len()]
    }
}

/// Paints the screen. The markers on its edges can be dragged, and double
/// clicked to centre them. The cursors can be dragged, too.
pub fn show(ui: &mut egui::Ui, size: egui::Vec2, info: &ScreenInfo) -> ScreenAction {
    let mut action = ScreenAction::default();
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Leave room for the markers on both sides and the captions on top,
    // and for the histogram, past the marker of the trigger level.
    let strip = if info.histogram.is_some() {
        HISTOGRAM_WIDTH + MARKER_ROOM
    } else {
        0.0
    };
    let rect = Rect::from_min_max(
        outer.min + vec2(18.0, 22.0),
        outer.max - vec2(18.0 + strip, 10.0),
    );
    if rect.width() < 50.0 || rect.height() < 50.0 {
        return action;
    }
    if ui.rect_contains_pointer(outer) {
        action.over = Some(Over::Screen);
    }
    // What the marker under the pointer is at: drawn last, over the traces.
    let mut told = None;
    // Where the marker of the trigger level takes the mouse, to the right.
    let marker_right = if strip > 0.0 {
        rect.right() + MARKER_ROOM
    } else {
        outer.right()
    };
    let h_divs = info.h_divs.max(1);
    let div_w = rect.width() / h_divs as f32;
    let div_h = rect.height() / V_DIVS;
    let centre = rect.center();
    if ui.rect_contains_pointer(rect)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        action.pointer = Some([(pos.x - centre.x) / div_w, (centre.y - pos.y) / div_h]);
    }
    let y_of = |div: f32| centre.y - div * div_h;
    let v_limit = V_DIVS / 2.0;
    let div_of_y = |y: f32| snap((centre.y - y) / div_h, v_limit, info.units_per_div);

    // Graticule.
    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    for i in 1..h_divs {
        let x = rect.left() + i as f32 * div_w;
        painter.vline(x, rect.y_range(), grid);
    }
    for i in 1..V_DIVS as usize {
        let y = rect.top() + i as f32 * div_h;
        painter.hline(rect.x_range(), y, grid);
    }
    painter.vline(centre.x, rect.y_range(), axis);
    painter.hline(rect.x_range(), centre.y, axis);
    // Five ticks per division on the centre axes.
    for i in 0..=(h_divs * 5) {
        let x = rect.left() + i as f32 * div_w / 5.0;
        painter.vline(x, (centre.y - 3.0)..=(centre.y + 3.0), axis);
    }
    for i in 0..=(V_DIVS as usize * 5) {
        let y = rect.top() + i as f32 * div_h / 5.0;
        painter.hline((centre.x - 3.0)..=(centre.x + 3.0), y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    // Trigger level.
    if let Some(trigger) = &info.trigger {
        let color = color_of(trigger.channel);
        let y = y_of(trigger.div).clamp(rect.top(), rect.bottom());
        let x = rect.right() + 3.0;
        let (scale, moved) = handle(
            ui,
            "trigger level",
            Rect::from_min_max(
                pos2(rect.right(), y - HANDLE_REACH),
                pos2(marker_right, y + HANDLE_REACH),
            ),
            true,
        );
        if let Some(pos) = moved {
            action.trigger_level = Some(pos.map_or(0.0, |pos| div_of_y(pos.y)));
        }
        if scale > 1.0 {
            told = Some((y, true, trigger.told.as_str(), color));
        }

        painter.extend(Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(
                1.0,
                color.gamma_multiply(if moved.is_some() { 0.9 } else { 0.45 }),
            ),
            4.0,
            6.0,
        ));
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x + 8.0 * scale, y - 5.0 * scale),
                pos2(x + 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x + 9.0, y),
            Align2::LEFT_CENTER,
            "T",
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Trigger point.
    {
        let color = info.trigger.as_ref().map_or(TEXT, |t| color_of(t.channel));
        let x = (centre.x + info.time_div * div_w).clamp(rect.left(), rect.right());
        let (scale, moved) = handle(
            ui,
            "trigger point",
            Rect::from_min_max(
                pos2(x - HANDLE_REACH, rect.top() - 14.0),
                pos2(x + HANDLE_REACH, rect.top()),
            ),
            false,
        );
        if let Some(pos) = moved {
            action.time_div = Some(pos.map_or(0.0, |pos| {
                snap(
                    (pos.x - centre.x) / div_w,
                    h_divs as f32 / 2.0,
                    info.units_per_div,
                )
            }));
        }
        if moved.is_some() {
            painter.vline(
                x,
                rect.y_range(),
                Stroke::new(1.0, color.gamma_multiply(0.6)),
            );
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, rect.top() - 2.0),
                pos2(x - 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
                pos2(x + 5.0 * scale, rect.top() - 2.0 - 8.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
    }

    // Channel zero levels.
    for marker in info.offsets {
        let color = color_of(marker.channel);
        let y = y_of(marker.div).clamp(rect.top(), rect.bottom());
        let x = rect.left() - 3.0;
        let (scale, moved) = handle(
            ui,
            ("channel", marker.channel),
            Rect::from_min_max(
                pos2(outer.left(), y - HANDLE_REACH),
                pos2(rect.left(), y + HANDLE_REACH),
            ),
            true,
        );
        if scale > 1.0 {
            told = Some((y, false, marker.told.as_str(), color));
            action.over = Some(Over::Channel(marker.channel));
        }
        if let Some(pos) = moved {
            action.channel_offset = Some((marker.channel, pos.map_or(0.0, |pos| div_of_y(pos.y))));
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                Stroke::new(1.0, color.gamma_multiply(0.6)),
                2.0,
                6.0,
            ));
        }
        painter.add(Shape::convex_polygon(
            vec![
                pos2(x, y),
                pos2(x - 8.0 * scale, y - 5.0 * scale),
                pos2(x - 8.0 * scale, y + 5.0 * scale),
            ],
            color,
            Stroke::NONE,
        ));
        painter.text(
            pos2(x - 9.0, y),
            Align2::RIGHT_CENTER,
            marker.channel.to_string(),
            FontId::proportional(10.0),
            if scale > 1.0 { BACKGROUND } else { color },
        );
    }

    // Traces, clipped to the graticule: those of the captures before under
    // the one of the last.
    let trace_painter = painter.with_clip_rect(rect);
    let shade = |color: Color32| if info.stale { stale(color) } else { color };
    if let Some(retained) = info.retained {
        trace_painter.image(
            retained,
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            shade(Color32::WHITE),
        );
    }
    let last = info.retained.is_none() || !info.retained_alone;
    for trace in info.traces.iter().chain(info.math).filter(|_| last) {
        if trace.divs.len() < 2 {
            continue;
        }
        let color = shade(color_of(trace.channel));
        let on_screen = |[x, y]: [f32; 2]| pos2(rect.left() + x * div_w, y_of(y));
        if div_w / trace.per_div >= DOT_SPACING {
            for sample in trace.samples() {
                trace_painter.circle_filled(on_screen(sample), 2.5, color);
            }
        }
        let points = trace.line(info.smooth).map(on_screen).collect();
        trace_painter.add(Shape::line(points, Stroke::new(1.5, color)));
    }

    // Where a trace is beyond the top or the bottom, an arrow of its
    // colour at that edge: it is cut there, and nothing else tells. The
    // samples reach a division past either edge.
    for trace in info.traces.iter().chain(info.math) {
        let color = shade(color_of(trace.channel));
        let runs = beyond(trace, h_divs as f32);
        for (places, edge, out) in [(&runs[0], rect.top(), -1.0), (&runs[1], rect.bottom(), 1.0)] {
            let mut last = f32::NEG_INFINITY;
            for place in places {
                let x = rect.left() + place * div_w;
                if x - last < ARROW_SPACING {
                    continue;
                }
                last = x;
                let tip = edge - out * 2.0;
                painter.add(Shape::convex_polygon(
                    vec![
                        pos2(x, tip),
                        pos2(x - 5.0, tip - out * 8.0),
                        pos2(x + 5.0, tip - out * 8.0),
                    ],
                    color,
                    Stroke::new(1.0, BACKGROUND),
                ));
            }
        }
    }

    // Cursors: over the traces, and they can be taken anywhere along them.
    let cursor_stroke = |active: bool| {
        Stroke::new(
            1.0,
            CURSOR_COLOR.gamma_multiply(if active { 1.0 } else { 0.7 }),
        )
    };
    if let Some(cursors) = info.cursors_time {
        let limit = h_divs as f32 / 2.0;
        for (idx, div) in cursors.into_iter().enumerate() {
            let x = (centre.x + div * div_w).clamp(rect.left(), rect.right());
            let (scale, moved) = handle(
                ui,
                ("time cursor", idx),
                Rect::from_min_max(
                    pos2(x - CURSOR_REACH, rect.top()),
                    pos2(x + CURSOR_REACH, rect.bottom()),
                ),
                false,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_time = Some((idx, ((pos.x - centre.x) / div_w).clamp(-limit, limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("X{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }
    if let Some(cursors) = info.cursors_level {
        for (idx, div) in cursors.into_iter().enumerate() {
            let y = y_of(div).clamp(rect.top(), rect.bottom());
            let (scale, moved) = handle(
                ui,
                ("level cursor", idx),
                Rect::from_min_max(
                    pos2(rect.left(), y - CURSOR_REACH),
                    pos2(rect.right(), y + CURSOR_REACH),
                ),
                true,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_level =
                    Some((idx, ((centre.y - pos.y) / div_h).clamp(-v_limit, v_limit)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(rect.right() - 3.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                format!("Y{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }

    if let Some((y, right, text, color)) = told {
        tell(&painter, rect, y, right, text, color);
    }

    if let Some(histogram) = info.histogram {
        let strip = Rect::from_min_max(
            pos2(marker_right, rect.top()),
            pos2(marker_right + HISTOGRAM_WIDTH, rect.bottom()),
        );
        draw_histogram(&painter, strip, histogram, info.histogram_log, info.stale);
    }

    painter.text(
        pos2(rect.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    // At the right of the whole screen, the strip of the histogram too:
    // the rate is told left of it, as far from that edge.
    painter.text(
        pos2(outer.right() - 18.0, outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );

    action
}

/// What the generator is set to put out, for [`show_waveform`].
pub struct Waveform<'a> {
    /// The level, -1 to 1, at a phase, 0 to 1 of a period. `None` if the
    /// shape is not known.
    pub shape: &'a dyn Fn(f32) -> Option<f32>,
    /// In volts.
    pub amplitude: f32,
    /// In volts.
    pub offset: f32,
    /// Volts at the top edge; as many below zero at the bottom edge.
    pub limit: f32,
    /// Labels of the start and of the end of each period shown.
    pub times: &'a [String],
    /// Text in place of the waveform if its shape is not known.
    pub unknown: &'a str,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
}

/// Paints what the generator is set to: a drawing made here, not a
/// measurement.
pub fn show_waveform(ui: &mut egui::Ui, size: egui::Vec2, info: &Waveform) {
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);

    // Room for the captions on top, the volts on the left, the times below.
    let rect = Rect::from_min_max(outer.min + vec2(46.0, 22.0), outer.max - vec2(18.0, 22.0));
    let periods = info.times.len().saturating_sub(1);
    if rect.width() < 50.0 || rect.height() < 50.0 || periods == 0 || info.limit <= 0.0 {
        return;
    }
    let font = FontId::proportional(13.0);
    let small = FontId::proportional(11.0);
    let y_of = |volts: f32| rect.center().y - volts / info.limit * rect.height() / 2.0;

    // A line every half volt, a label every volt.
    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    let steps = (info.limit * 2.0).floor() as i32;
    for step in -steps..=steps {
        let volts = step as f32 / 2.0;
        let y = y_of(volts);
        painter.hline(rect.x_range(), y, if step == 0 { axis } else { grid });
        if step % 2 == 0 {
            painter.text(
                pos2(rect.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                format!("{} V", volts),
                small.clone(),
                TEXT,
            );
        }
    }
    // A line every quarter of a period.
    let period_w = rect.width() / periods as f32;
    for quarter in 0..=periods * 4 {
        let x = rect.left() + quarter as f32 * period_w / 4.0;
        painter.vline(
            x,
            rect.y_range(),
            if quarter % 4 == 0 { axis } else { grid },
        );
    }
    for (idx, time) in info.times.iter().enumerate() {
        let (x, align) = if idx == 0 {
            (rect.left(), Align2::LEFT_TOP)
        } else if idx == periods {
            (rect.right(), Align2::RIGHT_TOP)
        } else {
            (rect.left() + idx as f32 * period_w, Align2::CENTER_TOP)
        };
        painter.text(
            pos2(x, rect.bottom() + 4.0),
            align,
            time,
            small.clone(),
            TEXT,
        );
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Inside);

    let color = CHANNEL_COLORS[0];
    let dashed = |volts: f32, alpha: f32| {
        let y = y_of(volts);
        Shape::dashed_line(
            &[pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(1.0, color.gamma_multiply(alpha)),
            4.0,
            6.0,
        )
    };
    painter.extend(dashed(info.offset, 0.45));

    if (info.shape)(0.0).is_some() {
        // Several points per pixel keep the edges of a square wave upright.
        let points = (rect.width() * 4.0) as usize;
        let line: Vec<Pos2> = (0..=points)
            .filter_map(|idx| {
                let at = idx as f32 / points as f32;
                let phase = (at * periods as f32).fract();
                let level = (info.shape)(phase)?;
                Some(pos2(
                    rect.left() + at * rect.width(),
                    y_of(info.offset + info.amplitude * level),
                ))
            })
            .collect();
        painter
            .with_clip_rect(rect)
            .add(Shape::line(line, Stroke::new(1.5, color)));
    } else {
        // Only where it stays within is known.
        painter.extend(dashed(info.offset + info.amplitude, 0.8));
        painter.extend(dashed(info.offset - info.amplitude, 0.8));
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            info.unknown,
            font.clone(),
            TEXT,
        );
    }

    painter.text(
        outer.min + vec2(46.0, 4.0),
        Align2::LEFT_TOP,
        info.caption,
        font.clone(),
        TEXT,
    );
    painter.text(
        pos2(outer.right() - 18.0, outer.top() + 4.0),
        Align2::RIGHT_TOP,
        info.state,
        font,
        info.state_color,
    );
}

/// A line of a [`Graph`]: its points are in divisions from the left and
/// from the bottom edge.
pub struct GraphLine {
    pub color: Color32,
    pub points: Vec<[f32; 2]>,
}

/// What [`show_graph`] paints: something that is not volts over time.
pub struct Graph<'a> {
    pub h_divs: usize,
    pub v_divs: usize,
    /// Make the divisions as wide as high, as the scales of both axes are
    /// of a kind.
    pub square: bool,
    /// Draw the axes through the centre.
    pub axes: bool,
    pub lines: &'a [GraphLine],
    /// A point to mark, as those of the lines.
    pub mark: Option<[f32; 2]>,
    /// What the mark is, in the top right corner inside the grid.
    pub mark_label: Option<&'a str>,
    /// Labels below the bottom edge, at divisions from the left.
    pub x_labels: &'a [(f32, String)],
    /// Labels left of the left edge, at divisions from the bottom.
    pub y_labels: &'a [(f32, String)],
    /// Text in the middle, if there is nothing to draw.
    pub message: Option<&'a str>,
    /// Text in the top left corner.
    pub caption: &'a str,
    /// Text in the top right corner.
    pub state: &'a str,
    pub state_color: Color32,
    /// The levels on the left can be dragged.
    pub levels_movable: bool,
    /// Markers across, in divisions from the left, and where each reads
    /// the line, if it does.
    pub markers: Option<[f32; 2]>,
    pub marked: [Option<[f32; 2]>; 2],
    /// Cursors of levels, in divisions from the bottom.
    pub cursors_level: Option<[f32; 2]>,
}

/// What the user moved on a graph.
#[derive(Default)]
pub struct GraphAction {
    /// While the levels on the left are dragged, by how many divisions up
    /// since that began; `None` in it for a double click.
    pub levels: Option<Option<f32>>,
    /// Which of the markers and where it was dragged to, in divisions from
    /// the left.
    pub marker: Option<(usize, f32)>,
    /// Which of the cursors of levels and where, from the bottom.
    pub cursor_level: Option<(usize, f32)>,
    /// Whether the pointer is over the graph, for the wheel.
    pub over: bool,
    /// Where on the graph the pointer is, in divisions from the left and
    /// from the bottom.
    pub pointer: Option<[f32; 2]>,
}

pub fn show_graph(ui: &mut egui::Ui, size: egui::Vec2, info: &Graph) -> GraphAction {
    let mut action = GraphAction::default();
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let outer = response.rect;
    painter.rect_filled(outer, 4.0, BACKGROUND);
    action.over = ui.rect_contains_pointer(outer);

    // Room for the captions on top and for the labels left and below.
    let room = Rect::from_min_max(outer.min + vec2(52.0, 22.0), outer.max - vec2(18.0, 22.0));
    let (h_divs, v_divs) = (info.h_divs.max(1) as f32, info.v_divs.max(1) as f32);
    if room.width() < 50.0 || room.height() < 50.0 {
        return action;
    }
    let mut div = vec2(room.width() / h_divs, room.height() / v_divs);
    if info.square {
        div = egui::Vec2::splat(div.x.min(div.y));
    }
    let rect = Rect::from_center_size(room.center(), vec2(div.x * h_divs, div.y * v_divs));
    let at = |[x, y]: [f32; 2]| pos2(rect.left() + x * div.x, rect.bottom() - y * div.y);
    if ui.rect_contains_pointer(rect)
        && let Some(pos) = ui.ctx().pointer_latest_pos()
    {
        action.pointer = Some([
            (pos.x - rect.left()) / div.x,
            (rect.bottom() - pos.y) / div.y,
        ]);
    }

    let grid = Stroke::new(1.0, GRID);
    let axis = Stroke::new(1.0, AXIS);
    for i in 1..info.h_divs {
        painter.vline(rect.left() + i as f32 * div.x, rect.y_range(), grid);
    }
    for i in 1..info.v_divs {
        painter.hline(rect.x_range(), rect.top() + i as f32 * div.y, grid);
    }
    if info.axes {
        painter.vline(rect.center().x, rect.y_range(), axis);
        painter.hline(rect.x_range(), rect.center().y, axis);
    }
    painter.rect_stroke(rect, 0.0, axis, StrokeKind::Outside);

    let small = FontId::proportional(11.0);
    for (x, label) in info.x_labels {
        let align = if *x <= 0.0 {
            Align2::LEFT_TOP
        } else if *x >= h_divs {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        let pos = at([*x, 0.0]) + vec2(0.0, 4.0);
        painter.text(pos, align, label, small.clone(), TEXT);
    }
    let mut levels_color = TEXT;
    if info.levels_movable {
        let strip = Rect::from_x_y_ranges(outer.left()..=rect.left(), rect.y_range());
        let response = ui
            .interact(strip, ui.scope_id().with("levels"), Sense::click_and_drag())
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeVertical);
        if response.double_clicked() {
            action.levels = Some(None);
        } else if response.dragged()
            && let (Some(from), Some(to)) = (
                ui.input(|input| input.pointer.press_origin()),
                response.interact_pointer_pos(),
            )
        {
            action.levels = Some(Some((from.y - to.y) / div.y));
        }
        if response.hovered() || response.dragged() {
            levels_color = CURSOR_COLOR;
        }
    }
    for (y, label) in info.y_labels {
        let pos = at([0.0, *y]) - vec2(6.0, 0.0);
        painter.text(
            pos,
            Align2::RIGHT_CENTER,
            label,
            small.clone(),
            levels_color,
        );
    }

    let clipped = painter.with_clip_rect(rect);
    for line in info.lines {
        if line.points.len() < 2 {
            continue;
        }
        let points: Vec<Pos2> = line.points.iter().map(|&point| at(point)).collect();
        clipped.add(Shape::line(points, Stroke::new(1.5, line.color)));
    }
    if let Some(mark) = info.mark {
        clipped.circle_stroke(at(mark), 5.0, Stroke::new(1.5, CURSOR_COLOR));
    }
    // Markers and cursors, over the lines, as those of the screen.
    let cursor_stroke = |active: bool| {
        Stroke::new(
            1.0,
            CURSOR_COLOR.gamma_multiply(if active { 1.0 } else { 0.7 }),
        )
    };
    if let Some(markers) = info.markers {
        for (idx, place) in markers.into_iter().enumerate() {
            let x = at([place.clamp(0.0, h_divs), 0.0]).x;
            let (scale, moved) = handle(
                ui,
                ("marker", idx),
                Rect::from_min_max(
                    pos2(x - CURSOR_REACH, rect.top()),
                    pos2(x + CURSOR_REACH, rect.bottom()),
                ),
                false,
            );
            if let Some(Some(pos)) = moved {
                action.marker = Some((idx, ((pos.x - rect.left()) / div.x).clamp(0.0, h_divs)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(x, rect.top()), pos2(x, rect.bottom())],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(x + 3.0, rect.bottom() - 2.0),
                Align2::LEFT_BOTTOM,
                format!("M{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
            if let Some(point) = info.marked[idx] {
                clipped.circle_filled(at(point), 3.5, CURSOR_COLOR);
            }
        }
    }
    if let Some(cursors) = info.cursors_level {
        for (idx, place) in cursors.into_iter().enumerate() {
            let y = at([0.0, place.clamp(0.0, v_divs)]).y;
            let (scale, moved) = handle(
                ui,
                ("level cursor", idx),
                Rect::from_min_max(
                    pos2(rect.left(), y - CURSOR_REACH),
                    pos2(rect.right(), y + CURSOR_REACH),
                ),
                true,
            );
            if let Some(Some(pos)) = moved {
                action.cursor_level =
                    Some((idx, ((rect.bottom() - pos.y) / div.y).clamp(0.0, v_divs)));
            }
            painter.extend(Shape::dashed_line(
                &[pos2(rect.left(), y), pos2(rect.right(), y)],
                cursor_stroke(scale > 1.0),
                6.0,
                3.0,
            ));
            painter.text(
                pos2(rect.right() - 3.0, y - 1.0),
                Align2::RIGHT_BOTTOM,
                format!("Y{}", idx + 1),
                FontId::proportional(10.0),
                CURSOR_COLOR,
            );
        }
    }

    if let Some(label) = info.mark_label {
        // On the background: the lines may pass under it.
        let galley =
            painter.layout_no_wrap(label.to_owned(), FontId::proportional(12.0), CURSOR_COLOR);
        let text = Rect::from_min_size(
            pos2(rect.right() - 6.0 - galley.size().x, rect.top() + 6.0),
            galley.size(),
        );
        painter.rect_filled(text.expand(3.0), 2.0, BACKGROUND);
        painter.galley(text.min, galley, CURSOR_COLOR);
    }
    if let Some(message) = info.message {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            message,
            FontId::proportional(13.0),
            TEXT,
        );
    }

    painter.text(
        pos2(rect.left(), outer.top() + 5.0),
        Align2::LEFT_TOP,
        info.caption,
        FontId::proportional(12.0),
        TEXT,
    );
    painter.text(
        pos2(rect.right(), outer.top() + 5.0),
        Align2::RIGHT_TOP,
        info.state,
        FontId::proportional(12.0),
        info.state_color,
    );
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beyond_the_edges() {
        // Ten samples to the division: above the top from 1.0 to 1.2 and
        // at the right end, below the bottom at 3.0, and on the top edge,
        // which is not beyond, at 5.0.
        let mut divs = vec![0.0; 101];
        divs[10..=12].fill(4.5);
        divs[30] = -4.9;
        divs[50] = 4.0;
        divs[99..].fill(5.0);
        let mut trace = Trace {
            channel: 1,
            divs,
            per_div: 10.0,
            start_div: 0.0,
            first: 0,
            curve: Vec::new(),
            curve_step: 0,
            whole: Vec::new(),
            clipped: false,
            peaks: None,
        };
        let [above, below] = beyond(&trace, 10.0);
        assert_eq!(above.len(), 2);
        assert!((above[0] - 1.1).abs() < 1e-5);
        assert!((above[1] - 9.95).abs() < 1e-5);
        assert_eq!(below, [3.0]);

        // Nothing of a trace that is on the screen.
        trace.divs = vec![3.9; 101];
        assert_eq!(beyond(&trace, 10.0), [Vec::<f32>::new(), Vec::new()]);
    }

    #[test]
    fn decode_short() {
        // Half a screen of samples, in the middle of it.
        let frame = test_frame(&[(1, vec![128; 600])], 100.0);
        let trace = &decode_at(&frame, 1.0, 0.0, false)[0];
        assert_eq!(trace.divs.len(), 600);
        assert_eq!(trace.start_div, 3.0);
    }

    #[test]
    fn clipped() {
        let at = |raw: u8, place: usize| {
            let mut data = vec![128u8; 1200];
            data[place] = raw;
            decode_at(&test_frame(&[(1, data)], 50.0), 1.0, 0.0, false)[0].clipped
        };
        // 50 samples a division: 600 on the screen, from 300 on.
        assert!(!at(128, 600));
        assert!(at(255, 600));
        assert!(at(0, 300));
        assert!(at(0, 900));
        // Beyond the screen it does not count.
        assert!(!at(255, 100));
        assert!(!at(0, 1100));
    }

    /// A frame of 1200 points a channel, of the kind the tests count on.
    fn frame(channels: &[u8], per_div: f64) -> Frame {
        let channels: Vec<_> = channels
            .iter()
            .map(|&channel| {
                let points = (0..1200)
                    .map(|i| ((i * 2 + usize::from(channel) - 1) % 251) as u8)
                    .collect();
                (channel, points)
            })
            .collect();
        test_frame(&channels, per_div)
    }

    /// A frame of OpenOSC at 1 ms/div and 1 V/div, its whole screen in
    /// `count` stretches of 16 samples, of a sine of `periods` periods and
    /// 2 V to each side.
    fn stretches(count: usize, periods: f64) -> Frame {
        use hantek2xx2_lib::scpi::{FrameChannel, Preamble};
        let total = count * 16;
        let code = |at: usize| {
            let turns = at as f64 / total as f64 * periods;
            let volts = 2.0 * (turns * std::f64::consts::TAU).sin();
            (128.0 + volts * 80.0 / 3.0).round() as u8
        };
        let of = |pick: fn(u8, u8) -> u8| -> Vec<u8> {
            (0..count)
                .map(|at| (at * 16..(at + 1) * 16).map(code).reduce(pick).unwrap())
                .collect()
        };
        Frame {
            sequence: 1,
            channels: vec![FrameChannel {
                channel: 1,
                preamble: Preamble {
                    points: count,
                    x_increment: 1e-2 / count as f64,
                    x_origin: -5e-3,
                    y_increment: 0.0375,
                    y_origin: 0.0,
                    y_reference: 128.0,
                },
                points: of(u8::min),
                highs: of(u8::max),
                sample_interval: 1e-2 / total as f64,
            }],
        }
    }

    fn openosc() -> Settings {
        use hantek2xx2_lib::instrument::{Capabilities, Firmware};
        let mut settings = Settings {
            can: Capabilities::of(Firmware::OpenOsc),
            ..Settings::default()
        };
        settings.fit();
        settings
    }

    #[test]
    fn lowest_and_highest_of_stretches() {
        let settings = openosc();
        let trace = &decode(&stretches(2000, 5.0), &settings)[0];
        assert_eq!(trace.divs.len(), 4000);
        assert!((trace.per_div - 400.0).abs() < 0.01);
        assert!((trace.captured_per_div() - 3200.0).abs() < 0.1);
        assert!(trace.start_div.abs() < 0.01, "{}", trace.start_div);
        assert!(!trace.is_band());
        // In the order they came in: no steps back on the way.
        let back = trace.divs[10..190]
            .windows(2)
            .filter(|pair| pair[1] < pair[0] - 1e-3)
            .count();
        assert_eq!(back, 0);
        let (min, max, mean) = trace.min_max_mean().unwrap();
        assert!((min + 2.0).abs() < 0.04 && (max - 2.0).abs() < 0.04);
        assert!(mean.abs() < 0.01);

        // Nothing in the spectrum but the sine.
        let (even, per_div) = trace.even();
        assert_eq!((even.len(), per_div.round()), (2000, 200.0));
        let window = crate::analysis::Window::Hann;
        let spectrum = crate::analysis::spectrum(&even, 2e5, window).unwrap();
        let (peak, level) = spectrum.peak.unwrap();
        assert!((peak - 500.0).abs() < 1.0, "{peak}");
        let other = (spectrum.db.iter().enumerate())
            .filter(|(bin, _)| *bin as f64 * spectrum.step > 2000.0)
            .map(|(_, db)| *db)
            .fold(f32::MIN, f32::max);
        assert!(other < level - 45.0, "{other} of {level}");
    }

    #[test]
    fn band_of_a_fast_signal() {
        let settings = openosc();
        let trace = &decode(&stretches(2000, 3000.0), &settings)[0];
        assert!(trace.is_band());
        // One or two counts of noise are none.
        let mut quiet = stretches(2000, 0.0);
        quiet.channels[0].highs.fill(130);
        assert!(!decode(&quiet, &settings)[0].is_band());
    }

    #[test]
    fn volts_by_the_preamble() {
        let mut settings = openosc();
        settings.channels[0].offset_div = -1.0;
        let mut frame = stretches(2000, 0.0);
        // The zero of the channel is 3 counts off, its gain 2 %.
        let channel = &mut frame.channels[0];
        channel.preamble.y_origin = -3.0 - 80.0 / 3.0;
        channel.preamble.y_increment = 0.0375 * 1.02;
        channel.points.fill(125);
        channel.highs.fill(125);
        let trace = &decode(&frame, &settings)[0];
        let volts = frame.channels[0].preamble.volts(125) as f32;
        assert!((trace.divs[0] - (volts - 1.0)).abs() < 1e-4);
    }

    #[test]
    fn decode_of_a_frame() {
        use hantek2xx2_lib::scpi::{FrameChannel, Preamble};
        // As the device has it at 200 us/div: 3072 points, 2 us apart, the
        // trigger at point 1534.
        let frame = |points: usize, x_origin: f64| Frame {
            sequence: 1,
            channels: vec![FrameChannel {
                channel: 2,
                preamble: Preamble {
                    points,
                    x_increment: 2e-6,
                    x_origin,
                    y_increment: 0.02,
                    y_origin: 0.0,
                    y_reference: 128.0,
                },
                points: vec![153; points],
                highs: Vec::new(),
                sample_interval: 2e-6,
            }],
        };
        let whole = frame(3072, -3.068e-3);
        let trace = &decode_at(&whole, 200e-6, 0.0, false)[0];
        assert_eq!((trace.channel, trace.per_div), (2, 100.0));
        assert_eq!((trace.divs.len(), trace.whole.len()), (1201, 3072));
        assert_eq!((trace.start_div, trace.divs[0]), (0.0, 1.0));
        // The trigger two divisions right of the centre: what was left of
        // the screen comes onto it.
        let trace = &decode_at(&whole, 200e-6, 2.0, false)[0];
        assert_eq!((trace.divs.len(), trace.start_div), (1201, 0.0));
        // Six more, and the capture begins on the screen.
        let trace = &decode_at(&whole, 200e-6, 10.0, false)[0];
        assert!((trace.start_div - 0.66).abs() < 1e-4);
        assert_eq!(trace.divs.len(), 1135);

        // A part of a capture that is still taken: from its beginning.
        let part = frame(1010, -3.068e-3);
        let trace = &decode_at(&part, 200e-6, 0.0, false)[0];
        assert_eq!((trace.divs.len(), trace.start_div), (1010 - 934, 0.0));
        // Nothing of it on the screen yet.
        let trace = &decode_at(&frame(500, -3.068e-3), 200e-6, 0.0, false)[0];
        assert!(trace.divs.is_empty() && trace.curve.is_empty());

        // The roll mode: the newest point at the right edge.
        let roll = frame(500, -500.0 * 2e-6);
        let trace = &decode_at(&roll, 200e-6, 3.0, true)[0];
        assert_eq!((trace.divs.len(), trace.start_div), (500, 7.0));
        let roll = frame(3072, -3072.0 * 2e-6);
        let trace = &decode_at(&roll, 200e-6, 0.0, true)[0];
        assert_eq!((trace.divs.len(), trace.start_div), (1200, 0.0));
    }

    #[test]
    fn decode_whole() {
        let traces = decode_at(&frame(&[1, 2], 100.0), 1.0, 0.0, false);
        assert_eq!(traces.len(), 2);
        assert_eq!(traces[1].divs.len(), 1200);
        assert_eq!(traces[1].whole, traces[1].divs);
        assert_eq!(traces[1].start_div, 0.0);
    }

    #[test]
    fn decode_fast() {
        // 50 ns per division: samples 525 to 675 are on the screen.
        let trace = &decode_at(&frame(&[1], 12.5), 1.0, 0.0, false)[0];
        assert_eq!(trace.divs.len(), 151);
        assert_eq!(trace.start_div, 0.0);
        assert_eq!(trace.divs[0], ((1050 % 251) as f32 - ZERO_LEVEL) / 25.0);

        // 5 ns per division: the edges are between samples 592 and 593, and
        // between 607 and 608.
        let trace = &decode_at(&frame(&[1], 1.25), 1.0, 0.0, false)[0];
        assert_eq!(trace.divs.len(), 17);
        assert_eq!(trace.whole.len(), 1200);
        assert!((trace.start_div + 0.4).abs() < 1e-6);
        let last = trace.start_div + 16.0 / trace.per_div;
        assert!((last - 12.4).abs() < 1e-5);
    }

    #[test]
    fn decode_curve() {
        // Close enough samples get none.
        assert!(
            decode_at(&frame(&[1], 100.0), 1.0, 0.0, false)[0]
                .curve
                .is_empty()
        );

        // 5 ns per division: 80 points from one sample to the next make the
        // 100 per division, and every 80th is a sample.
        let trace = &decode_at(&frame(&[1], 1.25), 1.0, 0.0, false)[0];
        assert_eq!(trace.curve_step, 80);
        assert_eq!(trace.curve.len(), 16 * 80 + 1);
        for (idx, &sample) in trace.divs.iter().enumerate() {
            assert_eq!(trace.curve[idx * 80], sample);
        }
    }

    #[test]
    fn interpolate_sine() {
        // 50 MHz sampled every 4 ns: five samples a period.
        let sine = |at: f32| (at * std::f32::consts::TAU / 5.0).sin();
        let samples: Vec<f32> = (0..200).map(|i| sine(i as f32)).collect();
        let curve = interpolate(&samples, 90, 20, 10);
        assert_eq!(curve.len(), 191);
        for (idx, &value) in curve.iter().enumerate() {
            let expected = sine(90.0 + idx as f32 / 10.0);
            assert!((value - expected).abs() < 0.01, "{idx}: {value} {expected}");
        }
    }

    #[test]
    fn interpolate_flat() {
        // Up to the ends of the data, where samples are missing.
        let curve = interpolate(&[1.5; 12], 0, 12, 4);
        assert_eq!(curve.len(), 45);
        assert!(curve.iter().all(|value| (value - 1.5).abs() < 1e-5));
        assert!(interpolate(&[1.5; 12], 6, 7, 4).is_empty());
    }
}
