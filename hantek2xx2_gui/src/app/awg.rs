//! The `Generator` tab: its controls, the tables of the arbitrary
//! waveform, and the picture of what they make.

use std::path::PathBuf;

use crate::cfg::AwgType;
use crate::settings::AWG_MAX_LEVEL;
use eframe::egui;
use hantek2xx2_lib::instrument::arbitrary::{self, SAMPLES, SLOTS};

use crate::device::{Arbitrary, Command};
use crate::export::{self, Opened};
use crate::format::{format_si, format_volts};
use crate::screen;
use crate::screen::Waveform;
use crate::settings::Action;

use super::{ERROR_COLOR, IDLE_COLOR, Link, OK_COLOR, ScopeApp, frequency_control, grid, section};

fn awg_type_label(waveform: &AwgType) -> &'static str {
    match waveform {
        AwgType::Square => "Square",
        AwgType::Ramp => "Ramp",
        AwgType::Sin => "Sine",
        AwgType::Trap => "Trapezoid",
        AwgType::Arb => "Arbitrary",
        AwgType::Arb1 => "Arb 1",
        AwgType::Arb2 => "Arb 2",
        AwgType::Arb3 => "Arb 3",
        AwgType::Arb4 => "Arb 4",
    }
}

/// What is known here of the tables of the arbitrary waveform.
#[derive(Default)]
pub(super) struct Tables {
    /// As the device told them; `None` until it did.
    read: Option<Arbitrary>,
    /// The device has told them since the last change was sent.
    pub(super) fresh: bool,
    /// How many changes were sent when the last one of the tables was:
    /// what was read after fewer has the tables of before it.
    sent: crate::device::Applied,
}

impl Tables {
    /// Takes over what the device told after `applied` changes, unless a
    /// change of the tables was sent since. Other changes sent since do
    /// not matter: they leave the tables alone, and the worker does not
    /// read the tables again after them.
    pub(super) fn take(&mut self, read: Arbitrary, applied: crate::device::Applied) {
        if self.read.is_none() || applied >= self.sent {
            self.read = Some(read);
            self.fresh = true;
        }
    }

    /// Whether the device has told them.
    pub(super) fn known(&self) -> bool {
        self.read.is_some()
    }

    /// The loaded table, empty if there is none.
    pub(super) fn loaded(&self) -> Option<&[u16]> {
        self.read.as_ref().map(|read| read.loaded.as_slice())
    }

    /// The table that a slot, 1 to 4, plays: the one saved in it, or
    /// its built-in shape.
    pub(super) fn slot(&self, slot: usize) -> Option<&[u16]> {
        self.read
            .as_ref()
            .map(|read| read.slots[slot - 1].as_slice())
    }

    /// How many codes the table saved in a slot, 1 to 4, has: 0 if it
    /// plays its built-in shape.
    pub(super) fn saved(&self, slot: usize) -> Option<usize> {
        self.read.as_ref().map(|read| read.saved[slot - 1])
    }

    /// Whether a table is loaded.
    pub(super) fn has_loaded(&self) -> bool {
        self.loaded().is_some_and(|table| !table.is_empty())
    }

    /// Before a change of the tables is sent, as change number `applies`.
    pub(super) fn sending(&mut self, applies: crate::device::Applied) {
        self.fresh = false;
        self.sent = applies;
    }

    /// The period of an arbitrary waveform as the device plays it, levels
    /// from -1 to 1, or why it is not known here.
    pub(super) fn shape(&self, waveform: &AwgType) -> Result<Vec<f64>, &'static str> {
        // A slot always has a table: the device tells its built-in shape
        // as one.
        let table = match waveform.waveform().slot() {
            None => self.loaded(),
            Some(slot) => self.slot(slot),
        };
        match table {
            None => Err("The device has not reported its arbitrary waveforms yet."),
            Some([]) => Err("No arbitrary waveform is loaded. Open a file to load one."),
            Some(table) => Ok(arbitrary::table_shape(table)),
        }
    }
}

/// What a slot of the arbitrary waveform holds.
fn slot_text(points: usize) -> String {
    match points {
        0 => "Built-in".to_owned(),
        points => format!("Saved, {points} points"),
    }
}

