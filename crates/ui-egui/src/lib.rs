//! The egui front end. The only crate that knows about egui, winit or rfd.

mod buttons;
mod lighting;
mod report;
mod settings;

use std::sync::Arc;

use buttons::{IdentifyView, buttons_column};
use cheese_core::profile::Profile;
use cheese_engine::{Busy, Command, Engine, ProfileSource, Wake, platform};
use eframe::egui::{self, ComboBox, RichText, Ui};
use report::{ReportView, report_window};
use settings::settings_column;

const INITIAL_WINDOW_SIZE: [f32; 2] = [1180.0, 560.0];
/// Opens the window and runs until it is closed. `make_engine` receives the
/// callback that wakes the UI from worker threads.
pub fn run(make_engine: impl FnOnce(Wake) -> Engine) -> Result<(), String> {
    let title = format!("{} {}", platform::APP_NAME, env!("CARGO_PKG_VERSION"));
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_app_id(platform::APP_ID)
            // No icon of our own: eframe would otherwise put its logo over
            // the one from the app bundle or launcher entry.
            .with_icon(egui::IconData::default())
            .with_inner_size(INITIAL_WINDOW_SIZE),
        ..Default::default()
    };
    eframe::run_native(
        platform::APP_NAME,
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            let engine = make_engine(Arc::new(move || ctx.request_repaint()));
            Ok(Box::new(App {
                engine,
                name_edit: None,
                report: ReportView::default(),
            }))
        }),
    )
    .map_err(|e| e.to_string())
}

/// Shows a native error box. Only for use after the event loop has ended.
pub fn show_startup_error(message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(format!("{} could not start", platform::APP_NAME))
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

struct App {
    engine: Engine,
    /// The name field's text and the slot it belongs to, so typing a
    /// trailing space is not undone by the engine's trimming.
    name_edit: Option<(usize, String)>,
    report: ReportView,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.engine.tick();
        let mut commands = Vec::new();
        let busy = self.engine.busy();

        egui::Panel::top("mouse").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui, &mut commands);
            ui.add_space(4.0);
        });

        if self.engine.mouse().is_some() {
            egui::Panel::left("slots")
                .resizable(false)
                .exact_size(SLOT_LIST_WIDTH)
                .show(ui, |ui| self.slot_list(ui, &mut commands));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(error) = self.engine.error().map(str::to_owned) {
                ui.horizontal(|ui| {
                    if ui.small_button("×").clicked() {
                        commands.push(Command::DismissError);
                    }
                    ui.colored_label(ui.visuals().error_fg_color, error);
                });
                ui.separator();
            }
            if self.engine.mouse().is_some() {
                ui.add_space(6.0);
                self.header(ui, &mut commands);
                ui.separator();
                // Profile edits stay possible while identifying buttons.
                let editable = matches!(busy, None | Some(Busy::Identifying));
                ui.add_enabled_ui(editable, |ui| {
                    egui::ScrollArea::both()
                        .auto_shrink(false)
                        .show(ui, |ui| self.editor(ui, &mut commands));
                });
            } else {
                self.no_mouse(ui);
            }
        });

        report_window(ui, &self.engine, &mut self.report, &mut commands);

        // Executed after drawing, so state does not change halfway through;
        // the next frame shows the result.
        let any = !commands.is_empty();
        for command in commands {
            self.engine.execute(command);
        }
        if any {
            ui.ctx().request_repaint();
        }
    }
}

