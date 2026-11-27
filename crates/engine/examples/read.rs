//! Reads the connected mice and prints their profiles; changes nothing.
//! `cargo run -p cheese-engine --example read [-- --hex | --report]`;
//! `--hex` also prints each profile sector, for working out a new profile
//! format, and `--report` prints the mouse report the app's Report button
//! makes (profile names left out) instead.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cheese_core::binding_label;
use cheese_core::profile::DPI_STEPS;
use cheese_engine::{Command, Engine};

fn wait(engine: &mut Engine) {
    let start = Instant::now();
    while engine.busy().is_some() && start.elapsed() < Duration::from_secs(30) {
        engine.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn main() {
    let report = std::env::args().any(|a| a == "--report");
    let mut engine = Engine::with_system_devices(Arc::new(|| {}));
    wait(&mut engine);
    for i in 0..engine.mice().len().max(1) {
        if i > 0 {
            engine.execute(Command::SelectMouse(i));
            wait(&mut engine);
            println!();
        }
        if report && !engine.mice().is_empty() {
            engine.execute(Command::MakeReport);
            wait(&mut engine);
            match engine.report_text() {
                Some(text) => print!("{text}"),
                None => println!("error: {:?}", engine.error()),
            }
        } else {
            print_mouse(&engine);
        }
    }
}

fn print_mouse(engine: &Engine) {
    for problem in engine.problems() {
        println!("problem: {problem}");
    }
    if let Some(error) = engine.error() {
        println!("error: {error}");
    }
    let Some(state) = engine.mouse() else {
        println!("no mouse");
        return;
    };
    println!(
        "{} on {:?}, battery {:?}",
        state.name,
        engine.mice(),
        state.battery
    );
    println!(
        "{:?}, lighting {:?}, onboard mode {}, active sector {:#06x}",
        state.memory, state.lighting, state.onboard_mode, state.active_sector
    );
    let ranges = state.dpi_ranges.as_ref();
    println!(
        "DPI {:?}..{:?}",
        ranges.map(|r| r.min()),
        ranges.map(|r| r.max())
    );
    let profiles = state
        .factory
        .iter()
        .map(|(sector, p)| (format!("factory {sector:#06x}"), Some(p)))
        .chain(state.slots.iter().map(|s| {
            (
                format!("slot {} enabled {}", s.sector, s.enabled),
                s.profile.as_ref(),
            )
        }));
    for (title, profile) in profiles {
        let Some(p) = profile else {
            println!("{title}: empty");
            continue;
        };
        if std::env::args().any(|a| a == "--hex") {
            // The last two bytes are the CRC as this app would write it.
            for (i, row) in p.to_sector().chunks(32).enumerate() {
                let hex: String = row.iter().map(|b| format!("{b:02x} ")).collect();
                println!("  {:03x}  {hex}", i * 32);
            }
        }
        let dpis: Vec<u16> = (0..DPI_STEPS).map(|i| p.dpi_step(i).x).collect();
        let buttons: Vec<String> = (0..state.memory.button_count)
            .map(|i| binding_label(p.button(i)))
            .collect();
        println!(
            "{title}: name {:?}, rate {:?} Hz, DPI {dpis:?} default {} shift {}, buttons {buttons:?}",
            p.name(),
            p.rate_slots()
                .map(|s| p.report_rate_hz(s))
                .collect::<Vec<_>>(),
            p.default_dpi(),
            p.shift_dpi()
        );
    }
}
