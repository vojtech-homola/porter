//! Stage beside the installation so both renames stay on the same filesystem.
//! A copy of the verified new executable runs the update. Keeping it separate
//! lets Windows move the staged executable while the helper is running.
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

#[cfg(windows)]
const APP: &str = "porter.exe";
#[cfg(target_os = "macos")]
const APP: &str = "Porter.app";
const PREFIX: &str = ".porter-update-";
#[cfg(windows)]
const HELPER: &str = "porter-updater.exe";
#[cfg(target_os = "macos")]
const HELPER: &str = "porter-updater";

fn executable(app: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    return app.join("Contents/MacOS/porter");
    #[cfg(windows)]
    return app.to_owned();
}

fn current_executable() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    // Both the macOS command and its installation directory may be symlinks.
    // The helper and the app must agree on the parent of the ready marker.
    #[cfg(target_os = "macos")]
    let exe = exe.canonicalize()?;
    Ok(exe)
}

fn installation() -> Result<PathBuf> {
    let exe = current_executable()?;
    let app = exe
        .ancestors()
        .find(|p| p.ends_with(APP) && executable(p) == exe)
        .context("Run the installed copy of Porter to update it.")?;
    Ok(app.to_owned())
}

pub fn stage(bytes: &[u8]) -> Result<TempDir> {
    let app = installation()?;
    let mut builder = tempfile::Builder::new();
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder
        .prefix(PREFIX)
        .tempdir_in(app.parent().unwrap())
        .context("Cannot write to the installation folder")?;
    let staged = dir.path().join(APP);
    #[cfg(windows)]
    {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        let mut exe = archive.by_name(APP)?;
        let mut file = fs::File::create_new(&staged)?;
        std::io::copy(&mut exe, &mut file)?;
    }
    #[cfg(target_os = "macos")]
    {
        let archive = dir.path().join("download.zip");
        fs::write(&archive, bytes)?;
        ensure!(
            Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(&archive)
                .arg(dir.path())
                .status()?
                .success(),
            "Cannot unpack Porter.app"
        );
        fs::remove_file(archive)?;
        ensure!(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict"])
                .arg(&staged)
                .status()?
                .success(),
            "Invalid app bundle signature"
        );
    }
    copy_helper(dir.path())?;
    Ok(dir)
}

fn copy_helper(dir: &Path) -> Result<()> {
    let exe = executable(&dir.join(APP));
    ensure!(exe.is_file(), "Missing application in ZIP");
    fs::copy(exe, dir.join(HELPER)).context("Cannot prepare the new update helper")?;
    Ok(())
}

fn detached(exe: PathBuf) -> Command {
    // Neither the helper nor the tray should keep terminal pipes open.
    let mut cmd = Command::new(exe);
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

fn start_and_wait(cmd: &mut Command, ready: &Path, timeout: Duration) -> Result<Child> {
    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("Process exited during startup ({status})");
        }
        if ready.is_file() {
            return Ok(child);
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            bail!("Timed out waiting for startup");
        }
        thread::sleep(Duration::from_millis(100));
    }
}

const RUNNING: &str = ".porter-running";
const RESTART: &str = ".porter-restart";

fn marker(path: &Path) -> std::io::Result<fs::File> {
    fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

// Different helpers have separate staging directories but replace the same app.
// Take this lock before acknowledging a handoff and hold it through rollback.
fn lock_installation(parent: &Path) -> Result<fs::File> {
    let lock = marker(&parent.join(".porter-install.lock"))?;
    lock.try_lock()
        .context("An installation is already in progress")?;
    Ok(lock)
}

/// Each configuration can have its own instance. A shared lock keeps the
/// helper from replacing the executable while any of them are still running.
pub struct RunningApp {
    request: PathBuf,
    last_check: Instant,
}

impl RunningApp {
    pub fn register() -> Option<Self> {
        let app = installation().ok()?;
        let parent = app.parent()?;
        let lock = marker(&parent.join(RUNNING)).ok()?;
        lock.try_lock_shared().ok()?;
        // The executable is still in use during egui teardown.
        // Let the OS release this lock at process exit, as in handoff().
        std::mem::forget(lock);
        Some(Self {
            request: parent.join(RESTART),
            last_check: Instant::now(),
        })
    }

    pub fn restart_requested(&mut self) -> bool {
        if self.last_check.elapsed() < Duration::from_secs(1) {
            return false;
        }
        self.last_check = Instant::now();
        locked(&self.request).unwrap_or(false)
    }
}

fn locked(path: &Path) -> std::io::Result<bool> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

fn close_app(parent: &Path, timeout: Duration) -> Result<()> {
    let running = parent.join(RUNNING);
    if !locked(&running)? {
        return Ok(());
    }
    let path = parent.join(RESTART);
    let request = marker(&path)?;
    request
        .try_lock()
        .context("An update is already in progress")?;
    println!("Waiting for Porter to quit. Stop active tunnels and close custom configurations…");
    let deadline = Instant::now() + timeout;
    while locked(&running)? && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(100));
    }
    // Cancel the request on timeout too, even if a concurrent process spawn
    // temporarily holds another reference to this descriptor.
    request.unlock()?;
    drop(request);
    let _ = fs::remove_file(path);
    ensure!(
        !locked(&running)?,
        "Quit Porter through the tray menu and retry."
    );
    Ok(())
}

