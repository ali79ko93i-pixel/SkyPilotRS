#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod capture;
mod config;
mod input;
mod overlay;
mod providers;
mod safety;
mod theme;
mod ui;
mod voice;

fn main() -> eframe::Result<()> {
    input::enable_per_monitor_dpi_v2();

    let cfg = config::AppConfig::load();
    let flags = safety::SafetyFlags::default();
    input::spawn_safety_hooks(flags.clone(), cfg.pause_on_mouse_move);
    let overlay = overlay::spawn_overlay();

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([620.0, 620.0])
            .with_min_inner_size([500.0, 420.0])
            .with_always_on_top()
            .with_title("SkyPilotRS v1.0"),
        ..Default::default()
    };

    eframe::run_native(
        "SkyPilotRS v1.0",
        options,
        Box::new(move |cc| Ok(Box::new(ui::SkyPilotApp::new(cc, cfg, flags, overlay)))),
    )
}