impl ScopeApp {
    pub(super) fn awg_controls(&mut self, ui: &mut egui::Ui) {
        let connected = self.connected();
        // Until the device has told its settings there is nothing to change.
        let known = !connected || self.awg_applied.is_some();
        let mut output = None;

        section(ui, "Output", None, |ui| {
            ui.add_enabled_ui(connected, |ui| {
                ui.horizontal(|ui| {
                    for (on, label) in [(true, "On"), (false, "Off")] {
                        let selected = self.awg_output == Some(on);
                        if ui
                            .add(
                                egui::Button::new(label)
                                    .selected(selected)
                                    .min_size(egui::vec2(64.0, 0.0)),
                            )
                            .clicked()
                        {
                            output = Some(on);
                        }
                    }
                });
            });
        });

        let awg = &mut self.awg;
        let tables = &self.tables;
        section(ui, "Waveform", None, |ui| {
            ui.add_enabled_ui(known, |ui| {
                grid(ui, "awg", |ui| {
                    ui.label("Shape");
                    egui::ComboBox::from_id_salt("awg_type")
                        .width(150.0)
                        .selected_text(awg_type_label(&awg.waveform))
                        .show_ui(ui, |ui| {
                            for option in AwgType::my_iter() {
                                let text = awg_type_label(&option);
                                // It plays nothing without a table.
                                let can = option != AwgType::Arb || tables.has_loaded();
                                ui.add_enabled_ui(can, |ui| {
                                    ui.selectable_value(&mut awg.waveform, option, text)
                                        .on_disabled_hover_text(
                                            "Load an arbitrary waveform first: Open, or Recall \
                                             of a slot.",
                                        );
                                });
                            }
                        });
                    ui.end_row();

                    let max = awg.waveform.max_frequency();
                    ui.label("Frequency");
                    frequency_control(ui, &mut awg.frequency_hz, max);
                    ui.end_row();

                    ui.label("");
                    ui.weak(format!(
                        "{}, up to {}",
                        format_si(awg.frequency_hz as f64, "Hz"),
                        format_si(max as f64, "Hz"),
                    ));
                    ui.end_row();

                    // Amplitude and offset share what the output can do.
                    // The amplitude is the peak-to-peak voltage, as on
                    // the device's screen.
                    let room = 2.0 * (AWG_MAX_LEVEL - awg.offset_v.abs());
                    ui.label("Amplitude");
                    ui.add(
                        egui::DragValue::new(&mut awg.amplitude_vpp)
                            .range(0.0..=room)
                            .speed(0.01)
                            .fixed_decimals(3)
                            .suffix(" Vpp"),
                    );
                    ui.end_row();

                    let room = AWG_MAX_LEVEL - awg.amplitude_vpp / 2.0;
                    ui.label("Offset");
                    ui.add(
                        egui::DragValue::new(&mut awg.offset_v)
                            .range(-room..=room)
                            .speed(0.01)
                            .fixed_decimals(3)
                            .suffix(" V"),
                    );
                    ui.end_row();

                    fn part(value: &mut u8, max: u8) -> egui::Slider<'_> {
                        egui::Slider::new(value, 0..=max).suffix(" %")
                    }
                    match awg.waveform {
                        AwgType::Square => {
                            ui.label("Duty");
                            ui.add(part(&mut awg.duty_square, 100));
                            ui.end_row();
                        }
                        AwgType::Ramp => {
                            ui.label("Rise");
                            ui.add(part(&mut awg.duty_ramp, 100));
                            ui.end_row();
                        }
                        AwgType::Trap => {
                            // The parts make up a period.
                            let (rise, high, fall) = (awg.trap_rise, awg.trap_high, awg.trap_fall);
                            ui.label("Rise");
                            ui.add(part(&mut awg.trap_rise, 100 - high - fall));
                            ui.end_row();
                            ui.label("High");
                            ui.add(part(&mut awg.trap_high, 100 - rise - fall));
                            ui.end_row();
                            ui.label("Fall");
                            ui.add(part(&mut awg.trap_fall, 100 - rise - high));
                            ui.end_row();
                            ui.label("Low");
                            ui.label(format!("{} %", awg.trap_low()));
                            ui.end_row();
                        }
                        _ => {}
                    }
                });
            });
            ui.add_space(4.0);
            ui.weak(format!(
                "The amplitude is the peak-to-peak voltage. The output stays within ±{} V: \
                 half the amplitude plus the offset cannot exceed it.",
                AWG_MAX_LEVEL
            ));
        });
        awg.limit();

        if let Some(on) = output {
            self.set_awg_output(on);
        }

