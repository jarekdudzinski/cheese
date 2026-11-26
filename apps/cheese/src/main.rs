// Release builds on Windows open no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::backtrace::Backtrace;
use std::path::PathBuf;

use cheese_engine::{Engine, log, platform};

fn main() {
    let settings_dir = platform::settings_dir();
    install_panic_hook(settings_dir.clone());

    if let Err(e) = cheese_ui_egui::run(Engine::with_system_devices) {
        let message = format!(
            "The window could not be opened: {e}\n\nThis usually means no usable graphics driver was found."
        );
        if let Some(dir) = &settings_dir {
            log::append(dir, &message);
        }
        eprintln!("{message}");
        cheese_ui_egui::show_startup_error(&message);
    }
}

/// Writes panics to the log file: release builds may have no console.
fn install_panic_hook(settings_dir: Option<PathBuf>) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if let Some(dir) = &settings_dir {
            log::append(dir, &format!("{info}\n{}", Backtrace::force_capture()));
        }
        default_hook(info);
    }));
}
