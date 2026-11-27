//! The lighting section: effect, colours, cycle time and brightness.

use cheese_core::profile::{Lighting, LightingFeature, MAX_PERIOD_MS, MIN_PERIOD_MS, Rgb};
use cheese_engine::Command;
use eframe::egui::{self, ComboBox, Grid, Ui};

/// Colour, speed and brightness carried over when switching effects, so
/// trying another effect does not lose the colour.
fn lighting_parts(lighting: Lighting) -> (Rgb, Rgb, u16, u8) {
    const WHITE: Rgb = [255, 255, 255];
    const DEFAULT_PERIOD_MS: u16 = 5000;
    match lighting {
        Lighting::Static { colour } => (colour, WHITE, DEFAULT_PERIOD_MS, 100),
        Lighting::Breathing {
            colour,
            period_ms,
            brightness,
        } => (colour, WHITE, period_ms, brightness),
        Lighting::TwoColour {
            first,
            second,
            period_ms,
            brightness,
        } => (first, second, period_ms, brightness),
        Lighting::Off | Lighting::Other(_) => (WHITE, [0x3f, 0xe1, 0xff], DEFAULT_PERIOD_MS, 100),
    }
}

fn lighting_name(lighting: Lighting) -> &'static str {
    match lighting {
        Lighting::Off => "Off",
        Lighting::Static { .. } => "Static colour",
        Lighting::Breathing { .. } => "Breathing",
        Lighting::TwoColour { .. } => "Two-colour wave",
        Lighting::Other(_) => "Other (kept as is)",
    }
}

pub(crate) fn lighting_editor(
    ui: &mut Ui,
    feature: LightingFeature,
    lighting: Lighting,
    commands: &mut Vec<Command>,
) {
    let (first, second, period_ms, brightness) = lighting_parts(lighting);
    let choices = [
        Lighting::Off,
        Lighting::Static { colour: first },
        Lighting::Breathing {
            colour: first,
            period_ms,
            brightness,
        },
        Lighting::TwoColour {
            first,
            second,
            period_ms,
            brightness,
        },
    ];
    Grid::new("lighting")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Effect");
            ComboBox::from_id_salt("effect")
                .selected_text(lighting_name(lighting))
                .show_ui(ui, |ui| {
                    for choice in choices.into_iter().filter(|&c| feature.offers(c)) {
                        let current =
                            std::mem::discriminant(&choice) == std::mem::discriminant(&lighting);
                        if ui
                            .selectable_label(current, lighting_name(choice))
                            .clicked()
                            && !current
                        {
                            commands.push(Command::SetLighting(choice));
                        }
                    }
                });
            ui.end_row();

            let mut edited = lighting;
            match &mut edited {
                Lighting::Static { colour } => {
                    ui.label("Colour");
                    ui.color_edit_button_srgb(colour);
                    ui.end_row();
                }
                Lighting::Breathing {
                    colour,
                    period_ms,
                    brightness,
                } => {
                    ui.label("Colour");
                    ui.color_edit_button_srgb(colour);
                    ui.end_row();
                    timing_rows(ui, period_ms, brightness);
                }
                Lighting::TwoColour {
                    first,
                    second,
                    period_ms,
                    brightness,
                } => {
                    ui.label("Colours");
                    ui.horizontal(|ui| {
                        ui.color_edit_button_srgb(first);
                        ui.label("→");
                        ui.color_edit_button_srgb(second);
                    });
                    ui.end_row();
                    timing_rows(ui, period_ms, brightness);
                }
                Lighting::Off | Lighting::Other(_) => {}
            }
            if edited != lighting {
                commands.push(Command::SetLighting(edited));
            }
        });
}

fn timing_rows(ui: &mut Ui, period_ms: &mut u16, brightness: &mut u8) {
    ui.label("Cycle");
    let mut seconds = f32::from(*period_ms) / 1000.0;
    let range = f32::from(MIN_PERIOD_MS) / 1000.0..=f32::from(MAX_PERIOD_MS) / 1000.0;
    if ui
        .add(
            egui::Slider::new(&mut seconds, range)
                .step_by(0.5)
                .suffix(" s"),
        )
        .changed()
    {
        *period_ms = (seconds * 1000.0).round() as u16;
    }
    ui.end_row();
    ui.label("Brightness");
    ui.add(egui::Slider::new(brightness, 1..=100).suffix(" %"));
    ui.end_row();
}
