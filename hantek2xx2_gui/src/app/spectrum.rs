//! The view of the spectrum.

use std::time::Instant;

use eframe::egui::{self, Color32};

use crate::analysis::{Math, MathOp, Window};
use crate::format::format_si;
use crate::screen::{Graph, GraphLine, MATH_CHANNEL, Trace};
use crate::settings::{H_DIVS, Settings, V_DIVS};
use crate::{analysis, screen};

use super::ScopeApp;
use super::wheel::Turned;

/// What a spectrum is of: the channel, or `MATH_CHANNEL`, its volts to the
/// division as bits, and the math.
pub(super) type SpectrumOf = (usize, u32, MathOp);

/// Of how many captures the spectrum can be the mean.
pub(super) const SPECTRUM_CAPTURES: [usize; 4] = [1, 4, 16, 64];

/// The scales of the spectrum, in dB to the division. Finer would show
/// nothing: a capture is of eight bits, 48 dB from its largest sine to a
/// step.
pub const SPECTRUM_DB_PER_DIV: [f32; 3] = [5.0, 10.0, 20.0];

pub(super) fn spectrum_captures_label(captures: usize) -> String {
    match captures {
        0 | 1 => "Off".to_owned(),
        captures => format!("{captures} captures"),
    }
}

/// What the peak of a spectrum and the readings of its markers are of,
/// whatever the capture: the settings, what the spectrum is made of, of
/// how many captures it is the mean, and where the markers are if they
/// are on.
#[derive(Clone, PartialEq)]
pub(super) struct PeakOf {
    settings: Settings,
    made_of: SpectrumOf,
    captures: usize,
    window: Window,
    markers: Option<Option<[f64; 2]>>,
}

/// How far a marker of the spectrum reaches for a peak, in points.
const MARKER_REACH: f64 = 4.0;

/// What the markers of the spectrum read, as told: frequency and level in
/// `unit`; the levels of its cursors; and the frequencies the markers are
/// at while they follow the peak, for `To peak` to leave them there.
#[derive(Default)]
pub(super) struct SpectrumMarks {
    pub(super) markers: [Option<(f64, f64)>; 2],
    pub(super) following: Option<[f64; 2]>,
    pub(super) levels: Option<[f32; 2]>,
    pub(super) unit: &'static str,
}

/// Where the cursors of levels are until they are put somewhere, with
/// `bottom` at the bottom of the graph.
fn levels_unplaced(bottom: f32, db_per_div: f32) -> [f32; 2] {
    [
        bottom + (V_DIVS - 2.0) * db_per_div,
        bottom + (V_DIVS - 5.0) * db_per_div,
    ]
}

