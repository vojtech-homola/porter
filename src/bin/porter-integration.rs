//! Disposable-fixture driver. Never loads Porter settings or the user's SSH configuration.
use porter::{
    auth::{self, PromptKind, Secret},
    config::{AppConfig, PortConfig, PortId, RemoteConfig, RemoteId, SshTarget},
    process::{ManagedProcess, NativeProcessBackend, ProcessBackend},
    storage::{ConfigStore, LoadOutcome},
    tunnel::{StartSpec, SupervisorCommand, TunnelKey, TunnelStatus, TunnelSupervisor},
};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
struct FixtureBackend(PathBuf);
impl ProcessBackend for FixtureBackend {
    fn spawn(&self, command: &mut Command) -> io::Result<Box<dyn ManagedProcess>> {
        let mut isolated = Command::new(command.get_program());
        isolated
            .arg("-F")
            .arg(&self.0)
            .args(command.get_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in command.get_envs() {
            if let Some(value) = value {
                isolated.env(key, value);
            } else {
                isolated.env_remove(key);
            }
        }
        NativeProcessBackend.spawn(&mut isolated)
    }
}
fn main() {
    if std::env::var_os("PORTER_AUTH_PIPE").is_some() {
        std::process::exit(if auth::run_helper().is_ok() { 0 } else { 1 });
    }
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), String> {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 6 {
        return Err("usage: porter-integration CONFIG ALIAS LOCAL_PORT REMOTE_PORT MODE".into());
    }
    let mode = &a[5];
    let key = TunnelKey {
        remote_id: RemoteId::new(1)?,
        port_id: PortId::new(1)?,
    };
    let mut port = PortConfig::new(key.port_id);
    port.local_port = a[3].parse().map_err(|_| "bad local port")?;
    port.remote_port = a[4].parse().map_err(|_| "bad remote port")?;
    port.auto_reconnect = mode == "reconnect";
    let supervisor = TunnelSupervisor::with_backend(
        Arc::new(FixtureBackend(a[1].clone().into())),
        Arc::new(|| {}),
    );
    let spec = StartSpec {
        key,
        target: if mode == "custom" {
            let text = std::fs::read_to_string(&a[1]).map_err(|e| e.to_string())?;
            let ssh_port = text
                .lines()
                .find_map(|l| l.trim().strip_prefix("Port "))
                .ok_or("Fixture SSH port missing")?
                .parse::<u16>()
                .map_err(|_| "Bad SSH port")?;
            SshTarget::Custom {
                host: "127.0.0.1".into(),
                username: Some("fixture".into()),
                port: Some(ssh_port),
            }
        } else {
            SshTarget::Config {
                alias: a[2].clone(),
                host_name: None,
            }
        },
        port: port.clone(),
    };
    let mut persisted = if mode.starts_with("persist-") {
        let mut store = ConfigStore::open(PathBuf::from(&a[1]).with_extension("porter.json"))?;
        let config = match store.load() {
            LoadOutcome::Missing(_) => AppConfig {
                next_remote_id: 2,
                remotes: vec![RemoteConfig {
                    id: key.remote_id,
                    label: None,
                    target: spec.target.clone(),
                    expanded: true,
                    next_port_id: 2,
                    ports: vec![port.clone()],
                }],
                ..AppConfig::default()
            },
            LoadOutcome::Loaded(config) => config,
            LoadOutcome::RecoveryRequired(error) => return Err(error),
        };
        supervisor.send(SupervisorCommand::LoadPasswords(
            config.saved_passwords.clone(),
        ))?;
        Some((store, config))
    } else {
        None
    };
    supervisor.send(SupervisorCommand::Start(spec))?;
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut answered = None;
    let mut passwords = 0;
    let mut trusts = 0;
    let mut first_listening = None;
    let mut saw_retry = false;
    loop {
        flush_credentials(&supervisor, &mut persisted)?;
        if Instant::now() > deadline {
            return Err("Fixture attempt exceeded 40 seconds".into());
        }
        if let Some(s) = supervisor.snapshots().get(&key) {
            saw_retry |= s.status == TunnelStatus::ReconnectWaiting;
            if let Some(p) = &s.prompt
                && answered != Some((s.attempt, p.id))
            {
                answered = Some((s.attempt, p.id));
                let answer = match p.kind {
                    PromptKind::HostKey => {
                        trusts += 1;
                        if mode == "cancel" {
                            None
                        } else {
                            Some(Secret::from_bytes(b"yes".to_vec()))
                        }
                    }
                    PromptKind::Password => {
                        passwords += 1;
                        if ["persist-load", "persist-forget"].contains(&mode.as_str()) {
                            return Err("Restart requested a password instead of using the saved credential".into());
                        }
                        Some(Secret::from_bytes(
                            if mode == "wrong" || mode == "persist-wrong" {
                                b"incorrect".to_vec()
                            } else {
                                b"  fixture password  ".to_vec()
                            },
                        ))
                    }
                };
                supervisor.send(SupervisorCommand::Answer {
                    key,
                    attempt: s.attempt,
                    prompt_id: p.id,
                    answer,
                })?;
            }
            if s.status == TunnelStatus::Listening {
                if ![
                    "password",
                    "custom",
                    "settings",
                    "jump-key",
                    "key",
                    "agent",
                    "unavailable",
                    "forced",
                    "reconnect",
                ]
                .contains(&mode.as_str())
                    && !mode.starts_with("persist-")
                {
                    return Err(format!("Unexpected Listening in {mode}"));
                }
                if mode == "password" && (passwords != 1 || trusts != 1) {
                    return Err(format!(
                        "Expected one password and trust prompt; got {passwords}/{trusts}"
                    ));
                }
                if ["key", "agent"].contains(&mode.as_str()) && passwords != 0 {
                    return Err("Key authentication requested a password".into());
                }
                if ["persist-save", "persist-after-forget"].contains(&mode.as_str())
                    && passwords != 1
                {
                    return Err("Expected exactly one password submission".into());
                }
                if mode == "persist-wrong" {
                    return Err("Wrong password was accepted".into());
                }
                if mode == "forced" {
                    println!("READY");
                    std::io::stdout().flush().map_err(|e| e.to_string())?;
                    loop {
                        std::thread::park();
                    }
                }
                if mode == "reconnect" {
                    if first_listening.is_none() {
                        first_listening = Some(s.attempt);
                    }
                    if first_listening == Some(s.attempt) {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    if !saw_retry || passwords != 1 {
                        return Err("Reconnect did not reuse the bounded session credential after a fresh attempt".into());
                    }
                }
                if mode != "unavailable" {
                    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port.local_port))
                        .map_err(|e| e.to_string())?;
                    stream
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .map_err(|e| e.to_string())?;
                    stream
                        .write_all(b"porter fixture")
                        .map_err(|e| e.to_string())?;
                    let mut data = [0; 14];
                    stream.read_exact(&mut data).map_err(|e| e.to_string())?;
                    if &data != b"porter fixture" {
                        return Err("Forwarded echo mismatch".into());
                    }
                } else {
                    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port.local_port))
                        .map_err(|e| e.to_string())?;
                    stream
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .map_err(|e| e.to_string())?;
                    let _ = stream.write_all(b"unavailable");
                    let mut byte = [0];
                    if matches!(stream.read(&mut byte),Ok(n) if n>0) {
                        return Err("Unavailable service unexpectedly replied".into());
                    }
                    if supervisor
                        .snapshots()
                        .get(&key)
                        .is_none_or(|s| s.status != TunnelStatus::Listening)
                    {
                        return Err(
                            "Remote service failure incorrectly changed listener readiness".into(),
                        );
                    }
                }
                supervisor.send(SupervisorCommand::Stop { key, remove: false })?;
                let stop = Instant::now() + Duration::from_secs(7);
                while supervisor.snapshots().get(&key).is_some_and(|s| s.active) {
                    if Instant::now() > stop {
                        return Err("Stop did not clean up".into());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                if std::net::TcpStream::connect(("127.0.0.1", port.local_port)).is_ok() {
                    return Err("Listener survived Stop".into());
                }
                flush_credentials(&supervisor, &mut persisted)?;
                if mode == "persist-forget" {
                    supervisor.send(SupervisorCommand::Forget(key.remote_id))?;
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !persisted.as_ref().unwrap().1.saved_passwords.is_empty() {
                        if Instant::now() > deadline {
                            return Err("Forget was not persisted".into());
                        }
                        flush_credentials(&supervisor, &mut persisted)?;
                        std::thread::sleep(Duration::from_millis(20));
                    }
                } else if mode.starts_with("persist-")
                    && persisted.as_ref().unwrap().1.saved_passwords.is_empty()
                {
                    return Err("Password was not persisted".into());
                }
                println!(
                    "PASS {mode}: Listening, forwarding, bounded Stop; passwords={passwords}, trust={trusts}"
                );
                return Ok(());
            }
            if matches!(s.status, TunnelStatus::Failed | TunnelStatus::Stopped) && !s.active {
                let kind = s.failure.as_ref().map(|f| f.kind);
                use porter::tunnel::ErrorKind;
                let expected = match mode.as_str() {
                    "wrong" | "persist-wrong" => {
                        kind == Some(ErrorKind::Authentication) && passwords == 1
                    }
                    "changed" => kind == Some(ErrorKind::HostKey) && passwords == 0,
                    "forwards" => kind == Some(ErrorKind::Configuration),
                    "cancel" => s.status == TunnelStatus::Stopped && passwords == 0,
                    "bind" => kind == Some(ErrorKind::LocalBind),
                    "jump-password" => kind == Some(ErrorKind::Authentication) && passwords == 0,
                    _ => false,
                };
                if !expected {
                    return Err(format!(
                        "Unexpected result in {mode}: {:?}\n{}",
                        s.failure, s.diagnostics
                    ));
                }
                flush_credentials(&supervisor, &mut persisted)?;
                if mode == "persist-wrong"
                    && !persisted.as_ref().unwrap().1.saved_passwords.is_empty()
                {
                    return Err("Rejected password remained in the state file".into());
                }
                println!(
                    "PASS {mode}: {:?}; passwords={passwords}, trust={trusts}",
                    s.status
                );
                return Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn flush_credentials(
    supervisor: &TunnelSupervisor,
    persisted: &mut Option<(ConfigStore, AppConfig)>,
) -> Result<(), String> {
    if let Some((store, config)) = persisted
        && let Some(update) = supervisor.take_credential_update()
    {
        if let Some(error) = update.error {
            return Err(error);
        }
        config.saved_passwords = update.passwords;
        store.save(config)?;
    }
    Ok(())
}
