//! The left editor column: DPI steps, report rates and lighting.

use cheese_core::profile::{Binding, DPI_STEPS, Profile, Special};
use cheese_engine::{Command, MouseState};
use eframe::egui::{self, ComboBox, DragValue, Grid, RichText, Ui};

use crate::lighting::lighting_editor;

/// Width of a DPI field, in points: room for "44000 DPI".
const DPI_FIELD_WIDTH: f32 = 90.0;

pub(crate) fn settings_column(
    ui: &mut Ui,
    profile: &Profile,
    state: &MouseState,
    commands: &mut Vec<Command>,
) {
    ui.label(RichText::new("DPI steps").strong());
    ui.add_space(4.0);
    dpi_grid(ui, profile, state, commands);

    ui.add_space(12.0);
    ui.label(RichText::new("Report rate").strong());
    ui.add_space(4.0);
    Grid::new("rates")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            for (slot, offered) in &state.report_rates {
                let slot = *slot;
                let current = profile.report_rate_hz(slot);
                ui.label(slot.label());
                ComboBox::from_id_salt(("rate", slot))
                    .selected_text(current.map_or_else(|| "unknown".to_owned(), rate_text))
                    .show_ui(ui, |ui| {
                        for &hz in offered {
                            if ui
                                .selectable_label(Some(hz) == current, rate_text(hz))
                                .clicked()
                            {
                                commands.push(Command::SetReportRate { slot, hz });
                            }
                        }
                    });
                ui.end_row();
            }
        });

    if let Some(light) = state.lighting {
        ui.add_space(12.0);
        ui.label(RichText::new("Lighting").strong());
        ui.add_space(4.0);
        lighting_editor(ui, light.feature, profile.lighting(light.slot), commands);
    }
}

fn rate_text(hz: u32) -> String {
    format!("{hz} Hz")
}

fn dpi_grid(ui: &mut Ui, profile: &Profile, state: &MouseState, commands: &mut Vec<Command>) {
    let (min, max) = state
        .dpi_ranges
        .as_ref()
        .map_or((100, 25600), |r| (r.min(), r.max()));
    // The shift step only matters when a button holds it; otherwise the
    // column would be a setting with no effect.
    let has_shift_button = (0..state.memory.button_count)
        .any(|i| profile.button(i) == Binding::Special(Special::DpiShift));
    let columns = if has_shift_button { 5 } else { 4 };
    Grid::new("dpi")
        .num_columns(columns)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            ui.label("");
            ui.label("On");
            ui.label("DPI");
            ui.label("Default").on_hover_text(
                "The step the mouse uses when this profile becomes active; the DPI button cycles on from there",
            );
            if has_shift_button {
                ui.label("Sniper (hold)").on_hover_text(
                    "The DPI used while the button set to \"DPI shift (hold)\" is held down",
                );
            }
            ui.end_row();
            for step in 0..DPI_STEPS {
                let current = profile.dpi_step(step);
                let on = current.is_on();
                ui.label(format!("Step {}", step + 1));

                let mut checked = on;
                if ui.checkbox(&mut checked, "").changed() {
                    // Switching a step back on starts a little above the
                    // step before it that is on, or at 800.
                    let dpi = checked.then(|| {
                        (0..step)
                            .rev()
                            .map(|i| profile.dpi_step(i).x)
                            .find(|&x| x != 0)
                            .map_or(800, |x| x.saturating_add(400))
                    });
                    commands.push(Command::SetDpi { step, dpi });
                }

                if on {
                    let mut value = current.x;
                    let speed = state
                        .dpi_ranges
                        .as_ref()
                        .map_or(10, |r| r.step_at(current.x))
                        .max(1);
                    // A fixed width, so the field does not grow and shrink with
                    // its number of digits.
                    let size = [DPI_FIELD_WIDTH, ui.spacing().interact_size.y];
                    let response = ui.add_sized(
                        size,
                        DragValue::new(&mut value)
                            .range(min..=max)
                            .speed(f64::from(speed))
                            .suffix(" DPI"),
                    );
                    if response.changed() {
                        commands.push(Command::SetDpi {
                            step,
                            dpi: Some(value),
                        });
                    }
                    if current.x != current.y {
                        response.on_hover_text(format!(
                            "X {} / Y {}; changing it sets both to the same value",
                            current.x, current.y
                        ));
                    }
                } else {
                    ui.label(RichText::new("off").weak());
                }

                if ui
                    .add_enabled(on, egui::RadioButton::new(profile.default_dpi() == step, ""))
                    .clicked()
                {
                    commands.push(Command::SetDefaultDpi(step));
                }
                if has_shift_button
                    && ui
                        .add_enabled(on, egui::RadioButton::new(profile.shift_dpi() == step, ""))
                        .clicked()
                {
                    commands.push(Command::SetShiftDpi(step));
                }
                ui.end_row();
            }
        });
}