pub fn launch_from_terminal(dir: TempDir) -> Result<()> {
    handoff(dir, None, |parent| {
        close_app(parent, Duration::from_secs(20))
    })
}

pub fn launch(dir: TempDir, config: Option<&Path>) -> Result<()> {
    handoff(dir, config, |_| Ok(()))
}

fn handoff(
    dir: TempDir,
    config: Option<&Path>,
    before_exit: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let lock = fs::File::create_new(dir.path().join("running"))?;
    lock.lock()?;
    let mut cmd = detached(dir.path().join(HELPER));
    cmd.arg("--apply-update");
    if let Some(path) = config {
        cmd.arg(path);
    }
    let ready = dir.path().join("helper-ready");
    let mut helper = start_and_wait(&mut cmd, &ready, Duration::from_secs(10))
        .context("Cannot start the new update helper")?;
    // Only an acknowledged handoff authorizes installation after the lock is released.
    if let Err(error) = before_exit(dir.path().parent().unwrap())
        .and_then(|()| fs::rename(ready, dir.path().join("apply")).map_err(Into::into))
    {
        // Without the apply marker the helper exits as soon as we unlock.
        // Wait for Windows to release the executable before TempDir cleans up.
        drop(lock);
        helper
            .wait()
            .context("Cannot wait for the cancelled update helper")?;
        return Err(error);
    }
    // The OS releases this lock when the process exits.
    std::mem::forget(lock);
    let _ = dir.keep();
    Ok(())
}

fn workspace() -> Result<PathBuf> {
    let helper = current_executable()?;
    let dir = helper.parent().context("Missing helper folder")?;
    ensure!(
        helper.ends_with(HELPER) && is_workspace(dir),
        "Invalid update helper location"
    );
    Ok(dir.to_owned())
}

/// The release installers stage a verified package next to the destination and
/// launch a separate copy of the binary, just like an in-app update.
pub fn install() -> Result<()> {
    let dir = workspace()?;
    let parent = dir.parent().unwrap();
    let _lock = lock_installation(parent)?;
    ensure!(
        !locked(&parent.join(RUNNING))?,
        "Quit Porter through the tray menu and retry."
    );
    let app = parent.join(APP);
    ensure!(
        executable(&dir.join(APP)).is_file(),
        "Missing staged Porter"
    );
    ensure!(
        !app.exists() || executable(&app).is_file(),
        "Unexpected installation at {}",
        app.display()
    );
    fs::File::create_new(dir.join("running"))?;
    install_and_start(&app, &dir, &mut detached(executable(&app)))
}

