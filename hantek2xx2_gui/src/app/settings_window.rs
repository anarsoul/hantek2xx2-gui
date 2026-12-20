//! The window of the settings: what is of the program and the device and
//! not of a capture, set once and left.

use crate::cfg::{AwgType, MaxSampleRate};
use crate::device::Command;
use eframe::egui::{self, RichText};

use super::{ERROR_COLOR, Link, ScopeApp, VERSION, firmware_told, frequency_control, info};

const RATE_HINT: &str = "Highest sample rate of the device. Choose the one for the grade of its \
     ADC, the AD9288: 200 MSa/s for the -100, 142.9 MSa/s for the -80, 76.9 MSa/s for the -40. \
     250 MSa/s is above the rated speed of every grade: the ADC skips some codes then, and flat \
     parts of a signal show spikes of 2 or 3 LSB. The fast time bases have fewer samples with a \
     lower rate. With both channels enabled, each channel has half the rate. The device keeps \
     this setting when it is turned off.";

const INTERLEAVE_HINT: &str = "Sample a channel that is enabled alone with both halves of the \
     ADC in turn below 1 us/div, at twice the sample rate. The gains of the two halves differ by \
     1 to 8 %, which puts an image of the signal into the spectrum at half the sample rate less \
     the signal's frequency, 36 to 45 dB below it. Turn it off for a spectrum without the image, \
     at half the sample rate. The device keeps this setting when it is turned off.";

const REMOTE_HINT: &str = "Lock the device's keys and show `Remote control is active.` in \
     place of the traces on its screen while running. The device then sends up to about 60 \
     captures per second instead of about 20. Turn it off to use the device's keys and screen \
     while the program captures. Takes effect at once.";

const RECORD_HINT: &str = "Save the calibration record that the device read from the user flash \
     memory (UFM) of its FPGA at power-on to a file: 768 bytes with the factory calibration and \
     the serial number. Keep the file as a backup: the UFM may hold the only copy.";

