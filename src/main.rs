// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod engine;
mod i18n;
mod icon;
mod keys;
mod socd;
mod tray;
mod update;
mod win;

use config::Config;

/// Ends the app cleanly: the engine thread removes the hook and the tray icon
/// and then exits the process.
pub fn quit() {
    engine::get().quit();
}

fn main() -> eframe::Result {
    let just_updated = std::env::args().any(|a| a == "--updated");
    let Some(_instance) = acquire_instance(just_updated) else {
        win::wake_existing_instance();
        return Ok(());
    };
    update::cleanup_old();

    let minimized_arg = std::env::args().any(|a| a == "--minimized");
    let config = Config::load();
    let start_hidden = minimized_arg || config.start_minimized;

    engine::Engine::start(config);

    let icon = egui_icon();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Kiseki")
            .with_inner_size([880.0, 600.0])
            .with_min_inner_size([720.0, 480.0])
            .with_visible(!start_hidden)
            .with_icon(icon),
        ..Default::default()
    };

    let result = eframe::run_native(
        "Kiseki",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
    );

    // Window was closed for real (not hidden to the tray).
    quit();
    std::thread::sleep(std::time::Duration::from_secs(2));
    result
}

/// Right after an update the old copy may still be shutting down, so give it
/// a few seconds to let go of the single-instance mutex.
fn acquire_instance(wait: bool) -> Option<win::SingleInstance> {
    let attempts = if wait { 50 } else { 1 };
    for _ in 0..attempts {
        if let Some(i) = win::SingleInstance::acquire() {
            return Some(i);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    None
}

fn egui_icon() -> eframe::egui::IconData {
    const SIZE: u32 = 64;
    eframe::egui::IconData {
        rgba: icon::render(SIZE, icon::ACCENT),
        width: SIZE,
        height: SIZE,
    }
}