impl ScopeApp {
    /// The spectrum of one of the traces, and its highest peak.
    pub(super) fn spectrum_view(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        math: Option<&Math>,
        state: &str,
        state_color: Color32,
    ) {
        let db_per_div = self.spectrum_db_per_div;

        // Out of `self` while `source` has the traces of it.
        let mut average = std::mem::take(&mut self.spectrum_average);
        let mut averaged = self.spectrum_averaged;
        let mut single = self.spectrum_single.take();

        // Of what there is, if what was chosen is not there.
        let source = if self.spectrum_of == MATH_CHANNEL {
            math.map(|math| (&math.trace, math.per_div, math.unit))
        } else {
            None
        }
        .or_else(|| {
            let trace = self
                .trace_of(self.spectrum_of)
                .or_else(|| self.traces.first())?;
            Some((trace, self.volts_of(trace.channel).per_div, "V"))
        });
        let too_fast = source.is_some_and(|(trace, _, _)| trace.is_band());
        let time_scale = self.settings.time_scale.secs_per_div();
        let of_capture = |(trace, per_div, _): (&Trace, f32, &str)| {
            // It would be that of the band, not of the signal.
            if trace.is_band() {
                return None;
            }
            let (even, samples_per_div) = trace.even();
            let values: Vec<f32> = even.iter().map(|div| div * per_div).collect();
            analysis::spectrum(
                &values,
                samples_per_div as f64 / time_scale,
                self.spectrum_window,
            )
        };
        let spectrum = if self.spectrum_captures <= 1 {
            average.clear();
            averaged = None;
            // Worked out once for a capture, not each time it is drawn.
            source.and_then(|source| {
                let made_of = (source.0.channel, source.1.to_bits(), self.math);
                let key = (self.captures, made_of, time_scale.to_bits());
                if let Some((kept, spectrum)) = &single
                    && *kept == key
                    && spectrum.window == self.spectrum_window
                {
                    return Some(spectrum.clone());
                }
                let spectrum = of_capture(source)?;
                single = Some((key, spectrum.clone()));
                Some(spectrum)
            })
        } else if let Some(source) = source {
            // Each capture goes into the mean once, however often it is
            // drawn: one that came together with the next is not drawn and
            // left out. The mean is of one thing, and not of what was before
            // another view was shown: that forgets `spectrum_averaged`.
            let made_of = (source.0.channel, source.1.to_bits(), self.math);
            let (last, last_made_of) = averaged.unzip();
            let new = last != Some(self.captures);
            // Nor of what another window made.
            let other = last_made_of != Some(made_of)
                || (average.count() > 0 && average.window() != self.spectrum_window);
            if other {
                average.clear();
            }
            if (new || other)
                && let Some(spectrum) = of_capture(source)
            {
                average.add(&spectrum, self.spectrum_captures);
            }
            averaged = Some((self.captures, made_of));
            average.spectrum().filter(|_| !too_fast)
        } else {
            None
        };
        let average_count = average.count();

        let mut lines = Vec::new();
        let mut mark = None;
        let mut x_labels = Vec::new();
        let mut y_labels = Vec::new();
        let mut caption = "Spectrum".to_owned();
        // The unit of the levels, what the spectrum is of and its peak.
        let mut peak = None;
        let mut drawn_top = None;
        // Where the markers and the cursors of levels are on the graph, and
        // what each marker reads there; the span and the bottom of it.
        let mut markers = None;
        let mut marked = [None; 2];
        let mut readings = [None; 2];
        let mut cursors_level = None;
        let mut graph = None;
        let mut levels_in = "dB";
        if let (Some((trace, per_div, unit)), Some(spectrum)) = (source, &spectrum) {
            let name = if trace.channel == MATH_CHANNEL {
                "Math".to_owned()
            } else {
                format!("CH{}", trace.channel)
            };
            // dB of one volt RMS only if it is volts.
            let db = if unit == "V" { "dBV" } else { "dB" };
            // The largest sine the screen takes, four divisions of
            // amplitude, is to stay below the top.
            let full = 20.0 * (V_DIVS / 2.0 * per_div * std::f32::consts::FRAC_1_SQRT_2).log10();
            let top = self
                .spectrum_ref
                .unwrap_or((full / db_per_div).ceil() * db_per_div);
            drawn_top = Some(top);
            let bottom = top - V_DIVS * db_per_div;
            let span = spectrum.step * (spectrum.db.len() - 1) as f64;
            let x_of = |frequency: f64| (frequency / span) as f32 * H_DIVS;
            let y_of = |level: f32| (level - bottom) / db_per_div;

            lines.push(GraphLine {
                color: self.live(screen::color_of(trace.channel)),
                points: spectrum
                    .db
                    .iter()
                    .enumerate()
                    .map(|(bin, &level)| [x_of(bin as f64 * spectrum.step), y_of(level).max(0.0)])
                    .collect(),
            });
            for div in (0..=H_DIVS as usize).step_by(2) {
                let frequency = span * div as f64 / H_DIVS as f64;
                let label = if div == 0 {
                    "0 Hz".to_owned()
                } else {
                    format_si(frequency, "Hz")
                };
                x_labels.push((div as f32, label));
            }
            for div in 0..=V_DIVS as usize {
                let level = bottom + div as f32 * db_per_div;
                y_labels.push((div as f32, format!("{:.0}", level)));
            }
            caption = format!(
                "Spectrum of {}    {} dB/div, in {}    {}",
                name,
                db_per_div,
                db,
                format_si(
                    spectrum.step * spectrum.db.len().saturating_sub(1) as f64 * 2.0,
                    "Sa/s"
                ),
            );
            if self.spectrum_captures > 1 {
                caption += &format!(
                    "    average of {} of {} captures",
                    average_count, self.spectrum_captures
                );
            }
            if let Some((frequency, level)) = spectrum.peak {
                mark = Some([x_of(frequency), y_of(level)]);
            }
            // Markers not put anywhere are on the peak and on twice its
            // frequency, where its second harmonic is.
            let unplaced = match spectrum.peak {
                Some((frequency, _)) => [frequency, (2.0 * frequency).min(span)],
                None => [span / 4.0, span / 2.0],
            };
            graph = Some((span, bottom, unplaced));
            levels_in = db;
            if self.cursors_time_on {
                let places = self.spectrum_markers.unwrap_or(unplaced);
                // A marker holds onto the highest level within a few
                // points of it.
                let points_per_div = (size.x - 70.0).max(1.0) / H_DIVS;
                for (idx, place) in places.into_iter().enumerate() {
                    let at = place.clamp(0.0, span);
                    let apart = (x_of(at + spectrum.step) - x_of(at)) * points_per_div;
                    let reach = (MARKER_REACH / apart as f64).floor() as usize;
                    readings[idx] = spectrum.peak_near(at, reach);
                    marked[idx] = readings[idx]
                        .map(|(frequency, level)| [x_of(frequency), y_of(level).max(0.0)]);
                }
                markers = Some(places.map(|place| x_of(place.min(span))));
            }
            if self.cursors_level_on {
                let levels = self
                    .spectrum_levels
                    .unwrap_or(levels_unplaced(bottom, db_per_div));
                cursors_level = Some(levels.map(|level| (level - bottom) / db_per_div));
            }
            let made_of = (trace.channel, per_div.to_bits(), self.math);
            peak = Some((db, made_of, spectrum.peak));
        }

        if let Some(top) = drawn_top {
            self.spectrum_top = top;
        }
        self.spectrum_average = average;
        self.spectrum_averaged = averaged;
        self.spectrum_single = single;

        // Told as the measurements are, three times a second: the mark on
        // the graph stays with the line drawn.
        let told = peak.and_then(|(db, made_of, peak)| {
            let of = (
                self.captures,
                PeakOf {
                    settings: self.settings.clone(),
                    made_of,
                    captures: self.spectrum_captures,
                    window: self.spectrum_window,
                    markers: self.cursors_time_on.then_some(self.spectrum_markers),
                },
            );
            if self.peak_readout_of.as_ref() != Some(&of) {
                if self
                    .peak_readout_of
                    .as_ref()
                    .is_none_or(|(_, peak_of)| *peak_of != of.1)
                {
                    self.peak_readout.clear();
                }
                // The peak, then what each marker reads.
                let values = [peak, readings[0], readings[1]]
                    .into_iter()
                    .flat_map(|reading| match reading {
                        Some((frequency, level)) => [Some(frequency), Some(level as f64)],
                        None => [None, None],
                    })
                    .collect();
                self.peak_readout.add(vec![(made_of.0, values)]);
                self.peak_readout_of = Some(of);
            }
            if let Some(due) = self.peak_readout.update(Instant::now()) {
                ui.ctx().request_repaint_after(due);
            }
            let values = self.peak_readout.row(made_of.0)?;
            let reads = |at: usize| {
                self.cursors_time_on
                    .then_some((values[at]?, values[at + 1]?))
            };
            self.spectrum_marks.markers = [reads(2), reads(4)];
            self.spectrum_marks.unit = db;
            Some(format!(
                "Peak {}   {:.1} {}",
                format_si(values[0]?, "Hz"),
                values[1]?,
                db
            ))
        });

        let action = screen::show_graph(
            ui,
            size,
            &Graph {
                h_divs: H_DIVS as usize,
                v_divs: V_DIVS as usize,
                square: false,
                axes: false,
                lines: &lines,
                mark,
                mark_label: told.as_deref(),
                x_labels: &x_labels,
                y_labels: &y_labels,
                message: lines.is_empty().then_some(if too_fast {
                    "The signal is too fast for this time base. Choose a faster time base."
                } else {
                    "No data captured yet."
                }),
                caption: &caption,
                state,
                state_color,
                levels_movable: !lines.is_empty(),
                markers,
                marked,
                cursors_level,
            },
        );
        if told.is_none() {
            self.spectrum_marks.markers = [None, None];
        }
        self.spectrum_marks.following = graph.map(|(_, _, unplaced)| unplaced);
        self.spectrum_marks.levels = cursors_level.and_then(|_| {
            let (_, bottom, _) = graph?;
            Some(
                self.spectrum_levels
                    .unwrap_or(levels_unplaced(bottom, db_per_div)),
            )
        });
        // Dragged: put where they were dragged to, and the other where it
        // is shown.
        if let Some((span, bottom, unplaced)) = graph {
            if let Some((idx, div)) = action.marker {
                let mut places = self.spectrum_markers.unwrap_or(unplaced);
                places[idx] = (div / H_DIVS) as f64 * span;
                self.spectrum_markers = Some(places);
            }
            if let Some((idx, div)) = action.cursor_level {
                let mut levels = self
                    .spectrum_levels
                    .unwrap_or(levels_unplaced(bottom, db_per_div));
                levels[idx] = bottom + div * db_per_div;
                self.spectrum_levels = Some(levels);
            }
        }
        if action.over {
            self.turned = Some(Turned::TimeBase);
        }
        // Under the pointer: the frequency and the level.
        if let (Some([x, y]), Some((span, bottom, _))) = (action.pointer, graph) {
            self.pointed.push((
                super::IDLE_COLOR,
                format!(
                    "f {}   {:.1} {}",
                    format_si((x / H_DIVS) as f64 * span, "Hz"),
                    bottom + y * db_per_div,
                    levels_in
                ),
            ));
        }
        // The levels are dragged in steps of a division, from where they
        // were when that began; a double click has them fit the trace.
        match action.levels {
            Some(Some(divs)) => {
                let from = *self.spectrum_drag_from.get_or_insert(self.spectrum_top);
                self.spectrum_ref = Some(from - divs.round() * db_per_div);
            }
            Some(None) => {
                self.spectrum_ref = None;
                self.spectrum_drag_from = None;
            }
            None => self.spectrum_drag_from = None,
        }
    }

