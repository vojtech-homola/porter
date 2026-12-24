#![cfg_attr(windows, windows_subsystem = "windows")]
mod app;
mod icon;
mod theme;
use porter::platform::activation as single_instance;
mod tray;
mod ui;
mod update;
use eframe::egui;
use std::path::PathBuf;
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
    let arg = std::env::args_os().nth(1);
    let alias = std::env::args_os()
        .next()
        .is_some_and(|name| PathBuf::from(name).ends_with("porterupdate"));
    if alias || arg.as_deref() == Some(std::ffi::OsStr::new("update")) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
            // The tray executable uses the GUI subsystem. Only CLI invocations need a console.
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
        if std::env::args_os().nth(if alias { 1 } else { 2 }).is_some() {
            eprintln!("Usage: porter update");
            std::process::exit(2);
        }
        if let Err(error) = update::command() {
            eprintln!("Update failed. {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arg.as_deref() == Some(std::ffi::OsStr::new("--install")) {
        if let Err(error) = update::install::install() {
            eprintln!("Installation failed. {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if arg.as_deref() == Some(std::ffi::OsStr::new("--apply-update")) {
        if let Err(error) = update::install::apply() {
            fatal(&format!("Update failed. {error:#}"));
        }
        return Ok(());
    }
    let mut background = false;
    let mut custom_path = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match (arg.to_str(), args.len()) {
            (Some("--background"), _) => background = true,
            (Some("--config"), 1..) => custom_path = args.next().map(PathBuf::from),
            _ => {
                fatal("Usage: porter [--background] [--config PATH] or porter update");
                return Ok(());
            }
        }
    }
    let custom_config = custom_path.is_some();
    let mut path = match custom_path.map_or_else(porter::config::default_config_path, Ok) {
        Ok(path) => path,
        Err(e) => {
            fatal(&e);
            return Ok(());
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
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(move |builder| {
            if background {
                use winit::platform::macos::EventLoopBuilderExtMacOS;
                builder.with_activate_ignoring_other_apps(false);
            }
        })),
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
                custom_config,
                background,
            )))
        }),
    )
}
fn fatal(message: &str) {
    porter::platform::show_startup_error(message);
}
