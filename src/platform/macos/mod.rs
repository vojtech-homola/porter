//! macOS desktop integrations. Runtime files belong only to the current account.
pub mod activation;
pub(crate) mod keychain;
pub mod process;
pub mod socket;

use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

pub fn random_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    // SAFETY: the buffer is writable for its entire length.
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn namespace(path: &Path) -> io::Result<String> {
    Ok(digest(normalize_path(path)?.as_os_str().as_bytes()))
}

/// Canonicalize the existing prefix, including symlinks, even before the file exists.
pub fn normalize_path(path: &Path) -> io::Result<PathBuf> {
    normalize_path_inner(path, 0)
}
fn normalize_path_inner(path: &Path, links: usize) -> io::Result<PathBuf> {
    if links > 40 {
        return Err(io::Error::other("Too many configuration path symlinks"));
    }
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    match fs::canonicalize(&path) {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or(e)?;
            if let Ok(target) = fs::read_link(&path) {
                return normalize_path_inner(&parent.join(target), links + 1);
            }
            let mut parent = normalize_path_inner(parent, links)?;
            match path.components().next_back() {
                Some(std::path::Component::Normal(name)) => Ok(parent.join(name)),
                Some(std::path::Component::ParentDir) => {
                    parent.pop();
                    Ok(parent)
                }
                _ => Err(io::Error::other("Invalid configuration path")),
            }
        }
        Err(e) => Err(e),
    }
}

pub fn private_directory(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

pub fn runtime_directory() -> io::Result<PathBuf> {
    // Darwin Unix socket paths are limited to 104 bytes; TMPDIR is often too long.
    let path = PathBuf::from(format!("/private/tmp/porter-{}", unsafe {
        libc::geteuid()
    }));
    private_directory(&path)?;
    check_private_directory(&path)?;
    Ok(path)
}

fn check_private_directory(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    // SAFETY: geteuid has no arguments or memory preconditions.
    if !m.is_dir() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
        return Err(io::Error::other(format!(
            "{} must be an owner-only directory",
            path.display()
        )));
    }
    Ok(())
}

pub fn private_file(options: &mut OpenOptions) -> &mut OpenOptions {
    options
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
}

pub fn parent_pid(pid: u32) -> io::Result<u32> {
    let info = libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(pid as i32, 0)
        .map_err(io::Error::other)?;
    Ok(info.pbi_ppid)
}

pub fn atomic_replace(target: &Path, temp: &Path, backup: &Path) -> io::Result<()> {
    let dir = File::open(
        target
            .parent()
            .ok_or_else(|| io::Error::other("Missing configuration directory"))?,
    )?;
    match File::open(target) {
        Ok(mut original) => {
            let staged = backup.with_extension(format!("bak.{}.tmp", random_token()?));
            let mut file =
                private_file(OpenOptions::new().write(true).create_new(true)).open(&staged)?;
            io::copy(&mut original, &mut file)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&staged, backup)?;
            dir.sync_all()?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::rename(temp, target)?;
    dir.sync_all()
}

pub fn set_dock_visible(visible: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

    let mtm = MainThreadMarker::new().expect("Porter's UI runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    let policy = if visible {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    if app.activationPolicy() != policy && !app.setActivationPolicy(policy) {
        eprintln!("Could not change Porter's Dock visibility");
    }
}

pub fn show_startup_error(message: &str) {
    eprintln!("Porter cannot start: {message}");
    struct ErrorWindow(String);
    impl eframe::App for ErrorWindow {
        fn ui(&mut self, root: &mut eframe::egui::Ui, _: &mut eframe::Frame) {
            eframe::egui::CentralPanel::default().show(root, |ui| {
                ui.heading("Porter cannot start");
                ui.label(&self.0);
                if ui.button("Close").clicked() {
                    ui.ctx()
                        .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
                }
            });
        }
    }
    let message = message.to_owned();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([520.0, 180.0]),
        ..eframe::NativeOptions::default()
    };
    let _ = eframe::run_native(
        "Porter cannot start",
        options,
        Box::new(|_| Ok(Box::new(ErrorWindow(message)))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configuration_names_are_case_sensitive_and_resolve_symlinks() {
        let dir = tempfile::tempdir_in("/private/tmp").unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.path().join("alias")).unwrap();
        assert_eq!(
            namespace(&dir.path().join("real/config")).unwrap(),
            namespace(&dir.path().join("alias/config")).unwrap()
        );
        assert_ne!(
            namespace(&dir.path().join("A")).unwrap(),
            namespace(&dir.path().join("a")).unwrap()
        );
        std::os::unix::fs::symlink("real/config", dir.path().join("config-link")).unwrap();
        assert_eq!(
            namespace(&dir.path().join("config-link")).unwrap(),
            namespace(&dir.path().join("real/config")).unwrap()
        );
        assert_eq!(
            normalize_path(&dir.path().join("missing/../real/config")).unwrap(),
            dir.path().join("real/config")
        );
    }
    #[test]
    fn replacement_preserves_previous_version_and_private_permissions() {
        let dir = tempfile::tempdir_in("/private/tmp").unwrap();
        let primary = dir.path().join("config");
        let backup = dir.path().join("config.bak");
        let temp = dir.path().join("new");
        fs::write(&primary, b"old").unwrap();
        fs::write(&temp, b"new").unwrap();
        atomic_replace(&primary, &temp, &backup).unwrap();
        assert_eq!(fs::read(primary).unwrap(), b"new");
        assert_eq!(fs::read(&backup).unwrap(), b"old");
        assert_eq!(fs::metadata(backup).unwrap().mode() & 0o777, 0o600);
    }
    #[test]
    fn failed_backup_replacement_keeps_primary_new_file_and_recovery_copy() {
        let dir = tempfile::tempdir_in("/private/tmp").unwrap();
        let primary = dir.path().join("config");
        let backup = dir.path().join("config.bak");
        let temp = dir.path().join("new");
        fs::write(&primary, b"old").unwrap();
        fs::write(&temp, b"new").unwrap();
        fs::create_dir(&backup).unwrap();
        assert!(atomic_replace(&primary, &temp, &backup).is_err());
        assert_eq!(fs::read(primary).unwrap(), b"old");
        assert_eq!(fs::read(temp).unwrap(), b"new");
        let recovery = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("config.bak."))
            .unwrap();
        assert_eq!(fs::read(recovery.path()).unwrap(), b"old");
    }
}
