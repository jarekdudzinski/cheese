//! The right editor column: what each button does, and identifying which
//! physical button is which.

use cheese_core::profile::{Binding, MAX_MOUSE_BUTTON, Profile, Special, modifier};
use cheese_core::{binding_label, keys, mouse_button_name};
use cheese_engine::{Command, MouseState};
use eframe::egui::{self, ComboBox, Grid, RichText, Ui};

/// Mouse buttons offered in the "Mouse button" list (1 = left).
const OFFERED_MOUSE_BUTTONS: u8 = 8;

/// The kinds of action offered for a button, in menu order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mouse,
    Key,
    Media,
    Function,
    Disabled,
    Other,
}

impl Kind {
    const OFFERED: [Kind; 5] = [
        Kind::Mouse,
        Kind::Key,
        Kind::Media,
        Kind::Function,
        Kind::Disabled,
    ];

    fn of(binding: Binding) -> Self {
        match binding {
            Binding::Mouse(_) => Self::Mouse,
            Binding::Key { .. } => Self::Key,
            Binding::Consumer(_) => Self::Media,
            Binding::Special(_) => Self::Function,
            Binding::Disabled => Self::Disabled,
            Binding::Unassigned | Binding::Other(_) => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mouse => "Mouse button",
            Self::Key => "Keyboard key",
            Self::Media => "Media / system",
            Self::Function => "Mouse function",
            Self::Disabled => "Disabled",
            Self::Other => "Other",
        }
    }

    /// The binding chosen when the user switches to this kind.
    fn default_binding(self) -> Option<Binding> {
        match self {
            Self::Mouse => Some(Binding::Mouse(1)),
            Self::Key => Some(Binding::Key {
                modifiers: 0,
                key: 0x04,
            }),
            Self::Media => Some(Binding::Consumer(0x00cd)),
            Self::Function => Some(Binding::Special(Special::DpiCycle)),
            Self::Disabled => Some(Binding::Disabled),
            Self::Other => None,
        }
    }
}

/// What the buttons list needs to show button identification.
pub(crate) struct IdentifyView<'a> {
    pub(crate) active: bool,
    /// Buttons (0-based) held down now.
    pub(crate) held: &'a [usize],
    /// The button pressed last.
    pub(crate) last: Option<usize>,
}

pub(crate) fn buttons_column(
    ui: &mut Ui,
    identify: &IdentifyView,
    profile: &Profile,
    state: &MouseState,
    commands: &mut Vec<Command>,
) {
    ui.label(RichText::new("Buttons").strong());
    ui.add_space(4.0);
    let factory = &state.factory[0].1;
    let highlight = ui.visuals().selection.bg_fill;
    let pressed_text = ui.visuals().strong_text_color();
    Grid::new("buttons")
        .num_columns(3)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            for button in 0..state.memory.button_count {
                // Held now: filled; pressed last: coloured, so the answer
                // stays visible after the button is let go.
                let mut label = RichText::new(format!("Button {}", button + 1));
                if identify.held.contains(&button) {
                    label = label
                        .background_color(highlight)
                        .color(pressed_text)
                        .strong();
                } else if identify.last == Some(button) {
                    label = label.color(highlight).strong();
                }
                ui.label(label);
                ui.label(RichText::new(binding_label(factory.button(button))).weak())
                    .on_hover_text("What this button does in the factory profile");
                binding_editor(ui, button, profile.button(button), commands);
                ui.end_row();
            }
        });

    ui.add_space(12.0);
    ui.horizontal(|ui| {
        if identify.active {
            if ui.button("Stop identifying").clicked()
                || ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                commands.push(Command::StopIdentify);
            }
            ui.label(RichText::new("Press buttons on the mouse. Esc stops.").weak());
        } else {
            let idle = ui.is_enabled();
            if ui
                .add_enabled(idle, egui::Button::new("Identify buttons"))
                .on_hover_text(
                    "Press buttons on the mouse to see which row they are. Stops after 30 seconds; the mouse's clicks may not reach the desktop meanwhile.",
                )
                .clicked()
            {
                commands.push(Command::StartIdentify);
            }
        }
    });
}

fn binding_editor(ui: &mut Ui, button: usize, binding: Binding, commands: &mut Vec<Command>) {
    let set = |commands: &mut Vec<Command>, binding| {
        commands.push(Command::SetButton { button, binding })
    };
    ui.horizontal(|ui| {
        let kind = Kind::of(binding);
        ComboBox::from_id_salt(("kind", button))
            .selected_text(kind.label())
            .width(140.0)
            .show_ui(ui, |ui| {
                for option in Kind::OFFERED {
                    if ui
                        .selectable_label(option == kind, option.label())
                        .clicked()
                        && option != kind
                        && let Some(b) = option.default_binding()
                    {
                        set(commands, b);
                    }
                }
            });
        match binding {
            Binding::Mouse(n) => {
                ComboBox::from_id_salt(("mouse", button))
                    .selected_text(mouse_button_name(n))
                    .show_ui(ui, |ui| {
                        for m in 1..=OFFERED_MOUSE_BUTTONS.min(MAX_MOUSE_BUTTON) {
                            if ui.selectable_label(m == n, mouse_button_name(m)).clicked() {
                                set(commands, Binding::Mouse(m));
                            }
                        }
                    });
            }
            Binding::Key { modifiers, key } => {
                for (bit, name) in [
                    (modifier::CTRL, "Ctrl"),
                    (modifier::SHIFT, "Shift"),
                    (modifier::ALT, "Alt"),
                    (modifier::SUPER, "Super"),
                ] {
                    let mut held = modifiers & bit != 0;
                    if ui.toggle_value(&mut held, name).changed() {
                        set(
                            commands,
                            Binding::Key {
                                modifiers: modifiers ^ bit,
                                key,
                            },
                        );
                    }
                }
                ComboBox::from_id_salt(("key", button))
                    .selected_text(if key == 0 {
                        "(none)".to_owned()
                    } else {
                        keys::key_name(key)
                    })
                    .height(320.0)
                    .show_ui(ui, |ui| {
                        if modifiers != 0
                            && ui.selectable_label(key == 0, "(modifiers only)").clicked()
                        {
                            set(commands, Binding::Key { modifiers, key: 0 });
                        }
                        for &(usage, name) in keys::KEYS {
                            if ui.selectable_label(usage == key, name).clicked() {
                                set(
                                    commands,
                                    Binding::Key {
                                        modifiers,
                                        key: usage,
                                    },
                                );
                            }
                        }
                    });
            }
            Binding::Consumer(usage) => {
                ComboBox::from_id_salt(("media", button))
                    .selected_text(keys::consumer_name(usage))
                    .show_ui(ui, |ui| {
                        for &(u, name) in keys::CONSUMER {
                            if ui.selectable_label(u == usage, name).clicked() {
                                set(commands, Binding::Consumer(u));
                            }
                        }
                    });
            }
            Binding::Special(special) => {
                ComboBox::from_id_salt(("function", button))
                    .selected_text(special.label())
                    .show_ui(ui, |ui| {
                        for s in Special::ALL {
                            if ui.selectable_label(s == special, s.label()).clicked() {
                                set(commands, Binding::Special(s));
                            }
                        }
                    });
            }
            Binding::Disabled => {}
            Binding::Unassigned | Binding::Other(_) => {
                ui.label(binding_label(binding));
            }
        }
    });
}
