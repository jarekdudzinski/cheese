//! The mouse report window: shows the report as it would be shared, and
//! copies it, saves it or opens a GitHub issue for it.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use cheese_engine::{Busy, Command, Engine};
use eframe::egui::{self, Ui};

/// The new-issue page, with the form for mouse reports.
const ISSUE_URL: &str =
    "https://github.com/jarekdudzinski/cheese/issues/new?template=mouse-report.yml";
const WINDOW_SIZE: [f32; 2] = [760.0, 560.0];

/// The report window's own state: the save dialog while it is open.
#[derive(Default)]
pub struct ReportView {
    /// The chosen path arrives here; `None` inside when cancelled.
    save_dialog: Option<Receiver<Option<PathBuf>>>,
}

/// Draws the report window while a report is open.
pub fn report_window(
    ui: &mut Ui,
    engine: &Engine,
    view: &mut ReportView,
    commands: &mut Vec<Command>,
) {
    if let Some(answer) = &view.save_dialog {
        match answer.try_recv() {
            Ok(Some(path)) => {
                commands.push(Command::SaveReport(path));
                view.save_dialog = None;
            }
            Ok(None) | Err(TryRecvError::Disconnected) => view.save_dialog = None,
            Err(TryRecvError::Empty) => {}
        }
    }
    let Some(text) = engine.report_text() else {
        return;
    };
    let ctx = ui.ctx().clone();
    let mut open = true;
    egui::Window::new("Mouse report")
        .open(&mut open)
        .default_size(WINDOW_SIZE)
        .collapsible(false)
        .show(&ctx, |ui| {
            ui.label(
                "This report describes your mouse so that support for it can be checked or \
                 added: what the mouse says about itself, the profiles stored in it, and the \
                 messages Cheese exchanged with it. It holds no serial number and nothing \
                 about your computer.",
            );
            ui.label(
                "To share it, press \"Open GitHub issue\": the report is copied, and you paste \
                 it into the form.",
            );
            ui.add_space(4.0);
            let mut blank = engine.report_blank_names();
            if engine.report_names_blankable() {
                if ui.checkbox(&mut blank, "Leave out profile names").changed() {
                    commands.push(Command::SetReportBlankNames(blank));
                }
            } else {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Profile names stay in this report: where this mouse keeps them is not known.",
                );
            }
            ui.horizontal(|ui| {
                if ui.button("Open GitHub issue").clicked() {
                    ctx.copy_text(text.to_owned());
                    ctx.open_url(egui::OpenUrl::new_tab(ISSUE_URL));
                }
                if ui.button("Copy").clicked() {
                    ctx.copy_text(text.to_owned());
                }
                let can_save = view.save_dialog.is_none() && engine.busy().is_none();
                if ui
                    .add_enabled(can_save, egui::Button::new("Save as…"))
                    .clicked()
                {
                    view.save_dialog = Some(ask_for_path(&ctx, engine.report_file_name()));
                }
                if engine.busy() == Some(Busy::SavingReport) {
                    ui.spinner();
                } else if let Some(notice) = engine.report_notice() {
                    ui.label(notice);
                }
            });
            ui.separator();
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                // Read-only, but selectable.
                let mut shown = text;
                ui.add(
                    egui::TextEdit::multiline(&mut shown)
                        .code_editor()
                        .desired_width(f32::INFINITY),
                );
            });
        });
    if !open {
        commands.push(Command::CloseReport);
    }
}

/// Opens the save dialog on a helper thread (a blocking dialog must not run
/// inside the event loop); the answer arrives on the returned channel.
fn ask_for_path(ctx: &egui::Context, file_name: String) -> Receiver<Option<PathBuf>> {
    let dialog = rfd::AsyncFileDialog::new()
        .set_file_name(file_name)
        .add_filter("Text", &["txt"])
        .save_file();
    let (sender, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    // If the thread cannot start, the sender is dropped with it, which
    // reads as cancelled.
    let _ = std::thread::Builder::new()
        .name("save-dialog".to_owned())
        .spawn(move || {
            let path = pollster::block_on(dialog).map(|handle| handle.path().to_path_buf());
            let _ = sender.send(path);
            ctx.request_repaint();
        });
    receiver
}
