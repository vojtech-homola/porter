//! Persisted data and validation. Passwords enter the state as ciphertext or keyring references.
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fmt,
    net::{IpAddr, Ipv6Addr},
    num::NonZeroU64,
    path::PathBuf,
};

pub const SCHEMA_VERSION: u32 = 1;

macro_rules! id_type {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(NonZeroU64);
        impl $name {
            pub fn new(value: u64) -> Result<Self, String> {
                NonZeroU64::new(value)
                    .map(Self)
                    .ok_or_else(|| concat!(stringify!($name), " must be nonzero").into())
            }
            pub fn get(self) -> u64 {
                self.0.get()
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }
    };
}
id_type!(RemoteId);
id_type!(PortId);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    pub schema_version: u32,
    pub next_remote_id: u64,
    #[serde(default)]
    pub remotes: Vec<RemoteConfig>,
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved_passwords: Vec<crate::credentials::SavedPassword>,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            next_remote_id: 1,
            remotes: vec![],
            settings: AppSettings::default(),
            saved_passwords: vec![],
        }
    }
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppSettings {
    pub minimize_to_tray: bool,
    pub start_at_login: bool,
    pub theme: ThemeMode,
    pub check_for_updates: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_update_check: Option<u64>,
}
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteConfig {
    pub id: RemoteId,
    #[serde(default)]
    pub label: Option<String>,
    pub target: SshTarget,
    #[serde(default = "yes")]
    pub expanded: bool,
    pub next_port_id: u64,
    #[serde(default)]
    pub ports: Vec<PortConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<PresetConfig>,
}
fn yes() -> bool {
    true
}
/// A named set of ports loaded into a remote; its ports share the remote's port ID space.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PresetConfig {
    pub name: String,
    /// The JSON file the preset was loaded from or last saved to.
    #[serde(default)]
    pub file: Option<PathBuf>,
    #[serde(default = "yes")]
    pub expanded: bool,
    #[serde(default)]
    pub ports: Vec<PortConfig>,
}

