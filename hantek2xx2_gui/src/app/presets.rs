//! The presets: the menu of them in the toolbar, and what taking, keeping
//! and deleting one does.

use crate::settings::{INTERLEAVE_KEY, MAX_RATE_KEY};
use eframe::egui;

use crate::cfg::DeviceFunction;

use super::{ScopeApp, View};
use crate::analysis::MathOp;
use crate::state::{Presets, State, preset_name};

/// What the window has of the presets between draws.
pub(super) struct PresetsState {
    files: Presets,
    /// Those there are, as of when the menu was last opened or one was
    /// kept or deleted.
    names: Vec<String>,
    /// The one taken or kept last, for `Save as…` to start with.
    last: String,
    /// The name being typed in the window of `Save as…`, while it is
    /// shown, and whether it is to have the keys from now on.
    naming: Option<String>,
    focus: bool,
}

impl PresetsState {
    pub(super) fn new() -> Self {
        let files = Presets::new();
        Self {
            names: files.names(),
            files,
            last: String::new(),
            naming: None,
            focus: false,
        }
    }
}

impl ScopeApp {
    /// Why no preset is to be taken or kept now, if so. The settings are
    /// those of the device: there are none without it, and those of the
    /// scope are not to be set from another function of it.
    fn presets_not_now(&self) -> Option<&'static str> {
        if !self.connected() {
            Some("Presets apply to the device's settings: connect it first.")
        } else if self.settings.function != DeviceFunction::Scope {
            Some("Presets are for the scope: switch to Scope first.")
        } else if self.auto_setting {
            Some("Auto is running on the device. Wait for it to finish.")
        } else {
            None
        }
    }

    /// What a preset keeps: the settings of the scope, and how the capture
    /// is shown. Not what the device keeps for itself, whatever is
    /// measured.
    pub(super) fn preset_text(&self) -> String {
        self.settings_text()
            .lines()
            .filter(|line| {
                ![MAX_RATE_KEY, INTERLEAVE_KEY]
                    .iter()
                    .any(|key| line.starts_with(key))
            })
            .map(|line| format!("{line}\n"))
            .collect()
    }

    /// The settings of the scope and how the capture is shown, as lines.
    pub(super) fn settings_text(&self) -> String {
        let view = match self.view {
            View::Time => "time",
            View::Xy => "xy",
            View::Spectrum => "spectrum",
        };
        format!(
            "{}view={view}\nmath={}\nsmooth={}\n{}",
            self.settings.to_text(),
            self.math.name(),
            self.smooth,
            self.shown_state().preset_text()
        )
    }

    /// Sets what the lines of a preset have: what they have not stays.
    pub(super) fn take_preset(&mut self, text: &str) {
        let kept = (self.settings.max_rate.clone(), self.settings.interleave);
        self.take_settings(text);
        (self.settings.max_rate, self.settings.interleave) = kept;
    }

    /// Sets what the lines have of the settings: what they have not stays.
    pub(super) fn take_settings(&mut self, text: &str) {
        let mut settings = self.settings.clone();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if settings.take(key, value).is_some() {
                continue;
            }
            match key {
                "view" => match value {
                    "time" => self.view = View::Time,
                    "xy" => self.view = View::Xy,
                    "spectrum" => self.view = View::Spectrum,
                    _ => {}
                },
                "math" => self.math = MathOp::from_name(value).unwrap_or(self.math),
                "smooth" => self.smooth = value != "false",
                _ => {}
            }
        }
        // What was kept may be of another device.
        settings.fit();
        // Not `current`: that is of the draw before, and what was changed
        // in the window since would be put back.
        let mut state = self.shown_state();
        state.take_text(text, |_| true);
        self.take_state(&state);

        // The device moves the level of the trigger along with its channel
        // when that is moved: the level is to be sent after, also where it
        // is the one the device had.
        if let Some(applied) = &mut self.applied {
            applied.forget_trigger_level(&settings);
        }
        self.settings = settings;
    }

    /// What of `state` is how the capture is shown, as a preset has it.
    fn take_state(&mut self, state: &State) {
        self.cursors_time_on = state.cursors_time_on;
        self.cursors_time = state.cursors_time;
        self.limit_cursors();
        self.cursors_level_on = state.cursors_level_on;
        self.cursors_level = state.cursors_level;
        if (self.retain, self.retain_graded) != (state.retain, state.retain_graded) {
            self.retained_changed = true;
        }
        self.retain = state.retain;
        self.retain_graded = state.retain_graded;
        self.measures = state.measures.clone();
        self.measures_on = state.measures_on;
        self.histogram_on = state.histogram_on;
        self.histogram_log = state.histogram_log;
        self.spectrum_window = state.spectrum_window;
        self.spectrum_db_per_div = state.spectrum_db_per_div;
        self.spectrum_ref = state.spectrum_ref;
        self.spectrum_markers = state.spectrum_markers;
        self.spectrum_levels = state.spectrum_levels;
    }

    /// Sets what the preset has.
    pub(super) fn load_preset(&mut self, name: &str) -> Result<(), String> {
        if let Some(why) = self.presets_not_now() {
            return Err(why.to_owned());
        }
        let text = self.presets.files.load(name)?;
        self.take_preset(&text);
        self.presets.last = name.trim().to_owned();
        Ok(())
    }

    /// The presets there are.
    pub(super) fn preset_names(&mut self) -> Vec<String> {
        self.presets.names = self.presets.files.names();
        self.presets.names.clone()
    }

    /// Keeps the settings as they are under the name.
    pub(super) fn save_preset(&mut self, name: &str) -> Result<(), String> {
        if let Some(why) = self.presets_not_now() {
            return Err(why.to_owned());
        }
        self.presets.last = self.presets.files.save(name, &self.preset_text())?;
        self.presets.names = self.presets.files.names();
        Ok(())
    }

    pub(super) fn delete_preset(&mut self, name: &str) -> Result<(), String> {
        let done = self.presets.files.delete(name);
        if done.is_ok() && self.presets.last == name.trim() {
            self.presets.last.clear();
        }
        self.presets.names = self.presets.files.names();
        done
    }

    /// Tells in the status bar how it went.
    fn preset_done(&mut self, done: Result<(), String>, went: String) {
        match done {
            Ok(()) => self.notice = Some(went),
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn presets_menu(&mut self, ui: &mut egui::Ui) {
        let not_now = self.presets_not_now();
        let menu = ui.menu_button("Presets", |ui| {
            let names = self.presets.names.clone();
            if let Some(why) = not_now {
                ui.weak(why);
                ui.separator();
            }
            ui.add_enabled_ui(not_now.is_none(), |ui| {
                for name in &names {
                    if ui.button(name).clicked() {
                        let done = self.load_preset(name);
                        self.preset_done(done, format!("Preset `{name}` applied."));
                    }
                }
                if names.is_empty() {
                    ui.weak("No presets saved yet");
                }
                ui.separator();
                if ui.button("Save as…").clicked() {
                    self.presets.naming = Some(self.presets.last.clone());
                    self.presets.focus = true;
                }
            });
            ui.add_enabled_ui(!names.is_empty(), |ui| {
                ui.menu_button("Delete", |ui| {
                    for name in &names {
                        if ui.button(name).clicked() {
                            let done = self.delete_preset(name);
                            self.preset_done(done, format!("Preset `{name}` deleted."));
                        }
                    }
                });
            });
        });
        // A file may have been put there since.
        if menu.response.clicked() {
            self.presets.names = self.presets.files.names();
        }
        menu.response.on_hover_text(
            "Save the scope settings and the display options under a name, and recall them.",
        );
    }

    /// The window of `Save as…`.
    pub(super) fn preset_window(&mut self, ctx: &egui::Context) {
        let Some(mut name) = self.presets.naming.take() else {
            return;
        };
        let checked = preset_name(&name).map(str::to_owned);
        let replaces = checked
            .as_ref()
            .is_ok_and(|name| Presets::kept_as(&self.presets.names, name).is_some());
        let (mut save, mut close) = (false, false);
        let mut open = true;
        egui::Window::new("Save preset")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Name");
                    let field = ui.add(egui::TextEdit::singleline(&mut name).desired_width(220.0));
                    if std::mem::take(&mut self.presets.focus) {
                        field.request_focus();
                    }
                    if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        save = true;
                    }
                });
                match &checked {
                    Err(error) if !name.trim().is_empty() => {
                        ui.colored_label(super::ERROR_COLOR, error);
                    }
                    _ if replaces => {
                        ui.weak("A preset with this name exists and will be replaced.");
                    }
                    _ => {
                        ui.weak("Saves the current settings under this name.");
                    }
                }
                ui.horizontal(|ui| {
                    let label = if replaces { "Replace" } else { "Save" };
                    if ui
                        .add_enabled(checked.is_ok(), egui::Button::new(label))
                        .clicked()
                    {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                });
                if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                    close = true;
                }
            });
        if save && let Ok(checked) = &checked {
            let done = self.save_preset(checked);
            // Under the name of the one it is in place of.
            let kept = self.presets.last.clone();
            self.preset_done(done, format!("Preset `{kept}` saved."));
            close = true;
        }
        if open && !close {
            self.presets.naming = Some(name);
        }
    }
}