impl App {
    fn top_bar(&self, ui: &mut Ui, commands: &mut Vec<Command>) {
        ui.horizontal(|ui| {
            let mice = self.engine.mice();
            if mice.len() > 1 {
                // Clicking the name opens the list of mice. Switching reloads
                // and would drop unsaved changes, so it waits until they are
                // saved or reverted.
                let selected = self.engine.selected_mouse();
                let can_switch = self.engine.busy().is_none() && !self.engine.is_dirty();
                ui.add_enabled_ui(can_switch, |ui| {
                    ComboBox::from_id_salt("mouse-choice")
                        .selected_text(RichText::new(&mice[selected]).heading())
                        .show_ui(ui, |ui| {
                            for (i, label) in mice.iter().enumerate() {
                                if ui.selectable_label(i == selected, label).clicked()
                                    && i != selected
                                {
                                    commands.push(Command::SelectMouse(i));
                                }
                            }
                        });
                })
                .response
                .on_disabled_hover_text("Save or revert the changes first");
            } else {
                let title = self
                    .engine
                    .mouse()
                    .map_or(platform::APP_NAME, |state| state.name.as_str());
                ui.heading(title);
            }
            if let Some(battery) = self.engine.mouse().and_then(|s| s.battery) {
                ui.label(format!("Battery {battery}%"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.engine.busy();
                if ui
                    .add_enabled(busy.is_none(), egui::Button::new("Rescan"))
                    .on_hover_text(
                        "Look for the mouse again and reload it; unsaved changes are lost",
                    )
                    .clicked()
                {
                    commands.push(Command::Rescan);
                }
                let can_report = busy.is_none() && !self.engine.mice().is_empty();
                if ui
                    .add_enabled(can_report, egui::Button::new("Report…"))
                    .on_hover_text(
                        "Describe this mouse in a report to share, so that support for it can be checked or added",
                    )
                    .clicked()
                {
                    commands.push(Command::MakeReport);
                }
                if let Some(busy) = busy {
                    ui.spinner();
                    ui.label(match busy {
                        Busy::Scanning => "Looking for the mouse…",
                        Busy::Loading => "Reading the mouse…",
                        Busy::Saving => "Writing to the mouse…",
                        Busy::Identifying => "Identifying buttons…",
                        Busy::Reporting => "Reading the mouse for the report…",
                        Busy::SavingReport => "Saving the report…",
                    });
                }
            });
        });
    }

    fn no_mouse(&self, ui: &mut Ui) {
        if self.engine.busy().is_some() {
            return;
        }
        ui.add_space(20.0);
        ui.label("No Logitech mouse with onboard profiles was found.");
        ui.label(
            "Make sure its receiver is plugged in and the mouse is switched on, then press Rescan.",
        );
        for problem in self.engine.problems() {
            ui.add_space(6.0);
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
    }

    fn slot_list(&self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let Some(state) = self.engine.mouse() else {
            return;
        };
        ui.add_space(6.0);
        let selected = self.engine.selected_slot();
        for (i, slot) in state.slots.iter().enumerate() {
            let mut text = match self.engine.draft(i) {
                Some(p) => slot_title(i, p),
                None => format!("{}  (empty)", i + 1),
            };
            if slot.sector == state.active_sector {
                text.push_str("  ●");
            }
            if self.engine.slot_dirty(i) {
                text.push_str("  *");
            }
            let mut rich = RichText::new(text);
            if self.engine.draft(i).is_none() {
                rich = rich.weak();
            }
            let mut row = ui.selectable_label(i == selected, rich);
            if slot.sector == state.active_sector {
                row = row.on_hover_text("The mouse is using this profile");
            }
            if row.clicked() {
                commands.push(Command::SelectSlot(i));
            }
        }
        if !state.slots.iter().any(|s| s.sector == state.active_sector) {
            ui.add_space(8.0);
            ui.label(RichText::new("● The mouse uses its factory profile.").weak());
        }
        if !state.onboard_mode {
            ui.add_space(8.0);
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Software is controlling the mouse right now; its profiles are not in use.",
            );
        }
    }

    /// The row above the editor: the profile's name and switching flag on
    /// the left, Save / Revert / Use on the right.
    fn header(&mut self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let index = self.engine.selected_slot();
        let editable = matches!(self.engine.busy(), None | Some(Busy::Identifying));
        ui.horizontal(|ui| {
            if let Some(profile) = self.engine.draft(index) {
                ui.add_enabled_ui(editable, |ui| {
                    ui.label("Name");
                    let edit = match &mut self.name_edit {
                        Some((slot, text)) if *slot == index && text.trim() == profile.name() => {
                            text
                        }
                        other => &mut other.insert((index, profile.name())).1,
                    };
                    let response = ui.add(
                        egui::TextEdit::singleline(edit)
                            .hint_text(format!("Profile {}", index + 1))
                            .char_limit(cheese_core::profile::NAME_UNITS)
                            .desired_width(220.0),
                    );
                    if response.changed() {
                        commands.push(Command::SetName(edit.clone()));
                    }
                    let mut enabled = self.engine.draft_enabled(index);
                    if ui
                        .checkbox(&mut enabled, "Included when switching profiles")
                        .changed()
                    {
                        commands.push(Command::SetEnabled(enabled));
                    }
                });
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.action_buttons(ui, commands);
            });
        });
    }

