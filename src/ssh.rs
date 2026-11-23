use crate::config::{Forward, PortConfig, SshTarget};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
};
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub user: String,
    pub port: u16,
}
pub fn resolve_executable() -> Result<PathBuf, String> {
    // Prefer the OS client; never search the current directory.
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(root).join("System32/OpenSSH/ssh.exe");
        if p.is_file() {
            return Ok(p);
        }
    }
    #[cfg(target_os = "macos")]
    if std::path::Path::new("/usr/bin/ssh").is_file() {
        return Ok(PathBuf::from("/usr/bin/ssh"));
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths).filter(|p| p.is_absolute()) {
            let p = dir.join(if cfg!(windows) { "ssh.exe" } else { "ssh" });
            if executable(&p) {
                return Ok(p);
            }
        }
    }
    #[cfg(windows)]
    let advice = "Install the Windows OpenSSH Client optional feature.";
    #[cfg(target_os = "macos")]
    let advice = "macOS includes OpenSSH at /usr/bin/ssh; check that it is available.";
    Err(format!("OpenSSH client not found. {advice}"))
}
fn executable(path: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(windows)]
    path.is_file()
}
fn target_args(target: &SshTarget, args: &mut Vec<String>) {
    if let SshTarget::Custom {
        username,
        port,
        jump,
        ..
    } = target
    {
        if let Some(user) = username {
            args.extend(["-l".into(), user.clone()]);
        }
        if let Some(port) = port {
            args.extend(["-p".into(), port.to_string()]);
        }
        if !jump.is_empty() {
            args.extend(["-J".into(), jump.join(",")]);
        }
    }
    args.extend(["--".into(), target.destination().into()]);
}
pub fn args(target: &SshTarget, forward: Option<&PortConfig>) -> Vec<String> {
    let mut args = vec!["-N".into(), "-T".into()];
    match forward.map(|port| port.direction) {
        None => args.push("-G".into()),
        // The server's confirmation of a remote listener is only logged at debug level.
        Some(Forward::Remote) => args.push("-v".into()),
        Some(Forward::Local) => {}
    }
    for option in [
        "ExitOnForwardFailure=yes",
        "ClearAllForwardings=no",
        "ControlMaster=no",
        "ControlPath=none",
        "ControlPersist=no",
        "ForkAfterAuthentication=no",
        "ConnectTimeout=15",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        // StrictHostKeyChecking is left to the user's SSH config; OpenSSH defaults to ask.
        "FingerprintHash=sha256",
        "VerifyHostKeyDNS=no",
        "UpdateHostKeys=no",
        "BatchMode=no",
        "NumberOfPasswordPrompts=1",
        "PreferredAuthentications=publickey,password",
        "KbdInteractiveAuthentication=no",
        "PermitLocalCommand=no",
    ] {
        args.extend(["-o".into(), option.into()]);
    }
    if let Some(port) = forward {
        args.extend(forward_args(port));
    }
    target_args(target, &mut args);
    args
}
fn forward_args(port: &PortConfig) -> [String; 2] {
    let (local, remote, listen) = (port.local_port, port.remote_port, port.listen_address());
    match port.direction {
        Forward::Local => ["-L".into(), format!("{listen}:{local}:127.0.0.1:{remote}")],
        Forward::Remote => ["-R".into(), format!("{listen}:{remote}:127.0.0.1:{local}")],
    }
}
/// A command to paste into a terminal that holds all `ports` open in one blocking session.
pub fn shell_command(target: &SshTarget, ports: &[PortConfig]) -> String {
    let mut args: Vec<String> = ["ssh", "-N", "-o", "ExitOnForwardFailure=yes"]
        .map(Into::into)
        .into();
    args.extend(ports.iter().flat_map(forward_args));
    target_args(target, &mut args);
    // Validated hosts and users never contain quotes, so single quotes work in sh, zsh,
    // and PowerShell alike.
    args.iter()
        .filter(|a| *a != "--")
        .map(|a| {
            if a.chars()
                .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c))
            {
                a.clone()
            } else {
                format!("'{a}'")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn command(
    executable: &std::path::Path,
    target: &SshTarget,
    forward: Option<&PortConfig>,
) -> Command {
    bound_command(executable, target, forward, None)
}
pub fn bound_command(
    executable: &std::path::Path,
    target: &SshTarget,
    forward: Option<&PortConfig>,
    endpoint: Option<&Endpoint>,
) -> Command {
    let mut c = Command::new(executable);
    // OpenSSH uses the first obtained value. Freeze credential identity after preflight,
    // even if the user's alias is edited while the process is starting.
    if let Some(endpoint) = endpoint {
        c.args([
            "-o",
            &format!("HostName={}", endpoint.host),
            "-l",
            &endpoint.user,
            "-p",
            &endpoint.port.to_string(),
        ]);
    }
    c.args(args(target, forward))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("LC_ALL", "C")
        .env_remove("PORTER_SSH_PASSWORD")
        .env_remove("PORTER_SSH_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env("SSH_ASKPASS_REQUIRE", "never");
    c
}
pub fn parse_effective(text: &str) -> Result<Endpoint, String> {
    let mut host = None;
    let mut user = None;
    let mut port = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        match key.to_ascii_lowercase().as_str() {
            "hostname" => host = Some(value.to_owned()),
            "user" => user = Some(value.to_owned()),
            "port" => port = value.parse::<u16>().ok().filter(|p| *p > 0),
            "localforward" | "remoteforward" | "dynamicforward"
                if !value.is_empty() && value != "none" =>
            {
                return Err(format!(
                    "SSH config defines {key}. Create a connection-only alias without forwards; Porter manages each forward itself."
                ));
            }
            "tunnel" if value != "false" && value != "no" && value != "0" => {
                return Err(
                    "SSH Tunnel mode is not supported; use a connection-only alias.".into(),
                );
            }
            _ => {}
        }
    }
    let endpoint = Endpoint {
        host: host.ok_or("SSH did not return a hostname")?,
        user: user.ok_or("SSH did not return a username")?,
        port: port.ok_or("SSH did not return a valid port")?,
    };
    crate::config::validate_destination(&endpoint.host)?;
    crate::config::validate_username(&endpoint.user)?;
    Ok(endpoint)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_inherited_forwards() {
        for kind in ["localforward", "remoteforward", "dynamicforward"] {
            assert!(
                parse_effective(&format!(
                    "hostname example.com\nuser u\nport 22\n{kind} 8080 127.0.0.1:80"
                ))
                .is_err()
            );
        }
    }
    #[test]
    fn accepts_connection_only_alias() {
        assert_eq!(
            parse_effective("hostname ::1\nuser u\nport 2222\ntunnel false")
                .unwrap()
                .port,
            2222
        );
    }
    fn port(direction: Forward) -> PortConfig {
        PortConfig {
            remote_port: 80,
            local_port: 8080,
            direction,
            ..PortConfig::new(crate::config::PortId::new(1).unwrap())
        }
    }
    #[test]
    fn target_is_after_option_delimiter() {
        let a = args(
            &SshTarget::Custom {
                host: "::1".into(),
                username: Some("u".into()),
                port: Some(2222),
                jump: vec!["a@bastion1:2200".into(), "[::2]:22".into()],
            },
            Some(&port(Forward::Local)),
        );
        assert_eq!(
            &a[a.len() - 4..],
            ["-J", "a@bastion1:2200,[::2]:22", "--", "::1"]
        );
        assert!(a.contains(&"-l".into()));
        assert!(!a.iter().any(|x| x.starts_with("StrictHostKeyChecking")));
    }
    #[test]
    fn shell_command_combines_forwards() {
        let target = SshTarget::Custom {
            host: "example.com".into(),
            username: Some("u".into()),
            port: Some(2222),
            jump: vec!["[::2]:22".into()],
        };
        assert_eq!(
            shell_command(&target, &[port(Forward::Local), port(Forward::Remote)]),
            "ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:8080:127.0.0.1:80 \
             -R 127.0.0.1:80:127.0.0.1:8080 -l u -p 2222 -J '[::2]:22' example.com"
        );
    }
    #[test]
    fn forward_direction_selects_listener_side() {
        let target = SshTarget::Config {
            alias: "host".into(),
            host_name: None,
        };
        let local = args(&target, Some(&port(Forward::Local)));
        assert!(local.contains(&"-L".into()) && !local.contains(&"-v".into()));
        assert!(local.contains(&"127.0.0.1:8080:127.0.0.1:80".into()));
        let remote = args(&target, Some(&port(Forward::Remote)));
        assert!(remote.contains(&"-R".into()) && remote.contains(&"-v".into()));
        assert!(remote.contains(&"127.0.0.1:80:127.0.0.1:8080".into()));
        let mut lan = port(Forward::Local);
        lan.listen_all = true;
        assert!(args(&target, Some(&lan)).contains(&"0.0.0.0:8080:127.0.0.1:80".into()));
    }
}
