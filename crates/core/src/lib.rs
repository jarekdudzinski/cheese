//! Data and protocol for Logitech mouse onboard profiles. No UI, no threads,
//! no OS calls.

pub mod dpi;
pub mod hidpp;
pub mod keys;
pub mod profile;
pub mod report;

use profile::{Binding, modifier};

/// Name of mouse button `n` (1 = left).
pub fn mouse_button_name(n: u8) -> String {
    match n {
        1 => "Left click".to_owned(),
        2 => "Right click".to_owned(),
        3 => "Middle click".to_owned(),
        4 => "Back".to_owned(),
        5 => "Forward".to_owned(),
        n => format!("Mouse button {n}"),
    }
}

/// A short description of what a binding does, for showing to the user.
pub fn binding_label(binding: Binding) -> String {
    match binding {
        Binding::Mouse(n) => mouse_button_name(n),
        Binding::Key { modifiers, key } => {
            let mut parts = Vec::new();
            for (bit, name) in [
                (modifier::CTRL, "Ctrl"),
                (modifier::SHIFT, "Shift"),
                (modifier::ALT, "Alt"),
                (modifier::SUPER, "Super"),
            ] {
                if modifiers & bit != 0 {
                    parts.push(name.to_owned());
                }
            }
            if key != 0 || parts.is_empty() {
                parts.push(keys::key_name(key));
            }
            parts.join("+")
        }
        Binding::Consumer(usage) => keys::consumer_name(usage),
        Binding::Special(special) => special.label().to_owned(),
        Binding::Disabled => "Disabled".to_owned(),
        Binding::Unassigned => "Not set".to_owned(),
        Binding::Other(raw) if raw[0] == 0x00 => "Macro".to_owned(),
        Binding::Other(raw) => format!(
            "Other ({:02x} {:02x} {:02x} {:02x})",
            raw[0], raw[1], raw[2], raw[3]
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use profile::Special;

    #[test]
    fn bindings_describe_themselves() {
        assert_eq!(binding_label(Binding::Mouse(4)), "Back");
        assert_eq!(
            binding_label(Binding::Key {
                modifiers: modifier::CTRL | modifier::SHIFT,
                key: 0x06
            }),
            "Ctrl+Shift+C"
        );
        assert_eq!(
            binding_label(Binding::Key {
                modifiers: modifier::ALT,
                key: 0
            }),
            "Alt"
        );
        assert_eq!(
            binding_label(Binding::Special(Special::DpiCycle)),
            "DPI cycle"
        );
        assert_eq!(binding_label(Binding::Other([0, 1, 0, 0x20])), "Macro");
    }
}