    /// Save, Revert, Set as active and Delete, added right to left so they
    /// read left to right.
    fn action_buttons(&self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let Some(state) = self.engine.mouse() else {
            return;
        };
        let idle = self.engine.busy().is_none();
        let dirty = self.engine.is_dirty();
        let i = self.engine.selected_slot();
        let slot = &state.slots[i];
        let can_use = idle && slot.profile.is_some() && slot.sector != state.active_sector;
        let editable = matches!(self.engine.busy(), None | Some(Busy::Identifying));
        if ui
            .add_enabled(
                editable && self.engine.draft(i).is_some(),
                egui::Button::new("Delete profile"),
            )
            .on_hover_text("Empty this slot (takes effect when saved)")
            .clicked()
        {
            commands.push(Command::ClearProfile);
        }
        if ui
            .add_enabled(can_use, egui::Button::new("Set as active"))
            .on_hover_text("Switch the mouse to this profile's saved settings")
            .clicked()
        {
            commands.push(Command::Activate);
        }
        if ui
            .add_enabled(idle && dirty, egui::Button::new("Revert"))
            .on_hover_text("Drop every unsaved change")
            .clicked()
        {
            commands.push(Command::Revert);
        }
        let save = ui
            .add_enabled(idle && dirty, egui::Button::new("Save to mouse"))
            .on_hover_text("Write the changed profiles into the mouse's memory");
        if save.clicked() || (idle && dirty && ui.input_mut(|i| i.consume_shortcut(&SAVE_SHORTCUT)))
        {
            commands.push(Command::Save);
        }
        if dirty {
            ui.label(RichText::new("Unsaved changes").weak());
        }
    }

    fn editor(&self, ui: &mut Ui, commands: &mut Vec<Command>) {
        let Some(state) = self.engine.mouse() else {
            return;
        };
        let index = self.engine.selected_slot();
        let Some(profile) = self.engine.draft(index) else {
            self.empty_slot(ui, index, commands);
            return;
        };

        ui.add_space(12.0);
        // Two columns: the profile's settings on the left, the buttons on
        // the right. Each column keeps its natural width; a window too
        // narrow for both scrolls sideways.
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| settings_column(ui, profile, state, commands));
            ui.add_space(COLUMN_GAP);
            ui.separator();
            ui.add_space(COLUMN_GAP);
            let identify = IdentifyView {
                active: self.engine.busy() == Some(Busy::Identifying),
                held: self.engine.held_buttons(),
                last: self.engine.last_pressed(),
            };
            ui.vertical(|ui| buttons_column(ui, &identify, profile, state, commands));
        });
    }

    fn empty_slot(&self, ui: &mut Ui, index: usize, commands: &mut Vec<Command>) {
        ui.add_space(20.0);
        ui.label(format!("Profile slot {} is empty.", index + 1));
        ui.add_space(8.0);
        if ui.button("Create from the factory settings").clicked() {
            commands.push(Command::CreateProfile(ProfileSource::Factory));
        }
        for other in 0..self.engine.mouse().map_or(0, |s| s.slots.len()) {
            if let Some(p) = self.engine.draft(other)
                && ui
                    .button(format!("Copy {}", slot_title(other, p)))
                    .clicked()
            {
                commands.push(Command::CreateProfile(ProfileSource::Slot(other)));
            }
        }
    }
}

/// Width of the profile list on the left, in points.
const SLOT_LIST_WIDTH: f32 = 230.0;

/// Space on each side of the line between the two editor columns, in points.
const COLUMN_GAP: f32 = 16.0;

const SAVE_SHORTCUT: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);

fn slot_title(index: usize, profile: &Profile) -> String {
    let name = profile.name();
    if name.is_empty() {
        format!("{}  Profile {}", index + 1, index + 1)
    } else {
        format!("{}  {name}", index + 1)
    }
}
