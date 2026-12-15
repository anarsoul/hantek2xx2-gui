//! `Connect` and the menu next to it: which device to connect to.

use eframe::egui;
use eframe::egui::containers::menu::{MenuButton, MenuConfig};

use hantek2xx2_lib::serial::PortInfo;

use crate::device::{Target, is_address};

use super::{IDLE_COLOR, ScopeApp};

/// What `Network` connects to until another address is given: where
/// `hantek2xx2_sim` listens.
pub const NETWORK_ADDRESS: &str = "127.0.0.1:5025";

/// An oscilloscope as it is told: what is known of its model and its
/// serial number, then `before` and its serial port.
fn port_name(port: &PortInfo, before: &str) -> String {
    let mut name = String::new();
    for part in [&port.model, &port.serial_number].into_iter().flatten() {
        name += part;
        name += " ";
    }
    format!("{}{before}{}", name.trim_end(), port.path)
        .trim_start()
        .to_owned()
}

impl ScopeApp {
    /// What `Connect` connects to: what was chosen last, or the first
    /// oscilloscope found if that was an oscilloscope that is not there
    /// now.
    pub(super) fn connect_target(&self) -> Target {
        match &self.preferred {
            Target::Serial(_) | Target::Device(_) if self.preferred.port(&self.ports).is_none() => {
                Target::Serial(None)
            }
            target => target.clone(),
        }
    }

    /// `Connect`, and the menu of what there is to connect to.
    pub(super) fn connect_controls(&mut self, ui: &mut egui::Ui) {
        let target = self.connect_target();
        let hint = match &target {
            Target::Serial(_) | Target::Device(_) => match target.port(&self.ports) {
                Some(port) => format!("Connect to the oscilloscope {}.", port_name(port, " at ")),
                None => "Connect to the oscilloscope over USB.".to_owned(),
            },
            Target::Virtual => "Connect to the virtual device.".to_owned(),
            Target::Network(address) => format!("Connect to {address} over the network."),
        };
        // The two are one control: no room between them.
        let spacing = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 1.0;
        let connect = ui.button("Connect").on_hover_text(hint);
        let clicked = connect.clicked();
        ui.spacing_mut().item_spacing.x = spacing;

        let mut chosen = None;
        // The menu has a text field: a click into it is not to close it.
        let config =
            MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let arrow = egui::Button::new("⏷").min_size(egui::vec2(0.0, connect.rect.height()));
        let (menu, _) = MenuButton::from_button(arrow)
            .config(config)
            .ui(ui, |ui| chosen = self.connect_menu(ui));
        menu.on_hover_text("Choose the device to connect to.");
        ui.colored_label(IDLE_COLOR, "Not connected");

        if let Some(target) = chosen {
            // What `Connect` does from now on, the next time the program
            // runs too.
            self.preferred = target.clone();
            self.connect(target);
        } else if clicked {
            self.connect(target);
        }
    }

    /// The oscilloscopes found, the virtual device and the network. Returns
    /// what was chosen.
    fn connect_menu(&mut self, ui: &mut egui::Ui) -> Option<Target> {
        let mut chosen = None;
        if self.ports.is_empty() {
            ui.weak("No oscilloscope found.");
            ui.weak("Connect it with the USB cable and turn it on.");
        }
        for port in &self.ports {
            if ui
                .button(port_name(port, "    "))
                .on_hover_text("Connect to this oscilloscope over USB.")
                .clicked()
            {
                chosen = Some(Target::of_port(port));
            }
        }
        ui.separator();
        if ui
            .button("Virtual device")
            .on_hover_text(
                "Connect to a simulated 2D72 with test signals on its channels, to try \
                 the program without hardware.",
            )
            .clicked()
        {
            chosen = Some(Target::Virtual);
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Network");
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.network_address)
                    .hint_text("host:port")
                    .desired_width(150.0),
            );
            let entered =
                field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let address = self.network_address.trim();
            let valid = is_address(address);
            let pressed = ui
                .add_enabled(valid, egui::Button::new("Connect"))
                .on_hover_text(
                    "Connect to an oscilloscope on the network, or to hantek2xx2_sim, \
                     over TCP.",
                )
                .on_disabled_hover_text(format!(
                    "Enter the address as host:port, for example {NETWORK_ADDRESS}."
                ))
                .clicked();
            if valid && (pressed || entered) {
                chosen = Some(Target::Network(address.to_owned()));
            }
        });
        if chosen.is_some() {
            ui.close();
        }
        chosen
    }
}
