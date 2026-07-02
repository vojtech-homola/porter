use std::collections::HashMap;
use std::env;
use std::io::Read;
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;

use crate::config::{PortConfig, RemoteConfig, SshTarget};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TunnelKey {
    pub remote_id: u64,
    pub port_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TunnelStatus {
    Stopped,
    Connecting,
    Running,
    PasswordRequired(String),
    Error(String),
}

impl Default for TunnelStatus {
    fn default() -> Self {
        Self::Stopped
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunnelSnapshot {
    pub enabled: bool,
    pub status: TunnelStatus,
}

impl Default for TunnelSnapshot {
    fn default() -> Self {
        Self {
            enabled: false,
            status: TunnelStatus::Stopped,
        }
    }
}

#[derive(Default)]
pub struct TunnelManager {
    states: HashMap<TunnelKey, TunnelState>,
}

struct TunnelState {
    enabled: bool,
    status: TunnelStatus,
    process: Option<RunningTunnel>,
}

impl Default for TunnelState {
    fn default() -> Self {
        Self {
            enabled: false,
            status: TunnelStatus::Stopped,
            process: None,
        }
    }
}

struct RunningTunnel {
    child: Child,
    stderr: Arc<Mutex<String>>,
    local_port: u16,
}

impl TunnelManager {
    pub fn snapshot(&self) -> HashMap<TunnelKey, TunnelSnapshot> {
        self.states
            .iter()
            .map(|(key, state)| {
                (
                    *key,
                    TunnelSnapshot {
                        enabled: state.enabled,
                        status: state.status.clone(),
                    },
                )
            })
            .collect()
    }

    pub fn start(
        &mut self,
        remote: &RemoteConfig,
        port: &PortConfig,
        password: Option<&str>,
        ctx: &egui::Context,
    ) {
        let key = TunnelKey {
            remote_id: remote.id,
            port_id: port.id,
        };
        self.stop_key(key);

        let state = self.states.entry(key).or_default();
        if !is_local_port_available(port.local_port) {
            state.enabled = false;
            state.status =
                TunnelStatus::Error(format!("local port {} is already in use", port.local_port));
            return;
        }

        match spawn_ssh_tunnel(
            &remote.target,
            port.remote_port,
            port.local_port,
            password,
            ctx.clone(),
        ) {
            Ok(process) => {
                state.enabled = true;
                state.status = TunnelStatus::Connecting;
                state.process = Some(process);
            }
            Err(error) => {
                state.enabled = false;
                state.status = TunnelStatus::Error(error);
                state.process = None;
            }
        }
    }

    pub fn stop(&mut self, remote_id: u64, port_id: u64) {
        let key = TunnelKey { remote_id, port_id };
        self.stop_key(key);
        let state = self.states.entry(key).or_default();
        state.enabled = false;
        state.status = TunnelStatus::Stopped;
    }

    pub fn remove_remote(&mut self, remote_id: u64) {
        let keys: Vec<_> = self
            .states
            .keys()
            .copied()
            .filter(|key| key.remote_id == remote_id)
            .collect();

        for key in keys {
            self.stop_key(key);
            self.states.remove(&key);
        }
    }

    pub fn remove_port(&mut self, remote_id: u64, port_id: u64) {
        let key = TunnelKey { remote_id, port_id };
        self.stop_key(key);
        self.states.remove(&key);
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;

        for state in self.states.values_mut() {
            let Some(process) = state.process.as_mut() else {
                continue;
            };

            match process.child.try_wait() {
                Ok(Some(status)) => {
                    let stderr = read_stderr_summary(&process.stderr);
                    let raw_message = if stderr.is_empty() {
                        format!("ssh exited with status {status}")
                    } else {
                        stderr
                    };
                    let message = user_facing_ssh_error(&raw_message);
                    state.enabled = false;
                    state.process = None;
                    state.status = if looks_like_password_required(&raw_message) {
                        TunnelStatus::PasswordRequired(raw_message)
                    } else {
                        TunnelStatus::Error(message)
                    };
                    changed = true;
                }
                Ok(None) => {
                    if state.status == TunnelStatus::Connecting {
                        if !is_local_port_available(process.local_port) {
                            state.status = TunnelStatus::Running;
                        }
                        changed = true;
                    }
                }
                Err(error) => {
                    state.enabled = false;
                    state.process = None;
                    state.status = TunnelStatus::Error(format!("could not poll ssh: {error}"));
                    changed = true;
                }
            }
        }

        changed
    }

    pub fn stop_all(&mut self) {
        let keys: Vec<_> = self.states.keys().copied().collect();
        for key in keys {
            self.stop_key(key);
            if let Some(state) = self.states.get_mut(&key) {
                state.enabled = false;
                state.status = TunnelStatus::Stopped;
            }
        }
    }

    fn stop_key(&mut self, key: TunnelKey) {
        let Some(state) = self.states.get_mut(&key) else {
            return;
        };

        if let Some(mut process) = state.process.take() {
            let _ = process.child.kill();
            let _ = process.child.wait();
        }
    }
}

impl Drop for TunnelManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

pub fn build_ssh_args(
    target: &SshTarget,
    remote_port: u16,
    local_port: u16,
    password_supplied: bool,
) -> Vec<String> {
    let mut args = vec![
        "-N".to_owned(),
        "-T".to_owned(),
        "-o".to_owned(),
        "ExitOnForwardFailure=yes".to_owned(),
    ];

    if !password_supplied {
        args.push("-o".to_owned());
        args.push("BatchMode=yes".to_owned());
    }

    args.push("-L".to_owned());
    args.push(format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"));

    if let Some(port) = target.ssh_port() {
        args.push("-p".to_owned());
        args.push(port.to_string());
    }

    args.push(target.command_target());
    args
}

pub fn is_local_port_available(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

fn spawn_ssh_tunnel(
    target: &SshTarget,
    remote_port: u16,
    local_port: u16,
    password: Option<&str>,
    repaint_ctx: egui::Context,
) -> Result<RunningTunnel, String> {
    let args = build_ssh_args(target, remote_port, local_port, password.is_some());
    let mut command = Command::new("ssh");
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    if let Some(password) = password {
        let askpass_path = env::current_exe()
            .map_err(|error| format!("could not locate Porter askpass helper: {error}"))?;
        command
            .env("SSH_ASKPASS", askpass_path)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("DISPLAY", "porter:0")
            .env("PORTER_SSH_ASKPASS", "1")
            .env("PORTER_SSH_PASSWORD", password);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("could not start ssh: {error}"))?;

    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(child_stderr) = child.stderr.take() {
        read_stderr_in_background(child_stderr, Arc::clone(&stderr), repaint_ctx);
    }

    Ok(RunningTunnel {
        child,
        stderr,
        local_port,
    })
}

fn read_stderr_in_background(
    mut child_stderr: impl Read + Send + 'static,
    buffer: Arc<Mutex<String>>,
    repaint_ctx: egui::Context,
) {
    thread::spawn(move || {
        let mut contents = String::new();
        let _ = child_stderr.read_to_string(&mut contents);

        if let Ok(mut buffer) = buffer.lock() {
            *buffer = shorten(&contents);
        }
        repaint_ctx.request_repaint();
    });
}

fn read_stderr_summary(stderr: &Arc<Mutex<String>>) -> String {
    stderr
        .lock()
        .map(|buffer| buffer.trim().to_owned())
        .unwrap_or_default()
}

fn looks_like_password_required(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("permission denied")
        && (lower.contains("password")
            || lower.contains("keyboard-interactive")
            || lower.contains("publickey"))
}

fn user_facing_ssh_error(message: &str) -> String {
    let lower = message.to_lowercase();
    if lower.contains("client_loop: send disconnect")
        || lower.contains("connection reset")
        || lower.contains("broken pipe")
        || lower.contains("closed by remote host")
        || (lower.starts_with("connection to ") && lower.contains(" closed"))
    {
        "disconnected".to_owned()
    } else if lower.contains("connection timed out")
        || lower.contains("operation timed out")
        || lower.contains("network is unreachable")
        || lower.contains("no route to host")
        || lower.contains("connection refused")
        || lower.contains("could not resolve hostname")
        || lower.contains("temporary failure in name resolution")
    {
        "connection failed".to_owned()
    } else {
        message.to_owned()
    }
}

fn shorten(value: &str) -> String {
    const MAX_CHARS: usize = 500;
    let trimmed = value.trim();
    let mut chars = trimmed.chars();
    let summary: String = chars.by_ref().take(MAX_CHARS).collect();

    if chars.next().is_some() {
        format!("{summary}...")
    } else {
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SshTarget;

    #[test]
    fn builds_ssh_args_for_config_alias_without_password() {
        let target = SshTarget::Config {
            alias: "workstation".to_owned(),
            host_name: Some("192.168.1.100".to_owned()),
        };

        assert_eq!(
            build_ssh_args(&target, 8080, 9090, false),
            vec![
                "-N",
                "-T",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "BatchMode=yes",
                "-L",
                "127.0.0.1:9090:127.0.0.1:8080",
                "workstation"
            ]
        );
    }

    #[test]
    fn builds_ssh_args_for_custom_host_with_password_and_port() {
        let target = SshTarget::Custom {
            host: "server.example.com".to_owned(),
            username: Some("deploy".to_owned()),
            port: Some(2222),
        };

        assert_eq!(
            build_ssh_args(&target, 3000, 13000, true),
            vec![
                "-N",
                "-T",
                "-o",
                "ExitOnForwardFailure=yes",
                "-L",
                "127.0.0.1:13000:127.0.0.1:3000",
                "-p",
                "2222",
                "deploy@server.example.com"
            ]
        );
    }

    #[test]
    fn detects_password_required_from_auth_failure() {
        assert!(looks_like_password_required(
            "Permission denied (publickey,password)."
        ));
    }

    #[test]
    fn simplifies_ssh_disconnect_noise() {
        assert_eq!(
            user_facing_ssh_error(
                "client_loop: send disconnect: Connection reset\r\nclient_loop: send disconnect: Unknown error"
            ),
            "disconnected"
        );
    }

    #[test]
    fn simplifies_closed_connection_messages() {
        assert_eq!(
            user_facing_ssh_error("Connection to 127.0.0.1 closed by remote host."),
            "disconnected"
        );
        assert_eq!(
            user_facing_ssh_error("Connection to workstation closed."),
            "disconnected"
        );
        assert_eq!(
            user_facing_ssh_error("kex_exchange_identification: Connection closed by remote host"),
            "disconnected"
        );
    }

    #[test]
    fn simplifies_network_connection_failures() {
        assert_eq!(
            user_facing_ssh_error(
                "ssh: connect to host example.com port 22: Network is unreachable"
            ),
            "connection failed"
        );
    }

    #[test]
    fn detects_occupied_local_port() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral port");
        let port = listener.local_addr().expect("local addr").port();

        assert!(!is_local_port_available(port));
    }
}
