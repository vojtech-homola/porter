use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

const CONFIG_FILE: &str = "config.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub remotes: Vec<RemoteConfig>,
    pub settings: AppSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            remotes: Vec::new(),
            settings: AppSettings::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppSettings {
    pub minimize_to_tray: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            minimize_to_tray: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RemoteConfig {
    pub id: u64,
    pub label: Option<String>,
    pub target: SshTarget,
    pub expanded: bool,
    pub ports: Vec<PortConfig>,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            id: 0,
            label: None,
            target: SshTarget::default(),
            expanded: true,
            ports: Vec::new(),
        }
    }
}

impl RemoteConfig {
    pub fn display_name(&self) -> String {
        self.label
            .as_ref()
            .filter(|label| !label.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| self.target.display_name())
    }

    pub fn target_hint(&self) -> String {
        let display_name = self.display_name();
        let hint = self.target.hint();
        if hint == display_name {
            String::new()
        } else {
            hint
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PortConfig {
    pub id: u64,
    pub label: Option<String>,
    pub remote_port: u16,
    pub local_port: u16,
}

impl Default for PortConfig {
    fn default() -> Self {
        Self {
            id: 0,
            label: None,
            remote_port: 8080,
            local_port: 8080,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SshTarget {
    Custom {
        host: String,
        username: Option<String>,
        port: Option<u16>,
    },
    Config {
        alias: String,
        host_name: Option<String>,
    },
}

impl Default for SshTarget {
    fn default() -> Self {
        Self::Custom {
            host: String::new(),
            username: None,
            port: None,
        }
    }
}

impl SshTarget {
    pub fn display_name(&self) -> String {
        match self {
            Self::Config { alias, .. } => alias.clone(),
            Self::Custom { host, .. } => host.clone(),
        }
    }

    pub fn hint(&self) -> String {
        match self {
            Self::Config {
                alias,
                host_name: Some(host_name),
            } if alias != host_name => format!("{alias} ({host_name})"),
            Self::Config { alias, .. } => alias.clone(),
            Self::Custom {
                host,
                username,
                port,
            } => {
                let mut target = username
                    .as_ref()
                    .filter(|value| !value.trim().is_empty())
                    .map(|user| format!("{user}@{host}"))
                    .unwrap_or_else(|| host.clone());

                if let Some(port) = port {
                    target.push(':');
                    target.push_str(&port.to_string());
                }

                target
            }
        }
    }

    pub fn command_target(&self) -> String {
        match self {
            Self::Config { alias, .. } => alias.clone(),
            Self::Custom {
                host,
                username,
                ..
            } => username
                .as_ref()
                .filter(|value| !value.trim().is_empty())
                .map(|user| format!("{user}@{host}"))
                .unwrap_or_else(|| host.clone()),
        }
    }

    pub fn ssh_port(&self) -> Option<u16> {
        match self {
            Self::Config { .. } => None,
            Self::Custom { port, .. } => *port,
        }
    }
}

pub fn default_config_path() -> PathBuf {
    ProjectDirs::from("dev", "Porter", "Porter")
        .map(|dirs| dirs.config_dir().join(CONFIG_FILE))
        .unwrap_or_else(|| PathBuf::from(CONFIG_FILE))
}

pub fn load_config(path: &Path) -> Result<AppConfig, String> {
    match fs::read_to_string(path) {
        Ok(contents) => serde_json::from_str(&contents)
            .map_err(|error| format!("Could not read Porter config at {}: {error}", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(AppConfig::default()),
        Err(error) => Err(format!(
            "Could not open Porter config at {}: {error}",
            path.display()
        )),
    }
}

pub fn save_config(path: &Path, config: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "Could not create Porter config directory {}: {error}",
                parent.display()
            )
        })?;
    }

    let contents = serde_json::to_string_pretty(config)
        .map_err(|error| format!("Could not serialize Porter config: {error}"))?;
    fs::write(path, contents)
        .map_err(|error| format!("Could not save Porter config at {}: {error}", path.display()))
}

pub fn next_remote_id(config: &AppConfig) -> u64 {
    config
        .remotes
        .iter()
        .map(|remote| remote.id)
        .max()
        .unwrap_or(0)
        + 1
}

pub fn next_port_id(remote: &RemoteConfig) -> u64 {
    remote
        .ports
        .iter()
        .map(|port| port.id)
        .max()
        .unwrap_or(0)
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trip_does_not_need_runtime_state() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(CONFIG_FILE);
        let mut config = AppConfig::default();
        config.settings.minimize_to_tray = true;
        config.remotes.push(RemoteConfig {
            id: 7,
            label: Some("workstation".to_owned()),
            target: SshTarget::Custom {
                host: "192.168.1.100".to_owned(),
                username: Some("vojtech".to_owned()),
                port: Some(2222),
            },
            expanded: false,
            ports: vec![PortConfig {
                id: 9,
                label: Some("dev server".to_owned()),
                remote_port: 8080,
                local_port: 9090,
            }],
        });

        save_config(&path, &config).expect("save config");
        let loaded = load_config(&path).expect("load config");

        assert_eq!(loaded, config);
    }
}
