//! The `Generator` tab: its controls, and the picture of what they make.

use eframe::egui;
use hantek2xx2_lib::device::cfg::AwgType;
use hantek2xx2_lib::models::hantek2xx2::AWG_MAX_LEVEL;

use crate::device::Command;
use crate::format::{format_si, format_volts};
use crate::screen;
use crate::screen::Waveform;

use super::{ERROR_COLOR, IDLE_COLOR, Link, OK_COLOR, ScopeApp, frequency_control, grid, section};

fn awg_type_label(waveform: &AwgType) -> &'static str {
    match waveform {
        AwgType::Square => "Square",
        AwgType::Ramp => "Ramp",
        AwgType::Sin => "Sine",
        AwgType::Trap => "Trapezoid",
        AwgType::Arb1 => "Arbitrary 1",
        AwgType::Arb2 => "Arbitrary 2",
        AwgType::Arb3 => "Arbitrary 3",
        AwgType::Arb4 => "Arbitrary 4",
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
            if connected && self.awg_output.is_none() {
                ui.weak("The device does not report whether the output is on.");
            }
        });

        let awg = &mut self.awg;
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
                                ui.selectable_value(&mut awg.waveform, option, text);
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
                    let room = AWG_MAX_LEVEL - awg.offset_v.abs();
                    ui.label("Amplitude");
                    ui.add(
                        egui::DragValue::new(&mut awg.amplitude_v)
                            .range(0.0..=room)
                            .speed(0.01)
                            .fixed_decimals(3)
                            .suffix(" V"),
                    );
                    ui.end_row();

                    let room = AWG_MAX_LEVEL - awg.amplitude_v;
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
                "The output stays within ±{} V: amplitude plus offset cannot exceed it.",
                AWG_MAX_LEVEL
            ));
        });
        awg.limit();

        if let Some(on) = output {
            self.set_awg_output(on);
        }
    }

    /// Turns the output of the generator on or off.
    pub(super) fn set_awg_output(&mut self, on: bool) {
        self.awg_output = Some(on);
        self.device.send(Command::Apply(vec![Box::new(move |d| {
            if on { d.awg_start() } else { d.awg_stop() }
        })]));
    }

    /// What the generator is set to put out.
    pub(super) fn awg_view(&mut self, ui: &mut egui::Ui) {
        let awg = &self.awg;
        let period = 1.0 / awg.frequency_hz.max(1) as f64;
        let caption = format!(
            "{}    {}    {} … {}",
            awg_type_label(&awg.waveform),
            format_si(awg.frequency_hz as f64, "Hz"),
            format_volts(awg.offset_v - awg.amplitude_v),
            format_volts(awg.offset_v + awg.amplitude_v),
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
                shape: &|phase| awg.shape(phase),
                amplitude: awg.amplitude_v,
                offset: awg.offset_v,
                limit: AWG_MAX_LEVEL,
                times: &times,
                unknown: "This waveform is stored on the device; its shape is not known here.",

                caption: &caption,
                state,
                state_color,
            },
        );
    }
}
