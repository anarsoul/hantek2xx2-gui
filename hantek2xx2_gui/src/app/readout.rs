//! The measurements: made of each capture, and their table below the
//! screen.

use std::ops::Range;
use std::time::Instant;

use eframe::egui::{self, Color32};

use crate::analysis::Math;
use crate::format::{format_math, format_si, format_volts};
use crate::measure::{self, Measure, Value};
use crate::screen::{self, CHANNEL_COLORS, MATH_CHANNEL};

use super::{ERROR_COLOR, ScopeApp};

/// As wide as what `format_volts` makes gets, with a sign and without one,
/// and what `format_math` makes of volts squared.
const WIDEST_VOLTS: &str = "-888 mV";

const WIDEST_VOLTS_POSITIVE: &str = "888 mV";

/// Of `Vpp` of a channel that clips.
const WIDEST_CLIPPED: &str = "> 888 mV";

const WIDEST_MATH: &str = "-88.8888 V²";

/// The same of `format_si` in hertz and in seconds.
const WIDEST_HZ: &str = "888.888 kHz";

const WIDEST_SECS: &str = "888.888 ms";

/// Of an edge that is too fast to measure.
const WIDEST_EDGE: &str = "< 888.888 ns";

/// In place of a measurement there is none of.
const NO_VALUE: &str = "—";

/// Told at the name of a row whose channel clips.
const CLIPPED_HINT: &str = "The signal exceeds the range the device captures at this scale and \
     position, so the measurement is clipped. Choose a larger V/div or move the trace.";

/// Room between the columns of the measurements.
const READOUT_GAP: f32 = 12.0;

/// As wide as the text of a measurement of a channel gets.
fn widest(measure: Measure) -> &'static str {
    match measure {
        Measure::Vpp => WIDEST_CLIPPED,
        Measure::Rms | Measure::AcRms => WIDEST_VOLTS_POSITIVE,
        Measure::Mean | Measure::Min | Measure::Max => WIDEST_VOLTS,
        Measure::Freq => WIDEST_HZ,
        Measure::Period | Measure::HighWidth | Measure::LowWidth => WIDEST_SECS,
        Measure::Duty => "100.0 %",
        Measure::Rise | Measure::Fall => WIDEST_EDGE,
    }
}

/// The text of a measurement of a row, if it has a value, of a trace with
/// a sample every `secs_per_sample`.
fn measured(measure: Measure, values: &[Option<f64>], secs_per_sample: f64) -> Option<String> {
    let volts = |value: Value| value.of(values).map(|v| format_volts(v as f32));
    // What took less than two samples was not measured: the samples are
    // too far apart to tell.
    let edge = |value: Value| {
        let least = 2.0 * secs_per_sample;
        value.of(values).map(|secs| {
            if secs < least {
                format!("< {}", format_si(least, "s"))
            } else {
                format_si(secs, "s")
            }
        })
    };
    let period = Value::Period.of(values);
    let duty = Value::Duty.of(values);
    match measure {
        Measure::Vpp => volts(Value::Pp),
        Measure::Mean => volts(Value::Mean),
        Measure::Min => volts(Value::Min),
        Measure::Max => volts(Value::Max),
        Measure::Rms => volts(Value::Rms),
        Measure::AcRms => volts(Value::AcRms),
        // Of the mean period: the mean of frequencies is not the
        // frequency of it.
        Measure::Freq => period.map(|period| format_si(1.0 / period, "Hz")),
        Measure::Period => period.map(|period| format_si(period, "s")),
        Measure::Duty => duty.map(|duty| format!("{:.1} %", duty * 100.0)),
        Measure::HighWidth => period
            .zip(duty)
            .map(|(period, duty)| format_si(period * duty, "s")),
        Measure::LowWidth => period
            .zip(duty)
            .map(|(period, duty)| format_si(period * (1.0 - duty), "s")),
        Measure::Rise => edge(Value::Rise),
        Measure::Fall => edge(Value::Fall),
    }
}

/// Why a measurement of a row has no value, if it is known.
fn needs(measure: Measure, values: &[Option<f64>]) -> Option<&'static str> {
    match measure {
        Measure::Freq
        | Measure::Period
        | Measure::Duty
        | Measure::HighWidth
        | Measure::LowWidth => Value::Period
            .of(values)
            .is_none()
            .then_some("Needs at least one full period of the signal on screen."),
        Measure::Rise => Value::Rise
            .of(values)
            .is_none()
            .then_some("Needs a complete rising edge on screen, from base to top."),
        Measure::Fall => Value::Fall
            .of(values)
            .is_none()
            .then_some("Needs a complete falling edge on screen, from top to base."),
        _ => None,
    }
}

/// The table of the measurements as it is laid out.
pub(super) struct ReadoutTable {
    /// The channel numbers of its rows: the channels, then the math trace.
    rows: Vec<usize>,
    /// The width of the names of the rows.
    label: f32,
    /// The width of the column of each measurement shown.
    columns: Vec<f32>,
    /// The columns that are side by side, a block below the one before.
    blocks: Vec<Range<usize>>,
}