    /// What there is to choose for the spectrum.
    pub(super) fn spectrum_choices(&mut self, ui: &mut egui::Ui) {
        ui.label("Source");
        ui.selectable_value(&mut self.spectrum_of, 1, "CH1");
        ui.selectable_value(&mut self.spectrum_of, 2, "CH2");
        if self.math != MathOp::Off {
            ui.selectable_value(&mut self.spectrum_of, MATH_CHANNEL, "Math");
        }
        ui.separator();
        ui.label("Average");
        egui::ComboBox::from_id_salt("spectrum_captures")
            .selected_text(spectrum_captures_label(self.spectrum_captures))
            .show_ui(ui, |ui| {
                for captures in SPECTRUM_CAPTURES {
                    ui.selectable_value(
                        &mut self.spectrum_captures,
                        captures,
                        spectrum_captures_label(captures),
                    );
                }
            })
            .response
            .on_hover_text("Average the spectra of this many recent captures.");
        ui.separator();
        ui.label("Window");
        egui::ComboBox::from_id_salt("spectrum_window")
            .width(96.0)
            .selected_text(self.spectrum_window.label())
            .show_ui(ui, |ui| {
                for window in Window::ALL {
                    ui.selectable_value(&mut self.spectrum_window, window, window.label())
                        .on_hover_text(window.hint());
                }
            })
            .response
            .on_hover_text(self.spectrum_window.hint());
        ui.separator();
        // Its unit tells what it is: no label, to keep the row short.
        egui::ComboBox::from_id_salt("spectrum_db_per_div")
            .width(64.0)
            .selected_text(format!("{} dB/div", self.spectrum_db_per_div))
            .show_ui(ui, |ui| {
                for db in SPECTRUM_DB_PER_DIV {
                    ui.selectable_value(&mut self.spectrum_db_per_div, db, format!("{db} dB/div"));
                }
            })
            .response
            .on_hover_text("Vertical scale of the spectrum.");
        ui.separator();
        let hint = "The level at the top of the graph. Auto sets it from the scale, just \
                    above a sine that fills the screen.";
        ui.label("Top").on_hover_text(hint);
        let mut auto = self.spectrum_ref.is_none();
        if ui.checkbox(&mut auto, "Auto").on_hover_text(hint).changed() {
            self.spectrum_ref = (!auto).then_some(self.spectrum_top);
        }
        if let Some(top) = &mut self.spectrum_ref {
            let step = self.spectrum_db_per_div as f64;
            ui.add(
                egui::DragValue::new(top)
                    .speed(step / 4.0)
                    .range(-200.0..=100.0)
                    .custom_formatter(|value, _| format!("{value:.0}"))
                    .custom_parser(|text| text.trim().parse().ok()),
            )
            .on_hover_text(hint);
        }
    }