impl RemoteConfig {
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref().filter(|s| !s.trim().is_empty())
    }
    pub fn display_name(&self) -> String {
        self.label()
            .map(str::to_owned)
            .unwrap_or_else(|| self.target.display_name())
    }
    /// Plain ports followed by every preset's ports.
    pub fn all_ports(&self) -> impl Iterator<Item = &PortConfig> {
        self.ports
            .iter()
            .chain(self.presets.iter().flat_map(|p| &p.ports))
    }
    pub fn port(&self, id: PortId) -> Option<&PortConfig> {
        self.all_ports().find(|p| p.id == id)
    }
    pub fn allocate_port(&mut self) -> Result<PortId, String> {
        let id = PortId::new(self.next_port_id)?;
        self.next_port_id = self
            .next_port_id
            .checked_add(1)
            .ok_or("Port ID space exhausted")?;
        Ok(id)
    }
    /// The remote's own ports, or those of the preset at the given index.
    fn group_mut(&mut self, preset: Option<usize>) -> &mut Vec<PortConfig> {
        match preset {
            None => &mut self.ports,
            Some(i) => &mut self.presets[i].ports,
        }
    }
    /// Moves a port into the remote's own ports or a preset, before the port that was at
    /// `index` there; an index past the end appends. The port keeps its ID, so a running
    /// tunnel is unaffected. Returns whether anything moved.
    pub fn move_port(&mut self, id: PortId, preset: Option<usize>, mut index: usize) -> bool {
        if preset.is_some_and(|i| i >= self.presets.len()) {
            return false;
        }
        let Some((from, position)) = std::iter::once(None)
            .chain((0..self.presets.len()).map(Some))
            .find_map(|g| Some((g, self.group_mut(g).iter().position(|p| p.id == id)?)))
        else {
            return false;
        };
        let port = self.group_mut(from).remove(position);
        if from == preset && position < index {
            index -= 1;
        }
        let target = self.group_mut(preset);
        let index = index.min(target.len());
        target.insert(index, port);
        (from, position) != (preset, index)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PortConfig {
    pub id: PortId,
    #[serde(default)]
    pub label: Option<String>,
    pub remote_port: u16,
    pub local_port: u16,
    #[serde(default)]
    pub auto_reconnect: bool,
    #[serde(default)]
    pub direction: Forward,
    /// Listen on 0.0.0.0 instead of loopback so other computers can connect.
    #[serde(default)]
    pub listen_all: bool,
}
/// Which side listens: `Local` (ssh -L) makes the remote port reachable on this computer,
/// `Remote` (ssh -R) makes the local port reachable on the remote host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Forward {
    #[default]
    Local,
    Remote,
}
impl PortConfig {
    pub fn new(id: PortId) -> Self {
        Self {
            id,
            label: None,
            remote_port: 8080,
            local_port: 8080,
            auto_reconnect: false,
            direction: Forward::Local,
            listen_all: false,
        }
    }
    /// The address the forward listens on, on this computer for -L or the remote for -R.
    pub fn listen_address(&self) -> std::net::Ipv4Addr {
        if self.listen_all {
            std::net::Ipv4Addr::UNSPECIFIED
        } else {
            std::net::Ipv4Addr::LOCALHOST
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.remote_port == 0 || self.local_port == 0 {
            return Err("Ports must be between 1 and 65535".into());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SshTarget {
    Custom {
        host: String,
        username: Option<String>,
        port: Option<u16>,
        /// ProxyJump hops in connection order, each `[user@]host[:port]`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        jump: Vec<String>,
    },
    Config {
        alias: String,
        host_name: Option<String>,
    },
}
impl SshTarget {
    pub fn display_name(&self) -> String {
        match self {
            Self::Custom {
                host,
                username,
                port,
                ..
            } => format!(
                "{}{host}{}",
                username
                    .as_ref()
                    .map(|u| format!("{u}@"))
                    .unwrap_or_default(),
                port.map(|p| format!(":{p}")).unwrap_or_default()
            ),
            Self::Config { alias, .. } => alias.clone(),
        }
    }
    pub fn hint(&self) -> String {
        match self {
            Self::Custom {
                host,
                username,
                port,
                jump,
            } => format!(
                "{}{}:{}{}",
                username
                    .as_ref()
                    .map(|u| format!("{u}@"))
                    .unwrap_or_default(),
                host,
                port.unwrap_or(22),
                if jump.is_empty() {
                    String::new()
                } else {
                    format!(" via {}", jump.join(", "))
                }
            ),
            Self::Config { alias, .. } => format!("SSH alias: {alias}"),
        }
    }
    pub fn destination(&self) -> &str {
        match self {
            Self::Custom { host, .. } => host,
            Self::Config { alias, .. } => alias,
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        validate_destination(self.destination())?;
        if let Self::Custom {
            username,
            port,
            jump,
            ..
        } = self
        {
            if *port == Some(0) {
                return Err("SSH port must be between 1 and 65535".into());
            }
            if let Some(user) = username {
                validate_username(user)?;
            }
            for hop in jump {
                validate_jump_host(hop)?;
            }
        }
        Ok(())
    }
}
pub fn validate_destination(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 255
        || value.starts_with('-')
        || value.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '@' | '/' | '\\' | '%' | '"' | '\'' | '=')
        })
    {
        return Err("Enter a hostname, IP address, or SSH alias; put username and port in their separate fields".into());
    }
    if value.contains(':') {
        if value.parse::<IpAddr>().is_err() {
            return Err("Use an unbracketed IPv6 address; enter the SSH port separately".into());
        }
    } else if !value
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err("Invalid hostname or SSH alias".into());
    }
    Ok(())
}
/// One `-J` hop: `[user@]host[:port]`, with IPv6 addresses in brackets when a port follows.
pub fn validate_jump_host(value: &str) -> Result<(), String> {
    let err = || {
        format!(
            "Invalid jump host \"{value}\"; use [user@]host[:port], separating hops with commas"
        )
    };
    if value.contains([',', ';']) {
        return Err(err());
    }
    let (user, rest) = match value.split_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, value),
    };
    if let Some(user) = user {
        validate_username(user).map_err(|_| err())?;
    }
    let (host, port) = match rest.strip_prefix('[') {
        Some(inner) => {
            let (ip, tail) = inner.split_once(']').ok_or_else(err)?;
            ip.parse::<Ipv6Addr>().map_err(|_| err())?;
            let port = if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':').ok_or_else(err)?)
            };
            (ip, port)
        }
        None => match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        },
    };
    validate_destination(host).map_err(|_| err())?;
    if let Some(port) = port {
        port.parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(err)?;
    }
    Ok(())
}
pub fn validate_username(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.starts_with('-')
        || value.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '@' | '"' | '\'' | '=' | '/')
        })
    {
        return Err("Invalid SSH username".into());
    }
    Ok(())
}
impl AppConfig {
    pub fn allocate_remote(&mut self) -> Result<RemoteId, String> {
        let id = RemoteId::new(self.next_remote_id)?;
        self.next_remote_id = self
            .next_remote_id
            .checked_add(1)
            .ok_or("Remote ID space exhausted")?;
        Ok(id)
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "Unsupported configuration version {}",
                self.schema_version
            ));
        }
        let mut remotes = HashSet::new();
        let mut max_remote = 0;
        for remote in &self.remotes {
            if !remotes.insert(remote.id) {
                return Err(format!("Duplicate remote ID {}", remote.id));
            }
            max_remote = max_remote.max(remote.id.get());
            remote.target.validate()?;
            let mut ports = HashSet::new();
            let mut max_port = 0;
            for port in remote.all_ports() {
                port.validate()?;
                if !ports.insert(port.id) {
                    return Err(format!("Duplicate port ID {} in {}", port.id, remote.id));
                }
                max_port = max_port.max(port.id.get());
            }
            if remote.next_port_id <= max_port {
                return Err(format!("Invalid port allocation counter in {}", remote.id));
            }
        }
        if self.next_remote_id <= max_remote {
            return Err("Invalid remote allocation counter".into());
        }
        let mut identities = HashSet::new();
        for saved in &self.saved_passwords {
            let key = &saved.identity;
            if !self
                .remotes
                .iter()
                .any(|r| r.id == key.remote && r.target == key.target)
                || !identities.insert(key)
                || (saved.windows_dpapi.is_empty() == saved.macos_keychain.is_none())
                || saved.windows_dpapi.len() > 65536
                || saved.macos_keychain.as_ref().is_some_and(|reference| {
                    reference.len() != 64 || !reference.bytes().all(|b| b.is_ascii_hexdigit())
                })
                || key.endpoint.port == 0
            {
                return Err("Invalid saved password identity or encrypted data".into());
            }
            validate_destination(&key.endpoint.host)?;
            validate_username(&key.endpoint.user)?;
        }
        Ok(())
    }
}
/// Legacy migration is performed in memory. The store preserves original bytes before saving.
pub fn decode(bytes: &[u8]) -> Result<(AppConfig, bool), String> {
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid JSON: {e}"))?;
    let object = value
        .as_object_mut()
        .ok_or("Configuration must be a JSON object")?;
    let legacy = !object.contains_key("schema_version");
    if legacy {
        let remotes = object
            .entry("remotes")
            .or_insert(serde_json::json!([]))
            .as_array_mut()
            .ok_or("remotes must be an array")?;
        let mut max_remote = 0;
        for remote in remotes {
            let obj = remote.as_object_mut().ok_or("Invalid remote")?;
            let id = obj
                .get("id")
                .and_then(|v| v.as_u64())
                .filter(|v| *v > 0)
                .ok_or("Remote identity is missing or invalid")?;
            max_remote = max_remote.max(id);
            let ports = obj
                .entry("ports")
                .or_insert(serde_json::json!([]))
                .as_array_mut()
                .ok_or("ports must be an array")?;
            let mut max_port = 0;
            for port in ports {
                let id = port
                    .get("id")
                    .and_then(|v| v.as_u64())
                    .filter(|v| *v > 0)
                    .ok_or("Port identity is missing or invalid")?;
                max_port = max_port.max(id);
            }
            obj.insert(
                "next_port_id".into(),
                serde_json::json!(max_port.checked_add(1).ok_or("Port ID space exhausted")?),
            );
        }
        object.insert("schema_version".into(), SCHEMA_VERSION.into());
        object.insert(
            "next_remote_id".into(),
            max_remote
                .checked_add(1)
                .ok_or("Remote ID space exhausted")?
                .into(),
        );
    }
    let config: AppConfig =
        serde_json::from_value(value).map_err(|e| format!("Invalid configuration: {e}"))?;
    config.validate()?;
    Ok((config, legacy))
}
pub fn default_config_path() -> Result<PathBuf, String> {
    ProjectDirs::from("dev", "Porter", "Porter")
        .map(|d| d.config_dir().join("config.json"))
        .ok_or_else(|| "Cannot locate the Porter user configuration directory. Startup is blocked; use --config only for an explicitly selected configuration.".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    const LEGACY: &str = r#"{"remotes":[{"id":7,"target":{"kind":"custom","host":"example.com","username":null,"port":22},"ports":[{"id":9,"remote_port":80,"local_port":8080}]}]}"#;
    #[test]
    fn migration_preserves_data_and_allocates_above_history() {
        let (mut c, legacy) = decode(LEGACY.as_bytes()).unwrap();
        assert!(legacy);
        assert_eq!(c.allocate_remote().unwrap().get(), 8);
        let r = &mut c.remotes[0];
        assert_eq!(r.allocate_port().unwrap().get(), 10);
        assert_eq!(r.ports[0].direction, Forward::Local);
        r.ports.clear();
        assert_eq!(r.allocate_port().unwrap().get(), 11);
        assert!(r.expanded);
        assert!(!r.ports.iter().any(|p| p.auto_reconnect));
    }
    #[test]
    fn invalid_data_never_becomes_executable() {
        for input in [
            LEGACY.replace("\"id\":9", "\"id\":0"),
            LEGACY.replace("\"local_port\":8080", "\"local_port\":0"),
            LEGACY.replace("example.com", "-V"),
            LEGACY.replace("\"id\":7,", ""),
            LEGACY.replace("\"id\":7", "\"id\":18446744073709551615"),
        ] {
            assert!(decode(input.as_bytes()).is_err(), "{input}");
        }
    }
    #[test]
    fn jump_hosts_are_single_safe_hops() {
        for ok in [
            "bastion",
            "u@bastion:2222",
            "10.0.0.1",
            "[::1]",
            "u@[::1]:22",
        ] {
            assert!(validate_jump_host(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-oProxyCommand=x",
            "a,b",
            "a b",
            "a:0",
            "[::1]x",
            "u@",
            "ssh://a",
        ] {
            assert!(validate_jump_host(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn duplicate_ids_are_rejected() {
        let (mut c, _) = decode(LEGACY.as_bytes()).unwrap();
        c.remotes.push(c.remotes[0].clone());
        assert!(c.validate().is_err());
        c.remotes.pop();
        let port = c.remotes[0].ports[0].clone();
        c.remotes[0].ports.push(port);
        assert!(c.validate().is_err());
    }
    #[test]
    fn preset_ports_share_the_remote_id_space() {
        let (mut c, _) = decode(LEGACY.as_bytes()).unwrap();
        let mut port = c.remotes[0].ports[0].clone();
        c.remotes[0].presets.push(PresetConfig {
            name: "Dev".into(),
            file: None,
            expanded: true,
            ports: vec![port.clone()],
        });
        assert!(c.validate().is_err());
        port.id = PortId::new(10).unwrap();
        c.remotes[0].presets[0].ports = vec![port];
        assert!(c.validate().is_err(), "counter must be above preset ports");
        c.remotes[0].next_port_id = 11;
        assert!(c.validate().is_ok());
    }
    #[test]
    fn ports_move_within_and_between_groups() {
        let id = |n| PortId::new(n).unwrap();
        let (mut c, _) = decode(LEGACY.as_bytes()).unwrap();
        let r = &mut c.remotes[0];
        r.ports = (1..=3).map(|n| PortConfig::new(id(n))).collect();
        r.presets.push(PresetConfig {
            name: "Dev".into(),
            file: None,
            expanded: true,
            ports: vec![PortConfig::new(id(4))],
        });
        let order = |r: &RemoteConfig, g: Option<usize>| -> Vec<u64> {
            let ports = g.map_or(&r.ports, |i| &r.presets[i].ports);
            ports.iter().map(|p| p.id.get()).collect()
        };
        // Dropping a port just before or after itself changes nothing.
        assert!(!r.move_port(id(1), None, 0));
        assert!(!r.move_port(id(1), None, 1));
        assert!(r.move_port(id(1), None, 3));
        assert_eq!(order(r, None), [2, 3, 1]);
        assert!(r.move_port(id(3), Some(0), 0));
        assert_eq!(
            (order(r, None), order(r, Some(0))),
            (vec![2, 1], vec![3, 4])
        );
        assert!(r.move_port(id(4), None, usize::MAX));
        assert_eq!(
            (order(r, None), order(r, Some(0))),
            (vec![2, 1, 4], vec![3])
        );
        assert!(!r.move_port(id(2), Some(1), 0));
    }
    #[test]
    fn future_schema_is_rejected() {
        assert!(decode(br#"{"schema_version":99,"next_remote_id":1}"#).is_err());
    }
    #[test]
    fn targets_are_not_ssh_options_or_combined_fields() {
        for v in [
            "-V",
            "u@host",
            "host:22",
            "ssh://host",
            "host\nfoo",
            "[::1]",
        ] {
            assert!(validate_destination(v).is_err());
        }
        for v in [
            "::1",
            "2001:db8::1",
            "example.com",
            "work_machine",
            "127.0.0.1",
        ] {
            assert!(validate_destination(v).is_ok());
        }
    }
    #[test]
    fn counter_exhaustion_is_reported() {
        let mut c = AppConfig {
            next_remote_id: u64::MAX,
            ..Default::default()
        };
        assert!(c.allocate_remote().is_err());
    }
}
