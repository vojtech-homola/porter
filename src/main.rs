#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod config;
mod icon;
mod single_instance;
mod ssh_config;
mod tray;
mod tunnel;

use eframe::egui;
use single_instance::SingleInstanceStart;

fn main() -> eframe::Result {
    if std::env::var_os("PORTER_SSH_ASKPASS").is_some() {
        if let Some(password) = std::env::var_os("PORTER_SSH_PASSWORD") {
            print!("{}", password.to_string_lossy());
        }
        return Ok(());
    }

    let single_instance = match single_instance::acquire() {
        Ok(SingleInstanceStart::Primary(single_instance)) => Some(single_instance),
        Ok(SingleInstanceStart::AlreadyRunning) => return Ok(()),
        Err(error) => {
            eprintln!("Could not initialize single-instance guard: {error}");
            None
        }
    };

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Porter")
            .with_icon(icon::egui_icon())
            .with_inner_size([720.0, 460.0])
            .with_min_inner_size([720.0, 460.0]),
        wgpu_options: eframe::WgpuConfiguration::default()
            .with_surface_config(eframe::SurfaceConfig::HIGH_THROUGHPUT),
        ..Default::default()
    };

    eframe::run_native(
        "Porter",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(app::PorterApp::new(
                single_instance,
                cc.egui_ctx.clone(),
            )))
        }),
    )
}