        self.arbitrary_controls(ui, known && self.tables.known());
    }

    /// The loaded table of the arbitrary waveform and the slots of the
    /// device that keep tables.
    fn arbitrary_controls(&mut self, ui: &mut egui::Ui, known: bool) {
        enum Do {
            Open,
            SaveFile,
            Save(usize),
            Recall(usize),
            Clear(usize),
        }
        let mut what = None;
        let tables = &self.tables;
        let busy = self.saving || self.opening;
        section(ui, "Arbitrary waveform", None, |ui| {
            ui.add_enabled_ui(known, |ui| {
                grid(ui, "arbitrary", |ui| {
                    ui.label("Loaded");
                    ui.label(match tables.loaded() {
                        Some([]) => "None".to_owned(),
                        Some(table) => format!("{} points", table.len()),
                        None => String::new(),
                    });
                    ui.end_row();

                    ui.label("");
                    ui.horizontal(|ui| {
                        let open = ui.add_enabled(!busy, egui::Button::new("Open…"));
                        if open
                            .on_hover_text(
                                "Load a table from a file into Arbitrary: 2 to 1024 codes \
                                 from 0 to 4095, separated by commas or line breaks. 0 is the \
                                 offset less half the amplitude, 4095 the offset plus half \
                                 the amplitude.",
                            )
                            .clicked()
                        {
                            what = Some(Do::Open);
                        }
                        let save = ui.add_enabled(
                            !busy && tables.has_loaded(),
                            egui::Button::new("Save as…"),
                        );
                        if save
                            .on_hover_text("Save the loaded table to a file.")
                            .clicked()
                        {
                            what = Some(Do::SaveFile);
                        }
                    });
                    ui.end_row();

                    for slot in 1..=SLOTS {
                        let points = tables.saved(slot).unwrap_or(0);
                        ui.label(format!("Arb {slot}"));
                        ui.label(slot_text(points));
                        ui.end_row();
                        ui.label("");
                        ui.horizontal(|ui| {
                            let save = ui
                                .add_enabled(tables.has_loaded(), egui::Button::new("Save"))
                                .on_hover_text(format!(
                                    "Save the loaded table in slot {slot}, in place of what \
                                     it holds. Arb {slot} then plays it, also after the device \
                                     is turned off."
                                ));
                            if save.clicked() {
                                what = Some(Do::Save(slot));
                            }
                            let recall = ui
                                .add_enabled(points > 0, egui::Button::new("Recall"))
                                .on_hover_text(format!(
                                    "Load the table of slot {slot} into Arbitrary, in place of \
                                     the loaded one."
                                ));
                            if recall.clicked() {
                                what = Some(Do::Recall(slot));
                            }
                            let clear = ui
                                .add_enabled(points > 0, egui::Button::new("Clear"))
                                .on_hover_text(format!(
                                    "Erase the table of slot {slot}: Arb {slot} plays its \
                                     built-in shape again."
                                ));
                            if clear.clicked() {
                                what = Some(Do::Clear(slot));
                            }
                        });
                        ui.end_row();
                    }
                });
            });
            ui.add_space(4.0);
            ui.weak(
                "The loaded table is lost when the device is turned off; the slots keep \
                 theirs.",
            );
        });

        let action: Action = match what {
            None => return,
            Some(Do::Open) => {
                self.opening = true;
                export::open_table(
                    self.export_dir.clone(),
                    self.table_files.0.clone(),
                    ui.ctx().clone(),
                );
                return;
            }
            Some(Do::SaveFile) => {
                if let Some(table) = self.tables.loaded() {
                    let text = export::table_csv(table);
                    self.save(ui.ctx(), text.into_bytes(), export::TABLE);
                }
                return;
            }
            Some(Do::Save(slot)) => Box::new(move |d| d.save_arbitrary(slot)),
            Some(Do::Recall(slot)) => Box::new(move |d| d.load_arbitrary(slot)),
            Some(Do::Clear(slot)) => Box::new(move |d| d.clear_arbitrary(slot)),
        };
        self.change_tables(action);
    }

    /// Sends what changes the tables of the arbitrary waveform: they are
    /// read again after it.
    pub(super) fn change_tables(&mut self, action: Action) {
        self.tables.sending(self.device.applies() + 1);
        self.device.send(Command::ApplyTables(vec![action]));
    }

    /// Loads a table into the arbitrary waveform.
    pub(super) fn load_table(&mut self, codes: Vec<u16>) {
        self.change_tables(Box::new(move |d| d.set_arbitrary(&codes)));
    }

    /// Takes a file of a table that was opened.
    pub(super) fn handle_table_files(&mut self) {
        while let Ok(opened) = self.table_files.1.try_recv() {
            self.opening = false;
            match opened_table(opened) {
                Ok(None) => {}
                Ok(Some((path, codes))) => {
                    self.export_dir = path.parent().map(PathBuf::from);
                    if self.connected() {
                        self.load_table(codes);
                        self.notice = Some(format!("Loaded {}", path.display()));
                    }
                }
                Err(message) => {
                    self.error = Some(format!("could not open the file: {message}"));
                }
            }
        }
    }

    /// Turns the output of the generator on or off.
    pub(super) fn set_awg_output(&mut self, on: bool) {
        self.awg_output = Some(on);
        self.device
            .send(Command::Apply(vec![Box::new(move |d| d.set_output(on))]));
    }

    /// What the generator is set to put out.
    pub(super) fn awg_view(&mut self, ui: &mut egui::Ui) {
        let awg = &self.awg;
        // That of an arbitrary waveform is known by its table.
        let samples = awg
            .waveform
            .is_arbitrary()
            .then(|| self.tables.shape(&awg.waveform));
        let unknown = match &samples {
            Some(Err(why)) => why,
            _ => "",
        };
        let shape = |phase: f32| match &samples {
            None => awg.shape(phase),
            Some(Ok(samples)) => {
                let at = ((phase * SAMPLES as f32) as usize).min(samples.len() - 1);
                Some(samples[at] as f32)
            }
            Some(Err(_)) => None,
        };
        let period = 1.0 / awg.frequency_hz.max(1) as f64;
        let caption = format!(
            "{}    {}    {} … {}",
            awg_type_label(&awg.waveform),
            format_si(awg.frequency_hz as f64, "Hz"),
            format_volts(awg.offset_v - awg.amplitude_vpp / 2.0),
            format_volts(awg.offset_v + awg.amplitude_vpp / 2.0),
        );
        let (state, state_color) = match (&self.link, self.awg_output) {
            (Link::Connected(_), Some(true)) => ("ON", OK_COLOR),
            (Link::Connected(_), Some(false)) => ("OFF", ERROR_COLOR),
            (Link::Connected(_), None) => ("", IDLE_COLOR),
            _ => ("OFFLINE", IDLE_COLOR),
        };
        let times = [
            "0".to_string(),
            format_si(period, "s"),
            format_si(2.0 * period, "s"),
        ];
        screen::show_waveform(
            ui,
            ui.available_size(),
            &Waveform {
                shape: &shape,
                amplitude: awg.amplitude_vpp / 2.0,
                offset: awg.offset_v,
                limit: AWG_MAX_LEVEL,
                times: &times,
                unknown,
                caption: &caption,
                state,
                state_color,
            },
        );
    }
}

