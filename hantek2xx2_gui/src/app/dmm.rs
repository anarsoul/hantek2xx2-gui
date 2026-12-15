//! The reading of the multimeter.

use eframe::egui::{self, RichText};
use hantek2xx2_lib::device::cfg::DmmMode;

use crate::format::format_si;
use crate::screen::CHANNEL_COLORS;

use super::{DmmStats, IDLE_COLOR, ScopeApp};

fn dmm_mode_label(mode: DmmMode) -> &'static str {
    match mode {
        DmmMode::AcA => "AC A",
        DmmMode::DcA => "DC A",
        DmmMode::AcMa => "AC mA",
        DmmMode::DcMa => "DC mA",
        DmmMode::DcMv => "DC mV",
        DmmMode::DcV => "DC V",
        DmmMode::AcV => "AC V",
        DmmMode::Capacitance => "Capacitance",
        DmmMode::Resistance => "Resistance",
        DmmMode::Continuity => "Continuity",
        DmmMode::Diode => "Diode",
    }
}

impl ScopeApp {
    pub(super) fn dmm_view(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for mode in DmmMode::my_iter() {
                if ui
                    .selectable_value(&mut self.dmm_mode, mode, dmm_mode_label(mode))
                    .clicked()
                {
                    self.dmm_mode_pending = true;
                }
            }
        });

        let (digits, unit, kind) = match &self.dmm_reading {
            Some(reading) if reading.is_overload() => {
                ("OL".to_string(), reading.unit_string(), reading.ac)
            }
            Some(reading) => (reading.digits_string(), reading.unit_string(), reading.ac),
            None => ("----".to_string(), String::new(), None),
        };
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
                RichText::new(match kind {
                    Some(true) => "AC",
                    Some(false) => "DC",
                    None => " ",
                })
                .size(20.0)
                .color(color),
            );

            ui.add_space(24.0);
            let stats = &self.dmm_stats;
            let unit = self
                .dmm_reading
                .as_ref()
                .map_or("", |reading| reading.unit.symbol());
            let text = if stats.count == 0 {
                "No readings yet".to_string()
            } else {
                format!(
                    "Min {}     Max {}     Average {}     ({} readings)",
                    format_si(stats.min, unit),
                    format_si(stats.max, unit),
                    format_si(stats.sum / stats.count as f64, unit),
                    stats.count,
                )
            };
            ui.label(text);
            if ui.button("Reset").clicked() {
                self.dmm_stats = DmmStats::default();
            }
            if !self.connected() {
                ui.add_space(12.0);
                ui.weak("Not connected");
            }
        });
    }
}
