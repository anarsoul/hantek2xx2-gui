//! `Connect` and the menu next to it: which device to connect to.

use eframe::egui;
use eframe::egui::containers::menu::{MenuButton, MenuConfig};

use hantek2xx2_lib::serial::PortInfo;
use hantek2xx2_lib::tcp::VIRTUAL_DEVICE;

use crate::device::{Found, Target, is_address};

use super::{IDLE_COLOR, ScopeApp};

/// What `Network` connects to until another address is given.
pub const NETWORK_ADDRESS: &str = VIRTUAL_DEVICE;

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

fn virtual_device() -> Target {
    Target::Network(VIRTUAL_DEVICE.to_owned())
}

/// What `Connect` connects to: what was chosen last, `preferred`. If that
/// is not there now, the first oscilloscope found, or else the virtual one.
/// Whether something answers at another address is not known.
fn connect_target(preferred: &Target, found: &Found) -> Target {
    let there = match preferred {
        Target::Network(address) => address != VIRTUAL_DEVICE || found.virtual_device,
        target => target.port(&found.ports).is_some(),
    };
    if there {
        preferred.clone()
    } else if found.ports.is_empty() && (found.virtual_device || *preferred == virtual_device()) {
        // Where it was chosen and is not there, the error tells its
        // address.
        virtual_device()
    } else {
        Target::Serial(None)
    }
}

impl ScopeApp {
    /// `Connect`, and the menu of what there is to connect to.
    pub(super) fn connect_controls(&mut self, ui: &mut egui::Ui) {
        let target = connect_target(&self.preferred, &self.found);
        let hint = match &target {
            Target::Serial(_) | Target::Device(_) => match target.port(&self.found.ports) {
                Some(port) => format!("Connect to the oscilloscope {}.", port_name(port, " at ")),
                None => "Connect to the oscilloscope over USB.".to_owned(),
            },
            Target::Network(address) if address == VIRTUAL_DEVICE => {
                format!("Connect to the virtual oscilloscope at {address}.")
            }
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
        // Hack, the monospace font egui always has, has this arrow: the
        // proportional one does not, nor do the fonts of Windows.
        let arrow = egui::Button::new(egui::RichText::new("▾").monospace())
            .min_size(egui::vec2(0.0, connect.rect.height()));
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

    /// The oscilloscopes found, the virtual one and the network. Returns
    /// what was chosen.
    fn connect_menu(&mut self, ui: &mut egui::Ui) -> Option<Target> {
        let mut chosen = None;
        if self.found.ports.is_empty() {
            ui.weak("No oscilloscope found.");
            ui.weak("Connect it with the USB cable and turn it on.");
        }
        for port in &self.found.ports {
            if ui
                .button(port_name(port, "    "))
                .on_hover_text("Connect to this oscilloscope over USB.")
                .clicked()
            {
                chosen = Some(Target::of_port(port));
            }
        }
        ui.separator();
        if self.found.virtual_device {
            if ui
                .button(format!("Virtual device    {VIRTUAL_DEVICE}"))
                .on_hover_text("Connect to the virtual oscilloscope running on this computer.")
                .clicked()
            {
                chosen = Some(virtual_device());
            }
        } else {
            ui.weak("No virtual device found.").on_hover_text(
                "The virtual oscilloscope hantek2xx2-sim is a separate program of the \
                 hantek2xx2-fw project. Start it to try this program without hardware.",
            );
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
                .on_hover_text("Connect to an oscilloscope on the network over TCP.")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_to_what_is_there() {
        let port = |path: &str, number: &str| PortInfo {
            path: path.to_owned(),
            serial_number: Some(number.to_owned()),
            model: None,
        };
        let nothing = Found::default();
        let usb = Found {
            ports: vec![port("COM3", "CN1-70"), port("COM4", "CN2-70")],
            virtual_device: false,
        };
        let both = Found {
            virtual_device: true,
            ..usb.clone()
        };
        let only_virtual = Found {
            virtual_device: true,
            ..Found::default()
        };
        let first = Target::Serial(None);
        let second = Target::Device("CN2-70".to_owned());
        let other = Target::Network("scope.local:5025".to_owned());

        // A device comes before the virtual one unless that was chosen.
        assert_eq!(connect_target(&first, &both), first);
        assert_eq!(connect_target(&second, &both), second);
        assert_eq!(connect_target(&virtual_device(), &both), virtual_device());
        assert_eq!(connect_target(&virtual_device(), &usb), first);
        let gone = Target::Device("CN3-70".to_owned());
        assert_eq!(connect_target(&gone, &both), first);
        assert_eq!(connect_target(&gone, &only_virtual), virtual_device());
        assert_eq!(connect_target(&first, &only_virtual), virtual_device());
        // Another address is taken as it is.
        for found in [&nothing, &usb, &only_virtual] {
            assert_eq!(connect_target(&other, found), other);
        }
        assert_eq!(connect_target(&gone, &nothing), first);
        assert_eq!(
            connect_target(&virtual_device(), &nothing),
            virtual_device()
        );
    }
}