pub fn apply() -> Result<()> {
    let workspace = workspace()?;
    let dir = workspace.as_path();
    let parent = dir.parent().unwrap();
    let _lock = lock_installation(parent)?;
    let app = parent.join(APP);
    ensure!(
        executable(&app).is_file() && executable(&dir.join(APP)).is_file(),
        "Missing installed or staged Porter"
    );
    let file = fs::File::open(dir.join("running"))?;
    let mut signaled = false;
    let deadline = Instant::now() + Duration::from_secs(30);
    while let Err(e) = file.try_lock() {
        if !matches!(e, fs::TryLockError::WouldBlock) {
            return Err(e).context("Cannot monitor the running application");
        }
        if !signaled {
            fs::File::create_new(dir.join("helper-ready"))?;
            signaled = true;
        }
        ensure!(Instant::now() < deadline, "Porter did not exit in time");
        thread::sleep(Duration::from_millis(100));
    }
    drop(file);
    if !dir.join("apply").is_file() {
        return Ok(());
    }
    ensure!(
        !locked(&parent.join(RUNNING))?,
        "Close other copies of Porter and retry."
    );
    let mut start = detached(executable(&app));
    if let Some(path) = env::args_os().nth(2) {
        start.arg("--config").arg(path);
    }
    let result = install_and_start(&app, dir, &mut start);
    if result.is_err() && app.exists() && !dir.join("previous").exists() {
        start
            .env_remove("PORTER_UPDATE_DIR")
            .spawn()
            .context("Cannot restart previous version")?;
    }
    result?;
    let _ = fs::remove_file(dir.join("apply"));
    let _ = fs::remove_file(dir.join("running"));
    let _ = fs::remove_file(dir.join("ready"));
    #[cfg(target_os = "macos")]
    {
        let _ = fs::remove_file(dir.join(HELPER));
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

fn install_and_start(app: &Path, dir: &Path, start: &mut Command) -> Result<()> {
    replace(app, dir, || {
        start_and_wait(
            start.env("PORTER_UPDATE_DIR", dir),
            &dir.join("ready"),
            Duration::from_secs(45),
        )
        .context("New version failed to start")?;
        Ok(())
    })
}

fn is_workspace(path: &Path) -> bool {
    path.file_name()
        .and_then(|p| p.to_str())
        .is_some_and(|s| s.starts_with(PREFIX))
}

fn replace(app: &Path, dir: &Path, restart: impl FnOnce() -> Result<()>) -> Result<()> {
    let staged = dir.join(APP);
    let backup = dir.join("previous");
    let existing = app.try_exists()?;
    if existing {
        fs::rename(app, &backup).context("Cannot move the current installation")?;
    }
    if let Err(e) = fs::rename(&staged, app) {
        if existing {
            fs::rename(&backup, app)
                .with_context(|| format!("Restore Porter from {}", backup.display()))?;
        }
        return Err(e).context("Cannot install the update");
    }
    if let Err(e) = restart() {
        fs::rename(app, staged).context("Cannot move the failed installation")?;
        if !existing {
            return Err(e);
        }
        fs::rename(&backup, app)
            .with_context(|| format!("Restore Porter from {}", backup.display()))?;
        return Err(e).context("Restored the previous version");
    }
    if existing {
        if backup.is_dir() {
            let _ = fs::remove_dir_all(backup);
        } else {
            let _ = fs::remove_file(backup);
        }
    }
    Ok(())
}

fn startup_dir() -> Option<PathBuf> {
    let dir = env::var_os("PORTER_UPDATE_DIR").map(PathBuf::from)?;
    if !is_workspace(&dir)
        || !installation().is_ok_and(|app| app.parent() == dir.parent())
        || !dir.join("running").is_file()
    {
        return None;
    }
    Some(dir)
}

pub fn starting_update() -> bool {
    startup_dir().is_some()
}

// Signal success only once egui has initialized and the configuration has loaded.
pub fn ready() {
    let Some(dir) = startup_dir() else { return };
    #[cfg(windows)]
    let updating = dir.join("apply").is_file();
    let _ = fs::File::create_new(dir.join("ready"));
    #[cfg(windows)]
    if updating {
        thread::spawn(move || {
            // Windows locks the helper until it exits.
            for _ in 0..100 {
                thread::sleep(Duration::from_millis(100));
                if fs::remove_file(dir.join(HELPER)).is_ok() {
                    let _ = fs::remove_dir(dir);
                    break;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_helper_can_replace_an_installation() {
        let root = tempfile::tempdir().unwrap();
        let first = lock_installation(root.path()).unwrap();
        assert!(lock_installation(root.path()).is_err());
        // A concurrent process spawn can briefly inherit the descriptor on macOS.
        first.unlock().unwrap();
        lock_installation(root.path()).unwrap();
    }

    #[test]
    fn terminal_waits_for_the_running_copy_and_ignores_stale_markers() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path();
        let running = marker(&parent.join(RUNNING)).unwrap();
        let request = parent.join(RESTART);
        close_app(parent, Duration::ZERO).unwrap();
        running.try_lock_shared().unwrap();
        assert!(close_app(parent, Duration::ZERO).is_err());
        assert!(!locked(&request).unwrap());

        thread::scope(|s| {
            let command = s.spawn(|| close_app(parent, Duration::from_secs(5)));
            let deadline = Instant::now() + Duration::from_secs(3);
            while !locked(&request).unwrap() {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            drop(running);
            command.join().unwrap().unwrap();
        });
        assert!(!locked(&request).unwrap());
    }

    #[test]
    fn helper_comes_from_the_staged_application() {
        let dir = tempfile::tempdir().unwrap();
        let staged = executable(&dir.path().join(APP));
        fs::create_dir_all(staged.parent().unwrap()).unwrap();
        fs::write(&staged, b"new version").unwrap();
        copy_helper(dir.path()).unwrap();
        assert_eq!(fs::read(dir.path().join(HELPER)).unwrap(), b"new version");
        assert!(staged.is_file());
    }

    #[test]
    fn successful_process_exit_does_not_signal_readiness() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(env::current_exe().unwrap());
        cmd.arg("--list").stdout(std::process::Stdio::null());
        let ready = dir.path().join("helper-ready");
        let err = start_and_wait(&mut cmd, &ready, Duration::from_secs(5)).unwrap_err();
        assert!(err.to_string().contains("exited during startup"));
    }

    #[test]
    fn first_install_waits_for_startup() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let app = root.path().join(APP);
        fs::write(dir.path().join(APP), "new").unwrap();
        assert!(replace(&app, dir.path(), || bail!("startup failed")).is_err());
        assert!(!app.exists());
        replace(&app, dir.path(), || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(app).unwrap(), "new");
    }

    #[test]
    fn failed_install_or_restart_restores_original() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let app = root.path().join(APP);
        fs::write(&app, "old").unwrap();
        assert!(replace(&app, dir.path(), || Ok(())).is_err());
        assert_eq!(fs::read_to_string(&app).unwrap(), "old");
        fs::write(dir.path().join(APP), "new").unwrap();
        assert!(replace(&app, dir.path(), || bail!("startup failed")).is_err());
        assert_eq!(fs::read_to_string(&app).unwrap(), "old");
        replace(&app, dir.path(), || Ok(())).unwrap();
        assert_eq!(fs::read_to_string(&app).unwrap(), "new");
        assert!(!dir.path().join("previous").exists());
    }
}
