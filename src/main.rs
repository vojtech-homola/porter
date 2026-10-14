#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod icon;
mod theme;
use porter::platform::activation as single_instance;
mod tray;
mod ui;
use eframe::egui;
fn main() -> eframe::Result {
    #[cfg(target_os = "macos")]
    if porter::platform::macos::process::run_helper_if_requested() {
        return Ok(());
    }
    if std::env::var_os("PORTER_AUTH_PIPE").is_some()
        || std::env::args().nth(1).as_deref() == Some("--askpass")
    {
        if porter::auth::run_helper().is_err() {
            std::process::exit(1);
        }
        return Ok(());
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut path = if !args.is_empty() {
        if args.len() == 2 && args[0] == "--config" {
            std::path::PathBuf::from(&args[1])
        } else {
            fatal("Usage: porter [--config PATH]");
            return Ok(());
        }
    } else {
        match porter::config::default_config_path() {
            Ok(path) => path,
            Err(e) => {
                fatal(&e);
                return Ok(());
            }
        }
    };
    if path.is_relative() {
        match std::env::current_dir() {
            Ok(dir) => path = dir.join(path),
            Err(e) => {
                fatal(&e.to_string());
                return Ok(());
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        path = match porter::platform::macos::normalize_path(&path) {
            Ok(path) => path,
            Err(e) => {
                fatal(&e.to_string());
                return Ok(());
            }
        };
    }
    let instance = match single_instance::acquire(&path) {
        Ok(single_instance::SingleInstanceStart::Primary(s)) => s,
        Ok(single_instance::SingleInstanceStart::AlreadyRunning) => return Ok(()),
        Err(e) => {
            fatal(&e);
            return Ok(());
        }
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Porter")
            .with_icon(icon::egui_icon())
            .with_inner_size([720.0, 620.0])
            .with_min_inner_size([720.0, 460.0]),
        ..eframe::NativeOptions::default()
    };
    eframe::run_native(
        "Porter",
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(app::PorterApp::new(
                path,
                instance,
                cc.egui_ctx.clone(),
            )))
        }),
    )
}
fn fatal(message: &str) {
    porter::platform::show_startup_error(message);
}