impl ScopeApp {
    /// Adds the measurements of a capture that is new, or of the last one
    /// at settings that are, to what is shown.
    pub(super) fn measure(&mut self, ctx: &egui::Context, math: Option<&Math>) {
        let of = (self.captures, self.settings.clone(), self.math);
        if !self.measures_on {
            // Nothing is made that is not shown; shown again, they are of
            // the capture that is there.
            self.readout.clear();
            self.readout_of = None;
            return;
        }
        if self.traces_stale() {
            // Not in the units shown, until the next capture.
            self.readout.clear();
            self.readout_of = None;
        } else if self.readout_of.as_ref() != Some(&of) {
            if self
                .readout_of
                .as_ref()
                .is_none_or(|(_, settings, math)| (settings, *math) != (&of.1, of.2))
            {
                self.readout.clear();
            }
            self.readout.add(measure::rows(
                &self.traces,
                |channel| self.volts_of(channel),
                self.settings.time_scale.secs_per_div(),
                math,
                self.smooth,
            ));
            self.readout_of = Some(of);
        }
        // Drawn again when it is due, whether captures come or not.
        if let Some(due) = self.readout.update(Instant::now()) {
            ctx.request_repaint_after(due);
        }
    }

    /// What the table of the measurements is: the rows, of the channels
    /// and the math trace, and the widths of its columns, the first that of
    /// the names of the rows; and the columns in each block, as many as fit
    /// `width` side by side. A block that does not fit goes below the one
    /// before. All of it as wide as the values get, not as they are: the
    /// table is not to change with each capture.
    pub(super) fn readout_table(
        &self,
        ui: &egui::Ui,
        math: Option<&Math>,
        width: f32,
    ) -> ReadoutTable {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let width_of = |text: &str| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
                .size()
                .x
        };
        let mut rows: Vec<usize> = self.traces.iter().map(|trace| trace.channel).collect();
        if math.is_some() {
            rows.push(MATH_CHANNEL);
        }
        let label = ["CH1", "CH2", "M"]
            .into_iter()
            .map(width_of)
            .fold(0.0, f32::max);
        let math_widest = math.map(|math| {
            if math.unit == "V" {
                WIDEST_VOLTS
            } else {
                WIDEST_MATH
            }
        });
        let columns: Vec<f32> = self
            .measures
            .iter()
            .map(|&measure| {
                let mut widest = width_of(measure.label()).max(width_of(widest(measure)));
                if let Some(math_widest) = math_widest.filter(|_| measure.of_math().is_some()) {
                    widest = widest.max(width_of(math_widest));
                }
                widest + READOUT_GAP
            })
            .collect();
        let spacing = ui.spacing().item_spacing.x;
        let mut blocks: Vec<Range<usize>> = Vec::new();
        let mut used = label + spacing;
        for (idx, column) in columns.iter().enumerate() {
            match blocks.last_mut() {
                Some(block) if used + column + spacing <= width => block.end = idx + 1,
                _ => {
                    blocks.push(idx..idx + 1);
                    used = label + spacing;
                }
            }
            used += column + spacing;
        }
        ReadoutTable {
            rows,
            label,
            columns,
            blocks,
        }
    }

    /// How many lines the measurements take.
    pub(super) fn readout_lines(&self, table: &ReadoutTable) -> usize {
        if !self.measures_on {
            return 0;
        }
        if self.traces.is_empty() || table.blocks.is_empty() {
            return 1;
        }
        table
            .blocks
            .iter()
            .map(|block| 1 + self.block_rows(table, block).count())
            .sum()
    }

    /// The rows of a block of the table: not that of the math trace if it
    /// has none of the measurements there.
    fn block_rows<'a>(
        &self,
        table: &'a ReadoutTable,
        block: &Range<usize>,
    ) -> impl Iterator<Item = usize> + 'a {
        let math = self.measures[block.clone()]
            .iter()
            .any(|measure| measure.of_math().is_some());
        table
            .rows
            .iter()
            .copied()
            .filter(move |row| *row != MATH_CHANNEL || math)
    }

    /// The measurements as `measure` has them shown: a table with a column
    /// for each, a row for each trace.
    pub(super) fn readout(&self, ui: &mut egui::Ui, math: Option<&Math>, table: &ReadoutTable) {
        if !self.measures_on {
            return;
        }
        if self.traces.is_empty() {
            ui.weak("No data captured yet.");
            return;
        }
        if table.blocks.is_empty() {
            ui.weak("No measurements selected. Choose them in the Measure menu.");
            return;
        }
        let font = egui::TextStyle::Body.resolve(ui.style());
        let height = ui.spacing().interact_size.y;
        let text_color = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();
        // A cell, the text at its right: a value that gets longer or
        // shorter from one capture to the next, a sign coming and going,
        // is not to move its last digits.
        let cell = |ui: &mut egui::Ui, width: f32, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
            ui.painter().text(
                rect.right_center(),
                egui::Align2::RIGHT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        let label = |ui: &mut egui::Ui, text: &str, color: Color32| {
            let (rect, response) =
                ui.allocate_exact_size(egui::vec2(table.label, height), egui::Sense::hover());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                text,
                font.clone(),
                color,
            );
            response
        };
        // The math trace is of both channels: off if either is.
        let clips = |row: usize| match row {
            MATH_CHANNEL => self.traces.iter().any(|trace| trace.clipped),
            channel => self.trace_of(channel).is_some_and(|trace| trace.clipped),
        };
        for block in &table.blocks {
            ui.horizontal(|ui| {
                label(ui, "", weak);
                for idx in block.clone() {
                    let measure = self.measures[idx];
                    cell(ui, table.columns[idx], measure.label(), weak)
                        .on_hover_text(measure.hint());
                }
            });
            for row in self.block_rows(table, block) {
                let Some(values) = self.readout.row(row) else {
                    // Its place is kept: the table is not to jump.
                    ui.allocate_space(egui::vec2(0.0, height));
                    continue;
                };
                let clipped = clips(row);
                let color_of = |measure: Measure| {
                    if clipped && measure.of_levels() {
                        ERROR_COLOR
                    } else {
                        text_color
                    }
                };
                ui.horizontal(|ui| {
                    let name = if row == MATH_CHANNEL {
                        label(ui, "M", screen::MATH_COLOR).on_hover_text(self.math.label())
                    } else {
                        label(ui, &format!("CH{row}"), CHANNEL_COLORS[row - 1])
                    };
                    if clipped {
                        name.on_hover_text(CLIPPED_HINT);
                    }
                    let secs_per_sample = self.trace_of(row).map_or(1.0, |trace| {
                        self.settings.time_scale.secs_per_div() / trace.per_div as f64
                    });
                    for idx in block.clone() {
                        let measure = self.measures[idx];
                        let width = table.columns[idx];
                        if row == MATH_CHANNEL {
                            // Of the math trace, only its levels.
                            let value = measure.of_math().map(|value| {
                                value.of(values).map_or(NO_VALUE.to_owned(), |v| {
                                    format_math(v as f32, math.map_or("V", |math| math.unit))
                                })
                            });
                            let value = value.as_deref().unwrap_or("");
                            cell(ui, width, value, color_of(measure));
                            continue;
                        }
                        let value =
                            measured(measure, values, secs_per_sample).map(|value| match measure {
                                Measure::Vpp if clipped => format!("> {value}"),
                                _ => value,
                            });
                        let value = value.as_deref().unwrap_or(NO_VALUE);
                        let response = cell(ui, width, value, color_of(measure));
                        if let Some(needs) = needs(measure, values) {
                            response.on_hover_text(needs);
                        }
                    }
                });
            }
        }
    }

    /// The menu of what the rows of the traces show.
    pub(super) fn measure_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Measure", |ui| {
            for measure in Measure::ALL {
                let mut on = self.measures.contains(&measure);
                if ui
                    .checkbox(&mut on, measure.label())
                    .on_hover_text(measure.hint())
                    .changed()
                {
                    self.measures = Measure::ALL
                        .into_iter()
                        .filter(|of| {
                            if *of == measure {
                                on
                            } else {
                                self.measures.contains(of)
                            }
                        })
                        .collect();
                }
            }
        })
        .response
        .on_hover_text("Choose the measurements shown for each trace.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_of_a_period() {
        // 2 ms, high a quarter of it.
        let mut values = vec![None; 10];
        values[Value::Period as usize] = Some(2e-3);
        values[Value::Duty as usize] = Some(0.25);
        let told = |measure| measured(measure, &values, 1e-6).unwrap();
        assert_eq!(told(Measure::HighWidth), "500.0 µs");
        assert_eq!(told(Measure::LowWidth), "1.500 ms");
        assert_eq!(told(Measure::Freq), "500.0 Hz");
        // Without a period, none of them, and the reason.
        let none = vec![None; 10];
        assert_eq!(measured(Measure::HighWidth, &none, 1e-6), None);
        assert!(needs(Measure::LowWidth, &none).is_some());
        assert!(needs(Measure::LowWidth, &values).is_none());
    }

    #[test]
    fn edges_as_they_are_told() {
        // A sample every 4 ns: what took less than 8 ns was not measured.
        let mut values = vec![None; 10];
        values[Value::Rise as usize] = Some(5e-9);
        values[Value::Fall as usize] = Some(20e-9);
        let told = |measure| measured(measure, &values, 4e-9).unwrap();
        assert_eq!(told(Measure::Rise), "< 8.000 ns");
        assert_eq!(told(Measure::Fall), "20.00 ns");
        assert!(told(Measure::Rise).len() <= WIDEST_EDGE.len());
        assert!(needs(Measure::Rise, &values).is_none());
        assert!(needs(Measure::Rise, &[]).is_some());
    }
}