/// A table from a file that was opened.
fn opened_table(opened: Opened) -> Result<Option<(PathBuf, Vec<u16>)>, String> {
    let Some((path, bytes)) = opened? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&bytes);
    let codes = export::parse_table(&text).map_err(|e| format!("{}: {}", path.display(), e))?;
    Ok(Some((path, codes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables() {
        let mut tables = Tables::default();
        assert!(tables.shape(&AwgType::Arb1).is_err());
        assert!(tables.shape(&AwgType::Arb).is_err());
        // As the device tells them: a slot without a saved table has its
        // built-in shape.
        let mut slots: [Vec<u16>; SLOTS] = std::array::from_fn(|_| vec![4095; SAMPLES]);
        slots[1] = vec![0, 4095, 0];
        let read = Arbitrary {
            loaded: vec![],
            slots,
            saved: [0, 3, 0, 0],
        };
        tables.take(read.clone(), 0);
        assert!(tables.fresh && tables.known() && !tables.has_loaded());
        assert!(tables.shape(&AwgType::Arb).is_err());
        // Built-in where nothing is saved.
        assert_eq!(tables.shape(&AwgType::Arb1), Ok(vec![1.0; SAMPLES]));
        assert_eq!((tables.saved(1), tables.saved(2)), (Some(0), Some(3)));
        let shape = tables.shape(&AwgType::Arb2).unwrap();
        assert_eq!((shape[0], shape[200], shape[400]), (-1.0, 1.0, -1.0));
        tables.sending(3);
        assert!(!tables.fresh);
        // Read before the change was made.
        tables.take(read.clone(), 2);
        assert!(!tables.fresh);
        // Read after it, and after a change of something else.
        tables.take(read, 4);
        assert!(tables.fresh);
    }
}