impl ScopeApp {
    pub(super) fn settings_window(&mut self, ctx: &egui::Context) {
        let device = match &self.link {
            Link::Connected(name) => Some((name.as_str(), self.firmware.as_str())),
            _ => None,
        };
        let has_test_signal = device.is_some() && self.has_generator == Some(false);
        // Until the device has told its frequency there is nothing to change.
        let known = self.test_signal_applied.is_some();
        let max = AwgType::Square.max_frequency();
        let signal = &mut self.test_signal;
        let can = self.settings.can;
        let has_max_rate = !can.max_sample_rates.is_empty();
        let has_interleave = can.interleave;
        let has_record = can.calibration_record;
        // Of the program, so there without a device too. Not with one
        // that has no such mode.
        let has_remote_mode = device.is_none() || can.remote_mode;
        let mut remote_mode = self.remote_mode;
        let saving = self.saving;
        let mut save_record = false;
        let max_rate = &mut self.settings.max_rate;
        let interleave = &mut self.settings.interleave;
        let (mcp, remote) = (&mut self.mcp, &self.remote);
        egui::Window::new("Settings")
            .open(&mut self.settings_open)
            .collapsible(false)
            .resizable(false)
            // In the middle, not over the toolbar its button is in.
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                // As the window of the keys: what a row is of, and the row.
                let of = |ui: &mut egui::Ui, what: &str| {
                    ui.label(RichText::new(what).strong());
                };
                egui::Grid::new("settings")
                    .num_columns(2)
                    .spacing([16.0, 8.0])
                    .show(ui, |ui| {
                        of(ui, "Device");
                        match device {
                            Some((name, firmware)) => {
                                ui.label(format!("{name}, {}", firmware_told(firmware)))
                            }
                            None => ui.weak("Not connected"),
                        };
                        ui.end_row();
                        if device.is_some() && has_max_rate {
                            ui.label("Max sample rate").on_hover_text(RATE_HINT);
                            egui::ComboBox::from_id_salt("max_sample_rate")
                                .selected_text(max_rate.label())
                                .show_ui(ui, |ui| {
                                    for rate in MaxSampleRate::offered(can) {
                                        let label = rate.label();
                                        ui.selectable_value(max_rate, rate, label);
                                    }
                                })
                                .response
                                .on_hover_text(RATE_HINT);
                            ui.end_row();
                        }
                        if device.is_some() && has_interleave {
                            ui.label("Interleaved sampling")
                                .on_hover_text(INTERLEAVE_HINT);
                            ui.checkbox(interleave, "").on_hover_text(INTERLEAVE_HINT);
                            ui.end_row();
                        }
                        if has_remote_mode {
                            ui.label("Remote mode").on_hover_text(REMOTE_HINT);
                            ui.checkbox(&mut remote_mode, "").on_hover_text(REMOTE_HINT);
                            ui.end_row();
                        }
                        if device.is_some() && has_record {
                            ui.label("Calibration record").on_hover_text(RECORD_HINT);
                            save_record = ui
                                .add_enabled(!saving, egui::Button::new("Save as…"))
                                .on_hover_text(RECORD_HINT)
                                .clicked();
                            ui.end_row();
                        }
                        if has_test_signal {
                            let hint = "The square wave the device outputs instead of a \
                                 generator.";
                            ui.add_enabled(known, egui::Label::new("Test signal"))
                                .on_hover_text(hint);
                            ui.add_enabled_ui(known, |ui| {
                                frequency_control(ui, &mut signal.frequency_hz, max);
                            });
                            ui.end_row();

                            ui.add_enabled(known, egui::Label::new("Duty"))
                                .on_hover_text(hint);
                            ui.add_enabled(
                                known,
                                egui::Slider::new(&mut signal.duty, 0..=100).suffix(" %"),
                            );
                            ui.end_row();
                        }

                        of(ui, "Control");
                        // What the command line told is shown, and is not to change.
                        let forced = remote.forced();
                        let mut on = forced.unwrap_or(*mcp);
                        ui.add_enabled_ui(forced.is_none(), |ui| {
                            if ui
                                .checkbox(&mut on, "MCP server")
                                .on_hover_text(
                                    "Let other programs on this computer, an AI agent in \
                                     particular, do what can be done in the main window: \
                                     connect, change settings, capture, measure. Off by \
                                     default.",
                                )
                                .on_disabled_hover_text("Set for this run by --mcp or --no-mcp.")
                                .changed()
                            {
                                *mcp = on;
                            }
                        });
                        ui.end_row();
                        // Below the box it is of, in a row of its own: the name of
                        // the row stays at the box.
                        if let Some(url) = remote.url() {
                            ui.label("");
                            if ui
                                .link(&url)
                                .on_hover_text("The URL an MCP client connects to. Click to copy.")
                                .clicked()
                            {
                                ui.ctx().copy_text(url);
                            }
                            ui.end_row();
                        } else if let Some(error) = remote.error() {
                            ui.label("");
                            ui.colored_label(ERROR_COLOR, error);
                            ui.end_row();
                        }

                        of(ui, "Program");
                        ui.horizontal(|ui| {
                            ui.label(format!("hantek2xx2-gui {VERSION}"));
                            if ui
                                .button("Copy info")
                                .on_hover_text(
                                    "Copy the program version, the operating system and the \
                                     connected device with its firmware, for a bug report.",
                                )
                                .clicked()
                            {
                                ui.ctx().copy_text(info(device));
                            }
                        });
                        ui.end_row();
                    });
            });
        signal.frequency_hz = signal.frequency_hz.clamp(1, max);
        signal.duty = signal.duty.min(100);
        self.set_remote_mode(remote_mode);
        if save_record {
            // The worker reads it; the file is asked for when it is here.
            self.device.send(Command::ReadCalibrationRecord);
        }
    }
}
