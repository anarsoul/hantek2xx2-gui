//! The reading of the multimeter.

use crate::cfg::DmmMode;
use crate::device::Command;
use crate::settings::Action;
use eframe::egui::{self, RichText};

use crate::format::format_si;
use crate::reading::DmmReading;
use crate::screen::CHANNEL_COLORS;
use hantek2xx2_lib::instrument::DmmStatistics;

use super::{IDLE_COLOR, ScopeApp};

fn dmm_mode_label(mode: DmmMode) -> &'static str {
    match mode {
        DmmMode::AcA => "AC A",
        DmmMode::DcA => "DC A",
        DmmMode::AcMa => "AC mA",
        DmmMode::DcMa => "DC mA",
        DmmMode::DcMv => "DC mV",
        DmmMode::AcMv => "AC mV",
        DmmMode::DcV => "DC V",
        DmmMode::AcV => "AC V",
        DmmMode::Capacitance => "Capacitance",
        DmmMode::Resistance => "Resistance",
        DmmMode::Continuity => "Continuity",
        DmmMode::Diode => "Diode",
        DmmMode::Temperature => "Temperature",
    }
}

impl ScopeApp {
    /// Has the device do something with its multimeter. What that changed
    /// is told with the next reading.
    pub(super) fn change_dmm(&mut self, action: Action) {
        self.device.send(Command::Apply(vec![action]));
    }

    /// Whether there is a reading to hold, or to release.
    pub(super) fn can_hold(&self) -> bool {
        self.dmm_reading.is_some()
    }

    pub(super) fn toggle_hold(&mut self) {
        let hold = self.dmm_reading.as_ref().is_some_and(|it| it.hold);
        self.set_hold(!hold);
    }

    /// Holds the reading or releases it. The next reading tells it: the
    /// device does not keep the hold when its function changes, so it is
    /// not kept here.
    pub(super) fn set_hold(&mut self, hold: bool) {
        self.change_dmm(Box::new(move |d| d.set_dmm_hold(hold)));
    }

    /// Whether there is a reading to take as the reference, or one taken.
    pub(super) fn can_relative(&self) -> bool {
        self.dmm_reading
            .as_ref()
            .is_some_and(|it| it.relative || it.value().is_some())
    }

    pub(super) fn toggle_relative(&mut self) {
        let relative = self.dmm_reading.as_ref().is_some_and(|it| it.relative);
        self.change_dmm(Box::new(move |d| d.set_dmm_relative(!relative)));
    }

    pub(super) fn dmm_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            // Others than these the device may be in, set on it.
            let can = self.settings.can.dmm_functions;
            for mode in DmmMode::my_iter().filter(|mode| can.contains(&mode.function())) {
                if ui
                    .selectable_value(&mut self.dmm_mode, mode, dmm_mode_label(mode))
                    .clicked()
                {
                    self.dmm_mode_pending = true;
                }
            }

            ui.separator();

            let (hold, relative) = self
                .dmm_reading
                .as_ref()
                .map_or((false, false), |it| (it.hold, it.relative));
            if ui
                .add_enabled(self.can_hold(), egui::Button::new("Hold").selected(hold))
                .on_hover_text(
                    "Hold the reading. Readings that arrive while it is held are not \
                     counted in the statistics. Key: H",
                )
                .on_disabled_hover_text("No reading has arrived yet.")
                .clicked()
            {
                self.toggle_hold();
            }
            if ui
                .add_enabled(
                    self.can_relative(),
                    egui::Button::new("Relative").selected(relative),
                )
                .on_hover_text(
                    "Take the present reading as the reference and show the difference \
                     from it. Restarts the statistics. Key: R",
                )
                .on_disabled_hover_text("Needs a reading within the range.")
                .clicked()
            {
                self.toggle_relative();
            }
        });

        let (digits, unit, kind) = match &self.dmm_reading {
            Some(reading) if reading.is_overload() => {
                ("OL".to_string(), reading.unit_string(), reading.ac)
            }
            Some(reading) => (reading.digits_string(), reading.unit_string(), reading.ac),
            None => ("----".to_string(), String::new(), None),
        };
        // As the device's screen marks them.
        let shows = |on: fn(&DmmReading) -> bool| self.dmm_reading.as_ref().is_some_and(on);
        let marks: Vec<&str> = [
            (kind == Some(true), "AC"),
            (kind == Some(false), "DC"),
            (shows(|it| it.hold), "HOLD"),
            (shows(|it| it.relative), "REL"),
        ]
        .into_iter()
        .filter_map(|(on, mark)| on.then_some(mark))
        .collect();
        let color = if self.dmm_reading.is_some() {
            CHANNEL_COLORS[0]
        } else {
            IDLE_COLOR
        };

        ui.add_space((ui.available_height() * 0.22).max(16.0));
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(dmm_mode_label(self.dmm_mode))
                    .size(20.0)
                    .weak(),
            );
            ui.label(
                RichText::new(format!("{} {}", digits, unit).trim().to_string())
                    .monospace()
                    .size(96.0)
                    .color(color),
            );
            ui.label(
                RichText::new(if marks.is_empty() {
                    " ".to_string()
                } else {
                    marks.join("   ")
                })
                .size(20.0)
                .color(color),
            );

            ui.add_space(24.0);
            let unit = self
                .dmm_reading
                .as_ref()
                .map_or("", |reading| reading.unit.symbol());
            let text = match self.dmm_stats {
                Some(DmmStatistics {
                    count,
                    values: Some(values),
                    ..
                }) => format!(
                    "Min {}     Max {}     Average {}     ({count} readings)",
                    format_si(values.min, unit),
                    format_si(values.max, unit),
                    format_si(values.mean, unit),
                ),
                _ => "No readings yet".to_string(),
            };
            ui.label(text);
            if ui
                .add_enabled(self.dmm_stats.is_some(), egui::Button::new("Reset"))
                .on_hover_text("Restart the statistics, which the device keeps.")
                .clicked()
            {
                self.change_dmm(Box::new(|d| d.reset_dmm_statistics()));
            }
            if !self.connected() {
                ui.add_space(12.0);
                ui.weak("Not connected");
            }
        });
    }
}