    /// What the markers of the spectrum read, and how far apart they are.
    pub(super) fn marker_readout(&mut self, ui: &mut egui::Ui) {
        let marks = &self.spectrum_marks;
        let unit = marks.unit;
        for (idx, reading) in marks.markers.iter().enumerate() {
            match reading {
                Some((frequency, level)) => ui.label(format!(
                    "M{} {}  {level:.1} {unit}",
                    idx + 1,
                    format_si(*frequency, "Hz")
                )),
                None => ui.weak(format!("M{} —", idx + 1)),
            };
            ui.separator();
        }
        if let [Some((f1, l1)), Some((f2, l2))] = marks.markers {
            ui.label(format!("Δf {}", format_si(f2 - f1, "Hz")));
            ui.separator();
            ui.label(format!("ΔL {:.1} dB", l2 - l1));
            ui.separator();
        }
        // Pressed while the markers follow the peak. Dragging one puts
        // them somewhere, and so releases it.
        let follows = self.spectrum_markers.is_none();
        if ui
            .add_enabled(
                // With no spectrum there is nowhere to leave them.
                !follows || self.spectrum_marks.following.is_some(),
                egui::Button::new("To peak").selected(follows),
            )
            .on_hover_text(
                "Keep M1 on the highest peak and M2 on twice its frequency (the second \
                 harmonic).",
            )
            .clicked()
        {
            self.spectrum_markers = if follows {
                self.spectrum_marks.following
            } else {
                None
            };
        }
    }
}
