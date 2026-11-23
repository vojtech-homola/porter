//! Event-driven tunnel supervision. UI actions never wait for child exit.
use crate::{
    auth::{AuthBroker, AuthPrompt, AuthRequest, PromptKind, Secret},
    config::{Forward, PortConfig, PortId, RemoteConfig, RemoteId, SshTarget},
    credentials::{CredentialCache, CredentialKey, CredentialState, SavedPassword},
    process::{ManagedProcess, NativeProcessBackend, OutputCapture, ProcessBackend},
    ssh::{self, Endpoint},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TunnelKey {
    pub remote_id: RemoteId,
    pub port_id: PortId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttemptId(pub u64);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TunnelStatus {
    Stopped,
    Connecting,
    AwaitingUser,
    Listening,
    Stopping,
    Failed,
    ReconnectWaiting,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Network,
    Authentication,
    HostKey,
    Configuration,
    Executable,
    LocalBind,
    RemoteBind,
    Process,
    Timeout,
    Canceled,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub kind: ErrorKind,
    pub message: String,
}
impl Failure {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSnapshot {
    pub status: TunnelStatus,
    pub attempt: AttemptId,
    pub desired: bool,
    pub active: bool,
    pub endpoint: Option<Endpoint>,
    pub failure: Option<Failure>,
    pub diagnostics: String,
    pub prompt: Option<AuthPrompt>,
    pub retry_count: u8,
    pub retry_in: Option<u64>,
}
impl Default for TunnelSnapshot {
    fn default() -> Self {
        Self {
            status: TunnelStatus::Stopped,
            attempt: AttemptId(0),
            desired: false,
            active: false,
            endpoint: None,
            failure: None,
            diagnostics: String::new(),
            prompt: None,
            retry_count: 0,
            retry_in: None,
        }
    }
}
#[derive(Clone)]
pub struct StartSpec {
    pub key: TunnelKey,
    pub target: SshTarget,
    pub port: PortConfig,
}
impl StartSpec {
    pub fn new(remote: &RemoteConfig, port: &PortConfig) -> Self {
        Self {
            key: TunnelKey {
                remote_id: remote.id,
                port_id: port.id,
            },
            target: remote.target.clone(),
            port: port.clone(),
        }
    }
}
pub enum SupervisorCommand {
    LoadPasswords(Vec<SavedPassword>),
    Start(StartSpec),
    Stop {
        key: TunnelKey,
        remove: bool,
    },
    Forget(RemoteId),
    Answer {
        key: TunnelKey,
        attempt: AttemptId,
        prompt_id: u64,
        answer: Option<Secret>,
    },
    Shutdown,
}
pub struct TunnelSupervisor {
    commands: SyncSender<QueuedCommand>,
    snapshots: Arc<Mutex<Published>>,
    next_command: AtomicU64,
}
struct QueuedCommand {
    ticket: u64,
    command: SupervisorCommand,
}
#[derive(Default)]
struct Published {
    snapshots: HashMap<TunnelKey, TunnelSnapshot>,
    pending_starts: HashMap<TunnelKey, u64>,
    pending_forgets: HashMap<RemoteId, u64>,
    credentials: CredentialState,
    credential_update: Option<CredentialState>,
}
impl Published {
    fn take_credentials(&mut self) -> Option<CredentialState> {
        self.credential_update.take().map(|mut state| {
            // A late publication cannot undo a Forget that the worker has not acknowledged.
            state
                .passwords
                .retain(|saved| !self.pending_forgets.contains_key(&saved.identity.remote));
            state
        })
    }
    fn snapshot(&self) -> HashMap<TunnelKey, TunnelSnapshot> {
        let mut snapshots = self.snapshots.clone();
        for key in self.pending_starts.keys() {
            let s = snapshots.entry(*key).or_default();
            s.active = true;
            s.desired = true;
            if !matches!(s.status, TunnelStatus::Listening | TunnelStatus::Stopping) {
                s.status = TunnelStatus::Connecting;
            }
        }
        snapshots
    }
}
impl TunnelSupervisor {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::with_backend(Arc::new(NativeProcessBackend), wake)
    }
    pub fn with_backend(
        backend: Arc<dyn ProcessBackend>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::with_backend_for_config(backend, wake, None)
    }
    pub fn with_backend_for_config(
        backend: Arc<dyn ProcessBackend>,
        wake: Arc<dyn Fn() + Send + Sync>,
        path: Option<PathBuf>,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel(64);
        let snapshots = Arc::new(Mutex::new(Published::default()));
        let output = snapshots.clone();
        thread::spawn(move || {
            let mut engine = Engine::new(backend);
            engine.cache = CredentialCache::for_config(path.as_deref());
            let origin = Instant::now();
            loop {
                let message = if engine.busy() {
                    rx.recv_timeout(Duration::from_millis(100))
                } else {
                    rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                };
                let mut commands = vec![];
                match message {
                    Ok(command) => commands.push(command),
                    Err(mpsc::RecvTimeoutError::Disconnected) => engine.shutdown = true,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                commands.extend(rx.try_iter());
                let mut acknowledged = vec![];
                let mut forgotten = vec![];
                for QueuedCommand { ticket, command } in commands {
                    if let SupervisorCommand::Start(spec) = &command {
                        acknowledged.push((spec.key, ticket));
                    }
                    if let SupervisorCommand::Forget(remote) = &command {
                        forgotten.push((*remote, ticket));
                    }
                    engine.handle(command, origin.elapsed());
                }
                if engine.shutdown {
                    for entry in engine.entries.values_mut() {
                        entry.desired = false;
                        entry.replacement = None;
                        entry.stop(origin.elapsed(), None);
                    }
                }
                engine.tick(origin.elapsed());
                let next = engine.snapshots(origin.elapsed());
                let mut previous = output.lock().unwrap_or_else(|e| e.into_inner());
                let credentials = engine.cache.state();
                let credentials_changed = previous.credentials != credentials;
                let changed =
                    previous.snapshots != next || !acknowledged.is_empty() || credentials_changed;
                if credentials_changed {
                    previous.credentials = credentials.clone();
                    previous.credential_update = Some(credentials);
                }
                previous.snapshots = next;
                for (key, ticket) in acknowledged {
                    if previous.pending_starts.get(&key) == Some(&ticket) {
                        previous.pending_starts.remove(&key);
                    }
                }
                for (remote, ticket) in forgotten {
                    if previous.pending_forgets.get(&remote) == Some(&ticket) {
                        previous.pending_forgets.remove(&remote);
                    }
                }
                drop(previous);
                if changed {
                    wake();
                }
                if engine.shutdown
                    && engine.entries.values().all(|e| e.run.is_none())
                    && !engine.cache.busy()
                {
                    break;
                }
            }
        });
        Self {
            commands: tx,
            snapshots,
            next_command: AtomicU64::new(1),
        }
    }
    pub fn credentials_pending(&self) -> bool {
        let published = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
        published.credentials.pending || !published.pending_forgets.is_empty()
    }
    pub fn send(&self, command: SupervisorCommand) -> Result<(), String> {
        let ticket = self
            .next_command
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "Command identity space exhausted")?;
        let key = if let SupervisorCommand::Start(spec) = &command {
            Some(spec.key)
        } else {
            None
        };
        let mut published = self.snapshots.lock().unwrap_or_else(|e| e.into_inner());
        let previous = key.and_then(|key| published.pending_starts.insert(key, ticket));
        let forget = if let SupervisorCommand::Forget(remote) = &command {
            Some(*remote)
        } else {
            None
        };
        let previous_forget =
            forget.and_then(|remote| published.pending_forgets.insert(remote, ticket));
        if self
            .commands
            .try_send(QueuedCommand { ticket, command })
            .is_err()
        {
            if let Some(remote) = forget {
                if let Some(old) = previous_forget {
                    published.pending_forgets.insert(remote, old);
                } else {
                    published.pending_forgets.remove(&remote);
                }
            }
            if let Some(key) = key {
                if let Some(old) = previous {
                    published.pending_starts.insert(key, old);
                } else {
                    published.pending_starts.remove(&key);
                }
            }
            return Err("Tunnel supervisor is busy or unavailable; retry the action".into());
        }
        Ok(())
    }
    pub fn snapshots(&self) -> HashMap<TunnelKey, TunnelSnapshot> {
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot()
    }
    pub fn take_credential_update(&self) -> Option<CredentialState> {
        self.snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_credentials()
    }
}
impl Drop for TunnelSupervisor {
    fn drop(&mut self) {
        let _ = self.send(SupervisorCommand::Shutdown);
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Preflight,
    Tunnel,
}
struct Run {
    process: Box<dyn ManagedProcess>,
    out: OutputCapture,
    err: OutputCapture,
    phase: Phase,
    started: Duration,
    exit: Option<(i32, Duration)>,
    stop_since: Option<Duration>,
    failure: Option<Failure>,
}
impl Run {
    fn spawn(
        backend: &dyn ProcessBackend,
        command: &mut std::process::Command,
        phase: Phase,
        now: Duration,
    ) -> Result<Self, Failure> {
        let mut process = backend.spawn(command).map_err(|e| {
            Failure::new(
                ErrorKind::Process,
                format!("Could not start managed SSH: {e}"),
            )
        })?;
        let out = OutputCapture::start(
            process.take_stdout(),
            if phase == Phase::Preflight {
                1024 * 1024
            } else {
                65536
            },
        );
        let err = OutputCapture::start(process.take_stderr(), 65536);
        Ok(Self {
            process,
            out,
            err,
            phase,
            started: now,
            exit: None,
            stop_since: None,
            failure: None,
        })
    }
}
struct Entry {
    spec: StartSpec,
    snapshot: TunnelSnapshot,
    run: Option<Run>,
    broker: Option<AuthBroker>,
    pending: Option<AuthRequest>,
    desired: bool,
    remove: bool,
    replacement: Option<StartSpec>,
    next_retry: Option<Duration>,
    listening_since: Option<Duration>,
    prompt_since: Option<Duration>,
    executable: Option<PathBuf>,
    diagnostics_at: Duration,
}
impl Entry {
    fn new(spec: StartSpec) -> Self {
        Self {
            spec,
            snapshot: TunnelSnapshot::default(),
            run: None,
            broker: None,
            pending: None,
            desired: true,
            remove: false,
            replacement: None,
            next_retry: None,
            listening_since: None,
            prompt_since: None,
            executable: None,
            diagnostics_at: Duration::ZERO,
        }
    }
    fn credential_key(&self) -> Option<CredentialKey> {
        self.snapshot
            .endpoint
            .clone()
            .map(|endpoint| CredentialKey {
                remote: self.spec.key.remote_id,
                target: self.spec.target.clone(),
                endpoint,
            })
    }
    fn stop(&mut self, now: Duration, failure: Option<Failure>) {
        self.pending = None;
        self.snapshot.prompt = None;
        self.prompt_since = None;
        self.next_retry = None;
        if let Some(broker) = self.broker.take() {
            broker.cancel();
        }
        if let Some(run) = &mut self.run {
            run.stop_since.get_or_insert(now);
            if failure.is_some() {
                run.failure = failure;
            }
            if let Err(e) = run.process.terminate() {
                run.failure = Some(Failure::new(
                    ErrorKind::Process,
                    format!("Cleanup failed; retaining process ownership: {e}"),
                ));
            }
            self.snapshot.status = TunnelStatus::Stopping;
        } else {
            self.snapshot.status = TunnelStatus::Stopped;
            self.snapshot.active = false;
        }
    }
    fn begin(&mut self, next: &mut u64, backend: &dyn ProcessBackend, now: Duration) {
        self.next_retry = None;
        self.snapshot.retry_in = None;
        self.snapshot.failure = None;
        self.snapshot.diagnostics.clear();
        self.snapshot.endpoint = None;
        let result = (|| {
            let id = next
                .checked_add(1)
                .ok_or_else(|| Failure::new(ErrorKind::Process, "Attempt ID space exhausted"))?;
            *next = id;
            self.snapshot.attempt = AttemptId(id);
            self.spec
                .target
                .validate()
                .and_then(|_| self.spec.port.validate())
                .map_err(|e| Failure::new(ErrorKind::Configuration, e))?;
            let executable =
                ssh::resolve_executable().map_err(|e| Failure::new(ErrorKind::Executable, e))?;
            let command = &mut ssh::command(&executable, &self.spec.target, None);
            self.run = Some(Run::spawn(backend, command, Phase::Preflight, now)?);
            self.executable = Some(executable);
            Ok::<(), Failure>(())
        })();
        match result {
            Ok(()) => self.snapshot.status = TunnelStatus::Connecting,
            Err(f) => {
                self.snapshot.status = TunnelStatus::Failed;
                self.snapshot.failure = Some(f);
                self.desired = false;
            }
        }
    }
    fn fail(&mut self, failure: Failure, now: Duration) {
        self.broker = None;
        self.pending = None;
        self.snapshot.prompt = None;
        self.prompt_since = None;
        self.listening_since = None;
        self.snapshot.failure = Some(failure.clone());
        if self.desired
            && self.spec.port.auto_reconnect
            && matches!(failure.kind, ErrorKind::Network | ErrorKind::Timeout)
            && let Some(delay) = retry_delay(self.snapshot.retry_count, self.snapshot.attempt.0)
        {
            self.snapshot.retry_count += 1;
            self.next_retry = Some(now + delay);
            self.snapshot.status = TunnelStatus::ReconnectWaiting;
            return;
        }
        self.desired = false;
        self.snapshot.status = TunnelStatus::Failed;
    }
}
struct Engine {
    entries: HashMap<TunnelKey, Entry>,
    cache: CredentialCache,
    backend: Arc<dyn ProcessBackend>,
    next: u64,
    shutdown: bool,
}
impl Engine {
    fn new(backend: Arc<dyn ProcessBackend>) -> Self {
        Self {
            entries: HashMap::new(),
            cache: CredentialCache::default(),
            backend,
            next: 0,
            shutdown: false,
        }
    }
    fn busy(&self) -> bool {
        self.entries
            .values()
            .any(|e| e.run.is_some() || e.next_retry.is_some())
            || self.shutdown
            || self.cache.busy()
    }
    fn handle(&mut self, command: SupervisorCommand, now: Duration) {
        match command {
            SupervisorCommand::LoadPasswords(passwords) => {
                self.cache.load_passwords(passwords);
            }
            SupervisorCommand::Start(spec) => {
                if self.shutdown {
                    return;
                }
                let at_capacity = self.entries.values().filter(|e| e.run.is_some()).count() >= 64;
                let key = spec.key;
                let entry = self
                    .entries
                    .entry(key)
                    .or_insert_with(|| Entry::new(spec.clone()));
                if entry.run.is_some() {
                    entry.replacement = Some(spec);
                    entry.desired = false;
                    entry.stop(now, None);
                } else {
                    entry.spec = spec;
                    entry.desired = true;
                    entry.remove = false;
                    entry.snapshot.retry_count = 0;
                    if at_capacity {
                        entry.fail(Failure::new(ErrorKind::Process,"Porter supports at most 64 simultaneous attempts. Stop another tunnel before retrying."),now);
                    } else {
                        entry.begin(&mut self.next, self.backend.as_ref(), now);
                    }
                }
            }
            SupervisorCommand::Stop { key, remove } => {
                if let Some(e) = self.entries.get_mut(&key) {
                    e.remove = remove;
                    e.desired = false;
                    e.replacement = None;
                    e.stop(now, None);
                }
            }
            SupervisorCommand::Forget(remote) => {
                self.cache.forget(remote);
                for e in self
                    .entries
                    .values_mut()
                    .filter(|e| e.spec.key.remote_id == remote)
                {
                    if e.pending.is_some() {
                        e.desired = false;
                        e.stop(now, None);
                    } else if let Some(b) = e.broker.take() {
                        b.cancel();
                    }
                }
            }
            SupervisorCommand::Answer {
                key,
                attempt,
                prompt_id,
                answer,
            } => {
                if let Some(e) = self.entries.get_mut(&key) {
                    if e.snapshot.attempt != attempt
                        || e.pending.as_ref().map(|p| p.prompt.id) != Some(prompt_id)
                    {
                        return;
                    }
                    if answer.is_none() {
                        e.desired = false;
                        e.stop(now, None);
                        return;
                    }
                    if let Some(request) = e.pending.take() {
                        let credential = (request.prompt.kind == PromptKind::Password)
                            .then(|| {
                                e.credential_key()
                                    .zip(answer.as_ref().map(Secret::duplicate))
                            })
                            .flatten();
                        if request.answer.try_send(answer).is_err() {
                            e.desired = false;
                            e.stop(now, None);
                            return;
                        }
                        if let Some((key, secret)) = credential {
                            self.cache.insert(key, secret);
                        }
                        e.snapshot.prompt = None;
                        if let (Some(since), Some(run)) = (e.prompt_since.take(), e.run.as_mut()) {
                            run.started += now.saturating_sub(since);
                        }
                        e.snapshot.status = TunnelStatus::Connecting;
                    }
                }
            }
            SupervisorCommand::Shutdown => self.shutdown = true,
        }
    }
    fn tick(&mut self, now: Duration) {
        self.cache.poll();
        for e in self.entries.values_mut() {
            if e.next_retry.is_some_and(|at| now >= at) {
                e.begin(&mut self.next, self.backend.as_ref(), now);
            }
            tick_entry(e, self.backend.as_ref(), &mut self.cache, now);
            if e.run.is_none()
                && let Some(spec) = e.replacement.take()
            {
                e.spec = spec;
                e.desired = true;
                e.snapshot.retry_count = 0;
                e.begin(&mut self.next, self.backend.as_ref(), now);
            }
        }
        self.entries.retain(|_, e| !e.remove || e.run.is_some());
    }
    fn snapshots(&self, now: Duration) -> HashMap<TunnelKey, TunnelSnapshot> {
        self.entries
            .iter()
            .map(|(key, e)| {
                let mut s = e.snapshot.clone();
                s.active = e.run.is_some() || e.next_retry.is_some();
                s.desired = e.desired;
                s.retry_in = e.next_retry.map(|at| at.saturating_sub(now).as_secs() + 1);
                for secret in self.cache.values() {
                    if let Ok(value) = std::str::from_utf8(secret.bytes())
                        && !value.is_empty()
                    {
                        s.diagnostics = s.diagnostics.replace(value, "[redacted]");
                    }
                }
                (*key, s)
            })
            .collect()
    }
}
fn tick_entry(
    e: &mut Entry,
    backend: &dyn ProcessBackend,
    cache: &mut CredentialCache,
    now: Duration,
) {
    if let Some(broker) = &e.broker {
        if let Ok(request) = broker.requests.try_recv() {
            e.snapshot.prompt = Some(request.prompt.clone());
            e.pending = Some(request);
            e.prompt_since = Some(now);
            e.snapshot.status = TunnelStatus::AwaitingUser;
        }
        if let Some(error) = broker.errors.try_iter().last() {
            e.stop(now, Some(Failure::new(ErrorKind::Authentication, error)));
        }
    }
    if e.prompt_since
        .is_some_and(|at| now.saturating_sub(at) >= Duration::from_secs(120))
    {
        e.desired = false;
        e.stop(
            now,
            Some(Failure::new(
                ErrorKind::Authentication,
                "Authentication prompt timed out",
            )),
        );
    }
    let Some(run) = e.run.as_mut() else { return };
    let err = run.err.snapshot();
    if err.done || now.saturating_sub(e.diagnostics_at) >= Duration::from_millis(100) {
        e.diagnostics_at = now;
        e.snapshot.diagnostics = err.text.clone();
        if err.truncated {
            e.snapshot
                .diagnostics
                .insert_str(0, "[Earlier output truncated]\n");
        }
        if let Some(error) = &err.error {
            e.snapshot
                .diagnostics
                .push_str(&format!("\n[Output collection error: {error}]"));
        }
    }
    if run.exit.is_none() {
        match run.process.try_wait() {
            Ok(Some(code)) => {
                run.exit = Some((code, now));
                if let Err(error) = run.process.terminate() {
                    run.failure = Some(Failure::new(
                        ErrorKind::Process,
                        format!("Could not clean up SSH descendants: {error}"),
                    ));
                }
            }
            Err(error) => {
                e.snapshot.status = TunnelStatus::Stopping;
                run.failure = Some(Failure::new(
                    ErrorKind::Process,
                    format!("Could not poll SSH; retaining ownership: {error}"),
                ));
                run.stop_since.get_or_insert(now);
                let _ = run.process.terminate();
            }
            Ok(None) => {}
        }
    }
    let out = run.out.snapshot();
    if run.phase == Phase::Preflight && out.truncated && run.stop_since.is_none() {
        e.stop(
            now,
            Some(Failure::new(
                ErrorKind::Configuration,
                "SSH configuration output exceeds 1 MiB",
            )),
        );
        return;
    }
    if let Some(since) = run.stop_since {
        if run.exit.is_none() && now.saturating_sub(since) > Duration::from_secs(5) {
            e.snapshot.failure = Some(Failure::new(
                ErrorKind::Process,
                "SSH cleanup is taking too long; process ownership is retained",
            ));
            return;
        }
    } else if run.exit.is_none() && e.prompt_since.is_none() {
        let limit = if run.phase == Phase::Preflight {
            10
        } else {
            30
        };
        if e.snapshot.status != TunnelStatus::Listening
            && now.saturating_sub(run.started) >= Duration::from_secs(limit)
        {
            let kind = if run.phase == Phase::Preflight {
                ErrorKind::Configuration
            } else {
                ErrorKind::Timeout
            };
            e.stop(
                now,
                Some(Failure::new(kind, "SSH startup deadline exceeded")),
            );
            return;
        }
        if run.phase == Phase::Tunnel {
            let ready = match e.spec.port.direction {
                Forward::Local => run
                    .process
                    .owns_listener(e.spec.port.listen_address(), e.spec.port.local_port),
                // The listener is on the host; trust SSH's debug log of the server's reply.
                // ExitOnForwardFailure ends SSH if the host refuses the forward.
                Forward::Remote => Ok(e.snapshot.status == TunnelStatus::Listening
                    || err.text.contains("remote forward success for: listen")),
            };
            match ready {
                Ok(true) => {
                    e.snapshot.status = TunnelStatus::Listening;
                    let since = *e.listening_since.get_or_insert(now);
                    if now.saturating_sub(since) >= Duration::from_secs(60) {
                        e.snapshot.retry_count = 0;
                    }
                }
                Ok(false) => {
                    if e.snapshot.status == TunnelStatus::Listening {
                        e.stop(
                            now,
                            Some(Failure::new(
                                ErrorKind::LocalBind,
                                "SSH no longer owns the local listener",
                            )),
                        );
                        return;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    e.stop(
                        now,
                        Some(Failure::new(
                            ErrorKind::Process,
                            format!("Cannot verify SSH listener ownership: {error}"),
                        )),
                    );
                    return;
                }
            }
        }
    }
    let Some((code, exited_at)) = e.run.as_ref().and_then(|r| r.exit) else {
        return;
    };
    if !err.done || !out.done {
        if now.saturating_sub(exited_at) < Duration::from_secs(2) {
            return;
        }
        e.snapshot
            .diagnostics
            .push_str("\n[Output drain timed out after process termination]");
    }
    if e.run
        .as_ref()
        .is_some_and(|run| run.phase == Phase::Preflight)
        && e.desired
        && cache.loading()
    {
        return;
    }
    let run = e.run.take().unwrap();
    if !e.desired {
        e.broker = None;
        e.pending = None;
        e.snapshot.prompt = None;
        e.snapshot.status = if run.failure.is_some() {
            TunnelStatus::Failed
        } else {
            TunnelStatus::Stopped
        };
        e.snapshot.failure = run.failure;
        return;
    }
    if let Some(failure) = run.failure {
        if matches!(failure.kind, ErrorKind::Authentication | ErrorKind::HostKey)
            && let Some(key) = e.credential_key()
        {
            cache.remove(&key);
        }
        e.fail(failure, now);
        return;
    }
    if run.phase == Phase::Preflight && code == 0 {
        if !out.done || !err.done || out.error.is_some() || err.error.is_some() {
            e.fail(Failure::new(ErrorKind::Configuration,"SSH configuration output could not be collected completely; startup is blocked."),now);
            return;
        }
        let result = (|| {
            let endpoint = ssh::parse_effective(&out.text)
                .map_err(|s| Failure::new(ErrorKind::Configuration, s))?;
            e.snapshot.endpoint = Some(endpoint.clone());
            let cached = e
                .credential_key()
                .and_then(|key| cache.get(&key))
                .map(Secret::duplicate);
            let broker = AuthBroker::start(endpoint.clone(), cached)
                .map_err(|s| Failure::new(ErrorKind::Authentication, s))?;
            let mut command = ssh::bound_command(
                e.executable.as_ref().unwrap(),
                &e.spec.target,
                Some(&e.spec.port),
                Some(&endpoint),
            );
            command
                .env(
                    "SSH_ASKPASS",
                    std::env::current_exe()
                        .map_err(|err| Failure::new(ErrorKind::Executable, err.to_string()))?,
                )
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env("PORTER_AUTH_PIPE", &broker.pipe)
                .env("PORTER_AUTH_TOKEN", &broker.token);
            // OpenSSH requires DISPLAY to select askpass even without an X server.
            command.env("DISPLAY", "porter:0");
            e.run = Some(Run::spawn(backend, &mut command, Phase::Tunnel, now)?);
            broker.bind_process(e.run.as_ref().unwrap().process.id());
            e.broker = Some(broker);
            e.snapshot.status = TunnelStatus::Connecting;
            Ok::<(), Failure>(())
        })();
        if let Err(f) = result {
            e.fail(f, now);
        }
    } else {
        let failure = classify_error(&err.text, code, run.phase == Phase::Preflight);
        if matches!(failure.kind, ErrorKind::Authentication | ErrorKind::HostKey)
            && let Some(key) = e.credential_key()
        {
            cache.remove(&key);
        }
        e.fail(failure, now);
    }
}
pub fn retry_delay(retries: u8, seed: u64) -> Option<Duration> {
    if retries >= 5 {
        return None;
    }
    let base = 1000u64 << retries;
    // Deterministic jitter per attempt, allowing fake-time tests without a global RNG.
    let jitter = seed.wrapping_mul(6364136223846793005).wrapping_add(1) % 401;
    Some(Duration::from_millis(base * (800 + jitter) / 1000))
}
pub fn classify_error(text: &str, code: i32, preflight: bool) -> Failure {
    // Reverse forwards run SSH with -v. Its debug lines (e.g. "read_passphrase: requested
    // to askpass") don't explain the exit and would match the keywords below.
    let lower = text
        .lines()
        .filter(|line| !line.starts_with("debug"))
        .collect::<Vec<_>>()
        .join("\n")
        .to_ascii_lowercase();
    let (kind, message) = if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
    {
        (
            ErrorKind::HostKey,
            "Host key verification failed. Verify the server fingerprint and repair known_hosts in a terminal.",
        )
    } else if lower.contains("remote port forwarding failed") {
        (
            ErrorKind::RemoteBind,
            "The remote host refused the forward. Check that the remote port is free.",
        )
    } else if lower.contains("address already in use")
        || lower.contains("cannot listen")
        || lower.contains("bind:")
    {
        (
            ErrorKind::LocalBind,
            "The local forward could not bind. Check port availability and permissions.",
        )
    } else if lower.contains("permission denied")
        || lower.contains("authentication failed")
        || lower.contains("passphrase")
    {
        (
            ErrorKind::Authentication,
            "SSH authentication failed. Check the account, password, or agent key.",
        )
    } else if preflight {
        (
            ErrorKind::Configuration,
            "SSH configuration preflight failed.",
        )
    } else if [
        "connection reset",
        "connection refused",
        "timed out",
        "network is unreachable",
        "no route",
        "could not resolve",
        "closed by remote",
        "broken pipe",
        "connection closed",
        "connection to ",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        (
            ErrorKind::Network,
            "SSH connection failed or was disconnected.",
        )
    } else {
        (ErrorKind::Process, "SSH exited unexpectedly.")
    };
    Failure::new(kind, format!("{message} Exit status: {code}."))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    struct FakeBackend;
    impl ProcessBackend for FakeBackend {
        fn spawn(&self, _: &mut std::process::Command) -> io::Result<Box<dyn ManagedProcess>> {
            Err(io::Error::other("fake spawn failure"))
        }
    }
    fn spec() -> StartSpec {
        StartSpec {
            key: TunnelKey {
                remote_id: RemoteId::new(1).unwrap(),
                port_id: PortId::new(1).unwrap(),
            },
            target: SshTarget::Custom {
                host: "example.com".into(),
                username: None,
                port: None,
                jump: vec![],
            },
            port: PortConfig::new(PortId::new(1).unwrap()),
        }
    }
    #[test]
    fn bounded_backoff_and_jitter() {
        for n in 0..5 {
            let d = retry_delay(n, 9).unwrap().as_millis();
            let b = 1000u128 << n;
            assert!((b * 8 / 10..=b * 12 / 10).contains(&d));
        }
        assert!(retry_delay(5, 0).is_none());
    }
    #[test]
    fn publickey_denial_does_not_offer_password_or_reconnect() {
        assert_eq!(
            classify_error("Permission denied (publickey).", 255, false).kind,
            ErrorKind::Authentication
        );
    }
    #[test]
    fn stop_cancels_reconnect_without_waiting() {
        let mut engine = Engine::new(Arc::new(FakeBackend));
        let spec = spec();
        let key = spec.key;
        let mut e = Entry::new(spec);
        e.next_retry = Some(Duration::from_secs(20));
        e.snapshot.status = TunnelStatus::ReconnectWaiting;
        engine.entries.insert(key, e);
        engine.handle(
            SupervisorCommand::Stop { key, remove: false },
            Duration::ZERO,
        );
        assert!(engine.entries[&key].next_retry.is_none());
        assert!(!engine.entries[&key].desired);
    }
    #[test]
    fn stale_answer_never_enters_cache() {
        let mut engine = Engine::new(Arc::new(FakeBackend));
        let spec = spec();
        let key = spec.key;
        let mut e = Entry::new(spec);
        e.snapshot.attempt = AttemptId(2);
        engine.entries.insert(key, e);
        engine.handle(
            SupervisorCommand::Answer {
                key,
                attempt: AttemptId(1),
                prompt_id: 1,
                answer: Some(Secret::from_bytes(b"wrong".to_vec())),
            },
            Duration::ZERO,
        );
        assert!(engine.cache.is_empty());
        assert!(engine.cache.state().passwords.is_empty());
    }
    #[test]
    fn expired_helper_reply_does_not_save_a_password() {
        let mut engine = Engine::new(Arc::new(FakeBackend));
        let spec = spec();
        let key = spec.key;
        let mut entry = Entry::new(spec);
        entry.snapshot.attempt = AttemptId(1);
        entry.snapshot.endpoint = Some(Endpoint {
            host: "fixture.invalid".into(),
            user: "fixture".into(),
            port: 22,
        });
        let (answer, receiver) = mpsc::sync_channel(1);
        drop(receiver);
        entry.pending = Some(AuthRequest {
            prompt: AuthPrompt {
                id: 1,
                kind: PromptKind::Password,
                message: "Password".into(),
            },
            answer,
        });
        engine.entries.insert(key, entry);
        engine.handle(
            SupervisorCommand::Answer {
                key,
                attempt: AttemptId(1),
                prompt_id: 1,
                answer: Some(Secret::from_bytes(b"expired fixture".to_vec())),
            },
            Duration::ZERO,
        );
        assert!(engine.cache.is_empty());
        assert!(engine.cache.state().passwords.is_empty());
    }
    #[test]
    fn queued_forget_filters_a_late_password_publication() {
        let spec = spec();
        let remote = spec.key.remote_id;
        let mut published = Published::default();
        published.pending_forgets.insert(remote, 2);
        published.credential_update = Some(CredentialState {
            pending: false,
            passwords: vec![SavedPassword {
                macos_keychain: None,
                identity: CredentialKey {
                    remote,
                    target: spec.target,
                    endpoint: Endpoint {
                        host: "fixture.invalid".into(),
                        user: "fixture".into(),
                        port: 22,
                    },
                },
                windows_dpapi: vec![1],
            }],
            error: None,
        });
        assert!(published.take_credentials().unwrap().passwords.is_empty());
    }
    #[test]
    fn permanent_failure_suspends_reconnect() {
        let mut s = spec();
        s.port.auto_reconnect = true;
        let mut e = Entry::new(s);
        e.fail(
            Failure::new(ErrorKind::Authentication, "bad password"),
            Duration::ZERO,
        );
        assert!(e.next_retry.is_none());
        assert!(!e.desired);
    }
    #[test]
    fn retry_exhaustion_stops_after_five() {
        let mut s = spec();
        s.port.auto_reconnect = true;
        let mut e = Entry::new(s);
        for _ in 0..5 {
            e.fail(Failure::new(ErrorKind::Network, "offline"), Duration::ZERO);
            assert!(e.next_retry.is_some());
            e.next_retry = None;
        }
        e.fail(Failure::new(ErrorKind::Network, "offline"), Duration::ZERO);
        assert!(!e.desired);
        assert_eq!(e.snapshot.status, TunnelStatus::Failed);
    }
    #[derive(Default)]
    struct ProcessState {
        exit: Option<i32>,
        poll_error: bool,
        kill_error: bool,
        listener: bool,
        listener_exit_pending: bool,
        kills: usize,
    }
    struct ControlledProcess(Arc<Mutex<ProcessState>>);
    impl ManagedProcess for ControlledProcess {
        fn id(&self) -> u32 {
            123
        }
        fn try_wait(&mut self) -> io::Result<Option<i32>> {
            let s = self.0.lock().unwrap();
            if s.poll_error {
                Err(io::Error::other("poll failed"))
            } else {
                Ok(s.exit)
            }
        }
        fn terminate(&mut self) -> io::Result<()> {
            let mut s = self.0.lock().unwrap();
            s.kills += 1;
            if s.kill_error {
                Err(io::Error::other("kill failed"))
            } else {
                Ok(())
            }
        }
        fn owns_listener(&self, _: std::net::Ipv4Addr, _: u16) -> io::Result<bool> {
            let state = self.0.lock().unwrap();
            if state.listener_exit_pending {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            } else {
                Ok(state.listener)
            }
        }
        fn take_stdout(&mut self) -> Option<Box<dyn io::Read + Send>> {
            None
        }
        fn take_stderr(&mut self) -> Option<Box<dyn io::Read + Send>> {
            None
        }
    }
    fn running(phase: Phase, done: bool) -> (Entry, Arc<Mutex<ProcessState>>) {
        let state = Arc::new(Mutex::new(ProcessState::default()));
        let mut entry = Entry::new(spec());
        entry.snapshot.status = TunnelStatus::Connecting;
        entry.run = Some(Run {
            process: Box::new(ControlledProcess(state.clone())),
            out: OutputCapture::fixture(b"", true),
            err: OutputCapture::fixture(b"", done),
            phase,
            started: Duration::ZERO,
            exit: None,
            stop_since: None,
            failure: None,
        });
        (entry, state)
    }
    fn tick(e: &mut Entry, seconds: u64) {
        tick_entry(
            e,
            &FakeBackend,
            &mut CredentialCache::default(),
            Duration::from_secs(seconds),
        );
    }
    #[test]
    fn bind_permission_denial_is_not_authentication() {
        assert_eq!(classify_error("Authenticated to host using password.\nbind [127.0.0.1]:80: Permission denied\ncannot listen to port",255,false).kind,ErrorKind::LocalBind);
    }
    #[test]
    fn remote_forward_is_ready_once_ssh_confirms_it() {
        let (mut e, _) = running(Phase::Tunnel, false);
        e.spec.port.direction = Forward::Remote;
        tick(&mut e, 1);
        assert_eq!(e.snapshot.status, TunnelStatus::Connecting);
        e.run.as_mut().unwrap().err = OutputCapture::fixture(
            b"debug1: remote forward success for: listen 127.0.0.1:9000, connect 127.0.0.1:3000\n",
            false,
        );
        tick(&mut e, 2);
        assert_eq!(e.snapshot.status, TunnelStatus::Listening);
        // The confirmation may scroll out of the bounded stderr tail.
        e.run.as_mut().unwrap().err = OutputCapture::fixture(b"", false);
        tick(&mut e, 3);
        assert_eq!(e.snapshot.status, TunnelStatus::Listening);
    }
    #[test]
    fn verbose_debug_output_does_not_change_classification() {
        let text = "debug1: read_passphrase: requested to askpass\ndebug1: Authentication succeeded (password).\nConnection to host closed by remote host.";
        assert_eq!(classify_error(text, 255, false).kind, ErrorKind::Network);
    }
    #[test]
    fn refused_remote_forward_is_classified() {
        let text = "debug1: Authenticated to host ([::1]:22) using \"publickey\".\nError: remote port forwarding failed for listen port 9000";
        assert_eq!(classify_error(text, 255, false).kind, ErrorKind::RemoteBind);
    }
    #[test]
    fn exit_waits_for_stderr_and_preserves_late_error() {
        let (mut e, p) = running(Phase::Tunnel, false);
        p.lock().unwrap().exit = Some(255);
        tick(&mut e, 1);
        assert!(e.run.is_some());
        e.run.as_mut().unwrap().err = OutputCapture::fixture(b"Permission denied (password)", true);
        tick(&mut e, 1);
        assert!(e.run.is_none());
        assert_eq!(e.snapshot.failure.unwrap().kind, ErrorKind::Authentication);
    }
    #[test]
    fn stderr_eof_does_not_finalize_a_live_process() {
        let (mut e, p) = running(Phase::Tunnel, true);
        tick(&mut e, 1);
        assert!(e.run.is_some());
        p.lock().unwrap().exit = Some(255);
        tick(&mut e, 2);
        assert!(e.run.is_none());
    }
    #[test]
    fn descendant_output_has_bounded_drain() {
        let (mut e, p) = running(Phase::Tunnel, false);
        p.lock().unwrap().exit = Some(255);
        tick(&mut e, 1);
        tick(&mut e, 2);
        assert!(e.run.is_some());
        tick(&mut e, 3);
        assert!(e.run.is_none());
        assert!(e.snapshot.diagnostics.contains("drain timed out"));
        assert!(p.lock().unwrap().kills > 0);
    }
    #[test]
    fn readiness_requires_owned_listener() {
        let (mut e, p) = running(Phase::Tunnel, true);
        tick(&mut e, 1);
        assert_eq!(e.snapshot.status, TunnelStatus::Connecting);
        p.lock().unwrap().listener = true;
        tick(&mut e, 2);
        assert_eq!(e.snapshot.status, TunnelStatus::Listening);
        p.lock().unwrap().listener = false;
        tick(&mut e, 3);
        assert_eq!(e.snapshot.status, TunnelStatus::Stopping);
    }
    #[test]
    fn listener_exit_race_waits_for_status_without_a_false_bind_failure() {
        let (mut e, p) = running(Phase::Tunnel, true);
        p.lock().unwrap().listener = true;
        tick(&mut e, 1);
        p.lock().unwrap().listener_exit_pending = true;
        tick(&mut e, 2);
        assert!(e.run.is_some());
        assert!(e.snapshot.failure.is_none());
        assert_eq!(p.lock().unwrap().kills, 0);
        p.lock().unwrap().exit = Some(255);
        tick(&mut e, 3);
        assert!(e.run.is_none());
        assert_ne!(
            e.snapshot.failure.as_ref().map(|f| f.kind),
            Some(ErrorKind::LocalBind)
        );
    }
    #[test]
    fn fake_time_enforces_both_startup_deadlines() {
        for (phase, limit) in [(Phase::Preflight, 10), (Phase::Tunnel, 30)] {
            let (mut e, p) = running(phase, true);
            tick(&mut e, limit - 1);
            assert_eq!(p.lock().unwrap().kills, 0);
            tick(&mut e, limit);
            assert_eq!(e.snapshot.status, TunnelStatus::Stopping);
            assert_eq!(p.lock().unwrap().kills, 1);
        }
    }
    #[test]
    fn prompt_suspends_startup_and_has_its_own_deadline() {
        let (mut e, p) = running(Phase::Tunnel, true);
        e.prompt_since = Some(Duration::from_secs(1));
        e.snapshot.status = TunnelStatus::AwaitingUser;
        tick(&mut e, 119);
        assert_eq!(p.lock().unwrap().kills, 0);
        tick(&mut e, 121);
        assert!(p.lock().unwrap().kills > 0);
    }
    #[test]
    fn kill_and_poll_failure_retain_ownership() {
        let (mut e, p) = running(Phase::Tunnel, true);
        {
            let mut p = p.lock().unwrap();
            p.kill_error = true;
            p.poll_error = true;
        }
        tick(&mut e, 1);
        tick(&mut e, 7);
        assert!(e.run.is_some());
        assert!(
            e.snapshot
                .failure
                .as_ref()
                .unwrap()
                .message
                .contains("ownership")
        );
    }
    #[test]
    fn stop_invalidates_pending_prompt_before_process_exit() {
        let (mut e, _) = running(Phase::Tunnel, true);
        let (tx, rx) = mpsc::sync_channel(1);
        e.pending = Some(AuthRequest {
            prompt: AuthPrompt {
                id: 1,
                kind: PromptKind::Password,
                message: String::new(),
            },
            answer: tx,
        });
        e.stop(Duration::ZERO, None);
        assert!(e.pending.is_none());
        assert!(rx.try_recv().is_err());
        assert!(e.run.is_some());
    }
    #[test]
    fn sixty_seconds_listening_resets_retry_budget() {
        let (mut e, p) = running(Phase::Tunnel, true);
        p.lock().unwrap().listener = true;
        e.snapshot.retry_count = 4;
        tick(&mut e, 1);
        tick(&mut e, 60);
        assert_eq!(e.snapshot.retry_count, 4);
        tick(&mut e, 61);
        assert_eq!(e.snapshot.retry_count, 0);
    }
    #[test]
    fn default_does_not_reconnect() {
        let mut e = Entry::new(spec());
        e.fail(Failure::new(ErrorKind::Network, "offline"), Duration::ZERO);
        assert!(!e.desired);
        assert!(e.next_retry.is_none());
    }
    #[test]
    fn queued_start_is_observable_before_worker_acknowledges_it() {
        let mut published = Published::default();
        let key = spec().key;
        published.pending_starts.insert(key, 1);
        assert!(published.snapshot()[&key].active);
        assert_eq!(published.snapshot()[&key].status, TunnelStatus::Connecting);
    }
    #[test]
    fn late_answer_cannot_satisfy_a_replacement_prompt() {
        let mut engine = Engine::new(Arc::new(FakeBackend));
        let mut entry = Entry::new(spec());
        let key = entry.spec.key;
        entry.snapshot.attempt = AttemptId(2);
        entry.snapshot.endpoint = Some(Endpoint {
            host: "replacement.example".into(),
            user: "u".into(),
            port: 22,
        });
        let (tx, rx) = mpsc::sync_channel(1);
        entry.pending = Some(AuthRequest {
            prompt: AuthPrompt {
                id: 1,
                kind: PromptKind::Password,
                message: "replacement".into(),
            },
            answer: tx,
        });
        engine.entries.insert(key, entry);
        engine.handle(
            SupervisorCommand::Answer {
                key,
                attempt: AttemptId(1),
                prompt_id: 1,
                answer: Some(Secret::from_bytes(b"old endpoint secret".to_vec())),
            },
            Duration::ZERO,
        );
        assert!(rx.try_recv().is_err());
        assert!(engine.cache.is_empty());
        assert!(engine.entries[&key].pending.is_some());
    }
    #[test]
    fn incomplete_preflight_never_starts_a_tunnel() {
        let (mut e, p) = running(Phase::Preflight, false);
        e.run.as_mut().unwrap().out =
            OutputCapture::fixture(b"hostname example.com\nuser u\nport 22", true);
        p.lock().unwrap().exit = Some(0);
        tick(&mut e, 1);
        tick(&mut e, 3);
        assert_eq!(e.snapshot.status, TunnelStatus::Failed);
        assert_eq!(e.snapshot.failure.unwrap().kind, ErrorKind::Configuration);
    }
}
