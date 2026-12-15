//! The panel of the controls of the scope.

use eframe::egui::{self, RichText};
use hantek2xx2_lib::device::cfg::{Coupling, Probe, Scale, TimeScale, TriggerMode, TriggerSlope};

use hantek2xx2_lib::models::VirtualWaveform;

use crate::analysis::MathOp;
use crate::device::{CaptureRate, WAVEFORMS};
use crate::format::{format_scale, format_volts, parse_volts, pretty_unit};
use crate::screen::{self, CHANNEL_COLORS};
use crate::settings::{H_DIVS, NUM_CHANNELS, UNITS_PER_DIV, V_DIVS, probe_factor};

use super::{ScopeApp, frequency_control, grid, section, stepper};

const CAPTURE_RATE_HINT: &str = "How quickly the device restarts after each capture. Go back \
     to Stock if the traces move or the device clicks.";

/// The fastest a signal of the virtual device is: what the inputs of the
/// device it stands for let through.
const SIGNAL_MAX_HZ: u32 = 70_000_000;

fn capture_rate_label(rate: CaptureRate) -> &'static str {
    match rate {
        CaptureRate::Stock => "Stock",
        CaptureRate::Fast => "Fast",
        CaptureRate::Fastest => "Fastest",
    }
}

impl ScopeApp {
    pub(super) fn controls(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            for idx in 0..NUM_CHANNELS {
                self.channel_controls(ui, idx);
            }
            self.math_controls(ui);
            self.horizontal_controls(ui);
            self.trigger_controls(ui);
            if self.virtual_connected() {
                self.signal_controls(ui);
            }
        });
    }

    /// The trace computed from both channels.
    fn math_controls(&mut self, ui: &mut egui::Ui) {
        // What it is set to is kept for when both are on.
        let both = self.settings.enabled_channels().len() == NUM_CHANNELS;
        let math = &mut self.math;
        section(ui, "Math", Some(screen::MATH_COLOR), |ui| {
            ui.add_enabled_ui(both, |ui| {
                grid(ui, "math", |ui| {
                    ui.label("Trace");
                    egui::ComboBox::from_id_salt("math")
                        .selected_text(math.label())
                        .show_ui(ui, |ui| {
                            for op in MathOp::ALL {
                                ui.selectable_value(math, op, op.label());
                            }
                        })
                        .response
                        .on_hover_text("A trace computed from both channels, in volts.");
                    ui.end_row();
                });
            })
            .response
            .on_disabled_hover_text("Math needs both channels enabled.");
            if !both && *math != MathOp::Off {
                ui.weak("Hidden: math needs both channels enabled.");
            }
        });
    }

    /// What the channels of the virtual device get.
    fn signal_controls(&mut self, ui: &mut egui::Ui) {
        let signals = &mut self.signals;
        section(ui, "Signals", None, |ui| {
            for (idx, signal) in signals.iter_mut().enumerate() {
                grid(ui, ("signal", idx), |ui| {
                    ui.colored_label(CHANNEL_COLORS[idx], format!("CH{}", idx + 1));
                    let name = |waveform| {
                        WAVEFORMS
                            .iter()
                            .find(|(it, _)| *it == waveform)
                            .map_or("", |(_, name)| name)
                    };
                    egui::ComboBox::from_id_salt(("waveform", idx))
                        .selected_text(name(signal.waveform))
                        .show_ui(ui, |ui| {
                            for (waveform, name) in WAVEFORMS {
                                ui.selectable_value(&mut signal.waveform, waveform, name);
                            }
                        })
                        .response
                        .on_hover_text(
                            "The signal the virtual device has on this channel, in volts at \
                             the probe tip, with the probe the channel is set to. Generator \
                             is the output of its generator, as set in the Generator tab.",
                        );
                    ui.end_row();
                    if !matches!(
                        signal.waveform,
                        VirtualWaveform::Sine | VirtualWaveform::Square
                    ) {
                        return;
                    }

                    ui.label("Frequency");
                    // Set through the MCP server it may be a part of a
                    // hertz: that stays until it is changed here.
                    let shown = signal.frequency.round().clamp(1.0, SIGNAL_MAX_HZ as f64) as u32;
                    let mut hz = shown;
                    frequency_control(ui, &mut hz, SIGNAL_MAX_HZ);
                    if hz != shown {
                        signal.frequency = hz as f64;
                    }
                    ui.end_row();

                    ui.label("Amplitude").on_hover_text("Peak-to-peak.");
                    ui.add(
                        egui::DragValue::new(&mut signal.amplitude)
                            .range(0.0..=1000.0)
                            .speed(0.01)
                            .suffix(" V"),
                    );
                    ui.end_row();

                    ui.label("Offset");
                    ui.add(
                        egui::DragValue::new(&mut signal.offset)
                            .range(-1000.0..=1000.0)
                            .speed(0.01)
                            .suffix(" V"),
                    );
                    ui.end_row();
                });
            }
        });
    }

    pub(super) fn channel_controls(&mut self, ui: &mut egui::Ui, idx: usize) {
        let color = CHANNEL_COLORS[idx];
        let channel = &mut self.settings.channels[idx];
        // The scale is told with the probe in it, as on the device.
        let probe = channel.probe.clone();
        section(ui, &format!("Channel {}", idx + 1), Some(color), |ui| {
            ui.checkbox(&mut channel.enabled, "Enabled");
            // One that is off leaves its room to the rest.
            if !channel.enabled {
                return;
            }
            ui.scope(|ui| {
                grid(ui, ("channel", idx), |ui| {
                    ui.label("Scale");
                    stepper(
                        ui,
                        ("scale", idx),
                        &mut channel.scale,
                        Scale::my_iter(),
                        |v| format!("{}/div", format_scale(v, &probe)),
                    );
                    ui.end_row();

                    ui.label("Position");
                    ui.add(
                        egui::Slider::new(&mut channel.offset_div, -V_DIVS / 2.0..=V_DIVS / 2.0)
                            .step_by(0.04)
                            .fixed_decimals(2)
                            .suffix(" div"),
                    );
                    ui.end_row();

                    ui.label("Coupling");
                    ui.horizontal(|ui| {
                        for option in Coupling::my_iter() {
                            let text = option.to_string();
                            ui.selectable_value(&mut channel.coupling, option, text);
                        }
                    });
                    ui.end_row();

                    ui.label("Probe");
                    ui.horizontal(|ui| {
                        for option in Probe::my_iter() {
                            let text = option.to_string().to_lowercase();
                            ui.selectable_value(&mut channel.probe, option, text);
                        }
                    });
                    ui.end_row();

                    ui.label("Bandwidth");
                    ui.checkbox(&mut channel.bw_limit, "Limit");
                    ui.end_row();
                });
            });
        });
    }

    pub(super) fn horizontal_controls(&mut self, ui: &mut egui::Ui) {
        // Only a patched firmware lets it be chosen.
        let can_set_rate = self.connected() && self.patch.is_some_and(|patch| patch.restart_timing);
        let capture_rate = &mut self.capture_rate;
        let settings = &mut self.settings;
        section(ui, "Horizontal", None, |ui| {
            grid(ui, "horizontal", |ui| {
                ui.label("Time base");
                stepper(
                    ui,
                    "time_scale",
                    &mut settings.time_scale,
                    TimeScale::my_iter(),
                    |v| format!("{}/div", pretty_unit(v)),
                );
                ui.end_row();

                ui.label("Position");
                ui.add(
                    egui::Slider::new(&mut settings.time_offset_div, -H_DIVS / 2.0..=H_DIVS / 2.0)
                        .step_by(0.04)
                        .fixed_decimals(2)
                        .suffix(" div"),
                );
                ui.end_row();

                if can_set_rate {
                    ui.label("Capture rate").on_hover_text(CAPTURE_RATE_HINT);
                    egui::ComboBox::from_id_salt("capture_rate")
                        .width(110.0)
                        .selected_text(capture_rate_label(*capture_rate))
                        .show_ui(ui, |ui| {
                            for rate in CaptureRate::ALL {
                                ui.selectable_value(capture_rate, rate, capture_rate_label(rate));
                            }
                        })
                        .response
                        .on_hover_text(CAPTURE_RATE_HINT);
                    ui.end_row();
                }
            });
        });
    }

    pub(super) fn trigger_controls(&mut self, ui: &mut egui::Ui) {
        let can_half = self.can_trigger_at_half();
        let mut half = false;
        let settings = &mut self.settings;
        // The level is in divisions of the screen: in volts it is by the
        // scale and the position of the channel the trigger is of.
        let source = &settings.channels[settings.trigger_source - 1];
        let per_div = source.scale.raw_value() * probe_factor(&source.probe);
        let zero = source.offset_div;
        section(ui, "Trigger", None, |ui| {
            grid(ui, "trigger", |ui| {
                ui.label("Source");
                ui.horizontal(|ui| {
                    for ch in 1..=NUM_CHANNELS {
                        let text = RichText::new(format!("CH{}", ch)).color(CHANNEL_COLORS[ch - 1]);
                        ui.selectable_value(&mut settings.trigger_source, ch, text);
                    }
                });
                ui.end_row();

                ui.label("Mode");
                ui.horizontal(|ui| {
                    for option in TriggerMode::my_iter() {
                        let text = option.to_string();
                        ui.selectable_value(&mut settings.trigger_mode, option, text);
                    }
                });
                ui.end_row();

                ui.label("Slope");
                ui.horizontal(|ui| {
                    for option in TriggerSlope::my_iter() {
                        let text = option.to_string();
                        ui.selectable_value(&mut settings.trigger_slope, option, text);
                    }
                });
                ui.end_row();

                ui.label("Level");
                ui.horizontal(|ui| {
                    ui.spacing_mut().slider_width = 70.0;
                    ui.add(
                        egui::Slider::new(
                            &mut settings.trigger_level_div,
                            -V_DIVS / 2.0..=V_DIVS / 2.0,
                        )
                        .step_by(1.0 / UNITS_PER_DIV as f64)
                        .custom_formatter(|div, _| format_volts((div as f32 - zero) * per_div))
                        .custom_parser(|text| {
                            parse_volts(text).map(|volts| zero as f64 + volts / per_div as f64)
                        }),
                    )
                    .on_hover_text("In volts of the trigger source channel.");
                    half = ui
                        .add_enabled(can_half, egui::Button::new("50 %"))
                        .on_hover_text(
                            "Set the trigger level halfway between the signal's minimum and \
                             maximum on screen. Key: T",
                        )
                        .clicked();
                });
                ui.end_row();
            });
        });
        if half {
            self.trigger_at_half();
        }
    }
}
