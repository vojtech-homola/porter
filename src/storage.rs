//! Exclusive, recoverable storage; the UI only communicates with the worker.
use crate::{
    config::{self, AppConfig},
    platform,
};
#[cfg(any(windows, test))]
use std::fs;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
/// UI-independent save coordination. Callers supply time, so debounce/failure/shutdown
/// behavior can be tested without sleeping or touching a real filesystem.
#[derive(Default)]
pub struct PersistenceState {
    pub revision: u64,
    pub saved_revision: u64,
    pub saving: Option<u64>,
    pub save_at: Option<std::time::Instant>,
    pub error: Option<String>,
}
impl PersistenceState {
    pub fn edited(&mut self, now: std::time::Instant) {
        if let Some(revision) = self.revision.checked_add(1) {
            self.revision = revision;
            self.save_at = Some(now + std::time::Duration::from_millis(400));
            self.error = None;
        } else {
            self.error = Some("Configuration revision space exhausted; restart Porter".into());
        }
    }
    pub fn submitted(&mut self) {
        self.saving = Some(self.revision);
        self.save_at = None;
    }
    pub fn acknowledge(&mut self, revision: u64, result: Result<(), String>) {
        if self.saving != Some(revision) {
            return;
        }
        self.saving = None;
        match result {
            Ok(()) => {
                self.saved_revision = revision;
                if revision == self.revision {
                    self.error = None;
                }
            }
            Err(error) => {
                self.error = Some(error);
                if revision == self.revision {
                    self.save_at = None;
                }
            }
        }
    }
    pub fn can_exit(&self) -> bool {
        self.saving.is_none() && self.revision == self.saved_revision
    }
}
#[derive(Debug, Clone)]
pub enum LoadOutcome {
    Missing(AppConfig),
    Loaded(AppConfig),
    RecoveryRequired(String),
}
impl LoadOutcome {
    pub fn config(&self) -> Option<&AppConfig> {
        match self {
            Self::Missing(c) | Self::Loaded(c) => Some(c),
            Self::RecoveryRequired(_) => None,
        }
    }
}
pub struct ConfigStore {
    path: PathBuf,
    _lock: File,
    writable: bool,
    legacy: Option<Vec<u8>>,
    replacement: Arc<dyn ReplacementBackend>,
}
pub trait ReplacementBackend: Send + Sync {
    fn replace(&self, target: &Path, temporary: &Path, backup: &Path) -> io::Result<()>;
}
struct NativeReplacement;
impl ReplacementBackend for NativeReplacement {
    fn replace(&self, target: &Path, temporary: &Path, backup: &Path) -> io::Result<()> {
        platform::atomic_replace(target, temporary, backup)
    }
}
fn private_options() -> OpenOptions {
    #[cfg(windows)]
    {
        OpenOptions::new()
    }
    #[cfg(target_os = "macos")]
    {
        let mut options = OpenOptions::new();
        crate::platform::macos::private_file(&mut options);
        options
    }
}
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(suffix);
    PathBuf::from(p)
}
fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = vec![];
    File::open(path)?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Configuration exceeds 4 MiB",
        ));
    }
    Ok(data)
}
impl ConfigStore {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        Self::with_backend(path, Arc::new(NativeReplacement))
    }
    pub fn with_backend(
        path: PathBuf,
        replacement: Arc<dyn ReplacementBackend>,
    ) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            #[cfg(windows)]
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            #[cfg(target_os = "macos")]
            crate::platform::macos::private_directory(parent).map_err(|e| e.to_string())?;
        }
        let lock = private_options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(sibling(&path, ".lock"))
            .map_err(|e| format!("Cannot open configuration lock: {e}"))?;
        lock.try_lock()
            .map_err(|e| format!("Cannot acquire exclusive configuration access: {e}"))?;
        Ok(Self {
            path,
            _lock: lock,
            writable: false,
            legacy: None,
            replacement,
        })
    }
    pub fn load(&mut self) -> LoadOutcome {
        self.writable = false;
        self.legacy = None;
        match read_bounded(&self.path) {
            Ok(bytes) => match config::decode(&bytes) {
                Ok((config, legacy)) => {
                    self.writable = true;
                    if legacy {
                        self.legacy = Some(bytes);
                    }
                    LoadOutcome::Loaded(config)
                }
                Err(e) => LoadOutcome::RecoveryRequired(format!(
                    "Cannot load {}: {e}",
                    self.path.display()
                )),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // A backup left by a partial replacement must not be mistaken for a new install.
                if sibling(&self.path, ".bak").exists() {
                    LoadOutcome::RecoveryRequired(
                        "Configuration is missing, but a recovery backup exists".into(),
                    )
                } else {
                    self.writable = true;
                    LoadOutcome::Missing(AppConfig::default())
                }
            }
            Err(e) => {
                LoadOutcome::RecoveryRequired(format!("Cannot read {}: {e}", self.path.display()))
            }
        }
    }
    fn preserve(&self, suffix: &str, bytes: &[u8]) -> Result<(), String> {
        let path = sibling(&self.path, suffix);
        let mut file = match private_options().write(true).create_new(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if read_bounded(&path).map_err(|e| e.to_string())? == bytes {
                    return Ok(());
                }
                return Err(format!(
                    "Recovery backup already exists with different contents: {}",
                    path.display()
                ));
            }
            Err(e) => return Err(e.to_string()),
        };
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())
    }
    pub fn save(&mut self, config: &AppConfig) -> Result<(), String> {
        if !self.writable {
            return Err("Writes are blocked until configuration recovery succeeds".into());
        }
        config.validate()?;
        if let Some(bytes) = &self.legacy {
            self.preserve(".pre-v1.bak", bytes)?;
        }
        let bytes = serde_json::to_vec_pretty(config).map_err(|e| e.to_string())?;
        let mut sequence = 0u64;
        let (temp, mut file) = loop {
            let temp = sibling(
                &self.path,
                &format!(".{}.{}.tmp", std::process::id(), sequence),
            );
            match private_options().write(true).create_new(true).open(&temp) {
                Ok(f) => break (temp, f),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    sequence = sequence
                        .checked_add(1)
                        .ok_or("Temporary file ID exhausted")?
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| {
                format!(
                    "Save failed; recovery file {} retained: {e}",
                    temp.display()
                )
            })?;
        drop(file);
        self.replacement
            .replace(&self.path, &temp, &sibling(&self.path, ".bak"))
            .map_err(|e| {
                format!(
                    "Replacement failed; preserve .bak and {} for recovery: {e}",
                    temp.display()
                )
            })?;
        self.legacy = None;
        Ok(())
    }
    pub fn restore(&mut self) -> Result<AppConfig, String> {
        let bytes = read_bounded(&sibling(&self.path, ".bak")).map_err(|e| e.to_string())?;
        let (c, _) = config::decode(&bytes)?;
        self.recover(c)
    }
    pub fn reset(&mut self) -> Result<AppConfig, String> {
        self.recover(AppConfig::default())
    }
    fn recover(&mut self, c: AppConfig) -> Result<AppConfig, String> {
        match read_bounded(&self.path) {
            Ok(bytes) => self.preserve(".recovery-original.bak", &bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Cannot preserve original; recovery refused: {e}")),
        }
        self.writable = true;
        if let Err(e) = self.save(&c) {
            self.writable = false;
            return Err(e);
        }
        Ok(c)
    }
}
pub enum StoreCommand {
    Load,
    Save { revision: u64, config: AppConfig },
    Restore,
    Reset,
}
#[derive(Debug)]
pub enum StoreEvent {
    Loaded(LoadOutcome),
    Saved {
        revision: u64,
        result: Result<(), String>,
    },
}
pub struct StorageWorker {
    commands: SyncSender<StoreCommand>,
    events: Receiver<StoreEvent>,
}
impl StorageWorker {
    pub fn start(path: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::sync_channel(8);
        let (etx, erx) = mpsc::sync_channel(8);
        thread::spawn(move || {
            let mut store = ConfigStore::open(path.clone());
            let initial = match &mut store {
                Ok(s) => s.load(),
                Err(e) => LoadOutcome::RecoveryRequired(e.clone()),
            };
            let _ = etx.send(StoreEvent::Loaded(initial));
            wake();
            let mut saved_revision = 0;
            while let Ok(command) = rx.recv() {
                if store.is_err() && matches!(command, StoreCommand::Load) {
                    store = ConfigStore::open(path.clone());
                }
                let store = match &mut store {
                    Ok(store) => store,
                    Err(error) => {
                        let _ = etx.send(StoreEvent::Loaded(LoadOutcome::RecoveryRequired(
                            error.clone(),
                        )));
                        wake();
                        continue;
                    }
                };
                let event = match command {
                    StoreCommand::Load => StoreEvent::Loaded(store.load()),
                    StoreCommand::Restore | StoreCommand::Reset => {
                        let result = if matches!(command, StoreCommand::Restore) {
                            store.restore()
                        } else {
                            store.reset()
                        };
                        StoreEvent::Loaded(match result {
                            Ok(c) => LoadOutcome::Loaded(c),
                            Err(e) => LoadOutcome::RecoveryRequired(e),
                        })
                    }
                    StoreCommand::Save { revision, config } => {
                        let result = if revision < saved_revision {
                            Err("Stale save revision rejected".into())
                        } else {
                            store.save(&config)
                        };
                        if result.is_ok() {
                            saved_revision = revision;
                        }
                        StoreEvent::Saved { revision, result }
                    }
                };
                if etx.send(event).is_err() {
                    break;
                }
                wake();
            }
        });
        Self {
            commands: tx,
            events: erx,
        }
    }
    pub fn send(&self, command: StoreCommand) -> Result<(), String> {
        self.commands
            .try_send(command)
            .map_err(|e| format!("Storage worker unavailable or busy: {e}"))
    }
    pub fn events(&self) -> impl Iterator<Item = StoreEvent> + '_ {
        self.events.try_iter()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debounce_tracks_latest_edit_and_matching_revision() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let mut p = PersistenceState::default();
        p.edited(now);
        p.edited(now + Duration::from_millis(100));
        assert_eq!(p.save_at, Some(now + Duration::from_millis(500)));
        p.submitted();
        p.edited(now + Duration::from_millis(200));
        p.acknowledge(2, Ok(()));
        assert!(!p.can_exit());
        assert_eq!(p.saved_revision, 2);
        assert_eq!(p.save_at, Some(now + Duration::from_millis(600)));
        p.submitted();
        p.acknowledge(2, Ok(()));
        assert_eq!(p.saving, Some(3));
        p.acknowledge(3, Ok(()));
        assert!(p.can_exit());
    }
    #[test]
    fn failed_shutdown_save_requires_explicit_retry_or_new_edit() {
        let now = std::time::Instant::now();
        let mut p = PersistenceState::default();
        p.edited(now);
        p.submitted();
        p.acknowledge(1, Err("disk unavailable".into()));
        assert!(!p.can_exit());
        assert!(p.save_at.is_none());
        assert!(p.error.is_some());
        p.edited(now);
        assert!(p.save_at.is_some());
        p.submitted();
        p.acknowledge(2, Ok(()));
        assert!(p.can_exit());
    }
    #[test]
    fn failure_of_older_save_keeps_newer_debounce() {
        let now = std::time::Instant::now();
        let mut p = PersistenceState::default();
        p.edited(now);
        p.submitted();
        p.edited(now);
        p.acknowledge(1, Err("disk".into()));
        assert!(p.save_at.is_some());
        assert!(!p.can_exit());
    }
    #[test]
    fn failed_load_cannot_save_or_write_on_drop() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        fs::write(&p, b"{broken").unwrap();
        {
            let mut s = ConfigStore::open(p.clone()).unwrap();
            assert!(matches!(s.load(), LoadOutcome::RecoveryRequired(_)));
            assert!(s.save(&AppConfig::default()).is_err());
        }
        assert_eq!(fs::read(p).unwrap(), b"{broken");
    }
    #[test]
    fn exclusive_writer_is_enforced() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let s = ConfigStore::open(p.clone()).unwrap();
        assert!(ConfigStore::open(p.clone()).is_err());
        drop(s);
        assert!(ConfigStore::open(p).is_ok());
    }
    #[test]
    fn migration_backup_survives_subsequent_saves() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let old = br#"{"remotes":[]}"#;
        fs::write(&p, old).unwrap();
        let mut s = ConfigStore::open(p.clone()).unwrap();
        let mut c = s.load().config().unwrap().clone();
        s.save(&c).unwrap();
        c.settings.minimize_to_tray = true;
        s.save(&c).unwrap();
        assert_eq!(fs::read(sibling(&p, ".pre-v1.bak")).unwrap(), old);
        assert!(
            !config::decode(&fs::read(sibling(&p, ".bak")).unwrap())
                .unwrap()
                .0
                .settings
                .minimize_to_tray
        );
    }
    #[test]
    fn reset_preserves_corrupt_original() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        fs::write(&p, b"corrupt").unwrap();
        let mut s = ConfigStore::open(p.clone()).unwrap();
        s.load();
        s.reset().unwrap();
        assert_eq!(
            fs::read(sibling(&p, ".recovery-original.bak")).unwrap(),
            b"corrupt"
        );
    }
    #[test]
    fn missing_primary_with_backup_requires_recovery() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        fs::write(sibling(&p, ".bak"), b"{}").unwrap();
        let mut s = ConfigStore::open(p).unwrap();
        assert!(matches!(s.load(), LoadOutcome::RecoveryRequired(_)));
    }
    #[test]
    fn invalid_save_does_not_replace_valid_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let mut s = ConfigStore::open(p.clone()).unwrap();
        s.load();
        s.save(&AppConfig::default()).unwrap();
        let before = fs::read(&p).unwrap();
        let c = AppConfig {
            schema_version: 99,
            ..Default::default()
        };
        assert!(s.save(&c).is_err());
        assert_eq!(fs::read(p).unwrap(), before);
    }
    struct PartialReplacement;
    impl ReplacementBackend for PartialReplacement {
        fn replace(&self, target: &Path, _: &Path, backup: &Path) -> io::Result<()> {
            fs::rename(target, backup)?;
            Err(io::Error::other("simulated replacement interruption"))
        }
    }
    #[test]
    fn interrupted_replacement_retains_backup_and_temporary_then_restores() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let original = serde_json::to_vec(&AppConfig::default()).unwrap();
        fs::write(&p, &original).unwrap();
        {
            let mut store =
                ConfigStore::with_backend(p.clone(), Arc::new(PartialReplacement)).unwrap();
            let c = store.load().config().unwrap().clone();
            assert!(store.save(&c).is_err());
            assert_eq!(fs::read(sibling(&p, ".bak")).unwrap(), original);
            assert_eq!(
                fs::read_dir(d.path())
                    .unwrap()
                    .filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
                    .count(),
                1
            );
        }
        let mut store = ConfigStore::open(p.clone()).unwrap();
        assert!(matches!(store.load(), LoadOutcome::RecoveryRequired(_)));
        store.restore().unwrap();
        assert!(config::decode(&fs::read(p).unwrap()).is_ok());
    }
    #[test]
    fn invalid_backup_cannot_replace_original() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        fs::write(&p, b"original malformed").unwrap();
        fs::write(sibling(&p, ".bak"), b"bad backup").unwrap();
        let mut s = ConfigStore::open(p.clone()).unwrap();
        s.load();
        assert!(s.restore().is_err());
        assert_eq!(fs::read(p).unwrap(), b"original malformed");
    }
    #[test]
    fn unreadable_primary_does_not_become_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        fs::create_dir(&p).unwrap();
        let mut s = ConfigStore::open(p.clone()).unwrap();
        assert!(matches!(s.load(), LoadOutcome::RecoveryRequired(_)));
        assert!(s.save(&AppConfig::default()).is_err());
        assert!(p.is_dir());
    }
    #[test]
    fn worker_rejects_out_of_order_revisions() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let worker = StorageWorker::start(p.clone(), Arc::new(|| {}));
        let c = AppConfig::default();
        worker
            .send(StoreCommand::Save {
                revision: 2,
                config: c.clone(),
            })
            .unwrap();
        worker
            .send(StoreCommand::Save {
                revision: 1,
                config: c,
            })
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut outcomes = vec![];
        while outcomes.len() < 2 {
            for e in worker.events() {
                if let StoreEvent::Saved { revision, result } = e {
                    outcomes.push((revision, result.is_ok()));
                }
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!(outcomes, [(2, true), (1, false)]);
    }
    #[test]
    fn worker_can_retry_after_lock_owner_exits() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("config.json");
        let owner = ConfigStore::open(p.clone()).unwrap();
        let worker = StorageWorker::start(p, Arc::new(|| {}));
        let first = worker
            .events
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(matches!(
            first,
            StoreEvent::Loaded(LoadOutcome::RecoveryRequired(_))
        ));
        drop(owner);
        worker.send(StoreCommand::Load).unwrap();
        let retry = worker
            .events
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(matches!(retry, StoreEvent::Loaded(LoadOutcome::Missing(_))));
    }
}
