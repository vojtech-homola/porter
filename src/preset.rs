//! Port presets: JSON files of port pairs, and the listener conflicts that decide what may start.
use crate::{
    config::{AppConfig, Forward, PortConfig, PresetConfig, RemoteConfig, RemoteId},
    tunnel::TunnelKey,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::Path,
};

/// The file holds only the port pairs; IDs are allocated when it is loaded into a remote.
#[derive(Serialize, Deserialize)]
struct PresetFile {
    #[serde(default)]
    name: String,
    #[serde(default)]
    ports: Vec<FilePort>,
}
#[derive(Serialize, Deserialize)]
struct FilePort {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    remote_port: u16,
    local_port: u16,
    #[serde(default)]
    direction: Forward,
    #[serde(default)]
    auto_reconnect: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    listen_all: bool,
}

/// Adds the preset in `path` to the remote; a file without a name is named after the file.
pub fn load_into(remote: &mut RemoteConfig, path: &Path) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let file: PresetFile = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid preset {}: {e}", path.display()))?;
    let name = if file.name.trim().is_empty() {
        path.file_stem()
            .map_or_else(|| "Preset".into(), |s| s.to_string_lossy().into_owned())
    } else {
        file.name
    };
    let mut ports = Vec::with_capacity(file.ports.len());
    for p in file.ports {
        let port = PortConfig {
            id: remote.allocate_port()?,
            label: p.label.filter(|l| !l.is_empty()),
            remote_port: p.remote_port,
            local_port: p.local_port,
            auto_reconnect: p.auto_reconnect,
            direction: p.direction,
            listen_all: p.listen_all,
        };
        port.validate()?;
        ports.push(port);
    }
    remote.presets.push(PresetConfig {
        name,
        file: Some(path.to_owned()),
        expanded: true,
        ports,
    });
    Ok(())
}

pub fn save(path: &Path, preset: &PresetConfig) -> Result<(), String> {
    let file = PresetFile {
        name: preset.name.clone(),
        ports: preset
            .ports
            .iter()
            .map(|p| FilePort {
                label: p.label.clone(),
                remote_port: p.remote_port,
                local_port: p.local_port,
                direction: p.direction,
                auto_reconnect: p.auto_reconnect,
                listen_all: p.listen_all,
            })
            .collect(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| format!("Cannot save {}: {e}", path.display()))
}

/// Where a forward listens: this computer for -L, the remote host for -R.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Listener {
    Local(u16),
    Remote(RemoteId, u16),
}
impl fmt::Display for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Local(port) => write!(f, "Local port {port}"),
            Self::Remote(_, port) => write!(f, "Remote port {port}"),
        }
    }
}

/// Why stopped ports and presets cannot start, as tooltip text.
#[derive(Debug, Default)]
pub struct Blocks {
    pub ports: HashMap<TunnelKey, String>,
    /// Keyed by remote and preset index.
    pub presets: HashMap<(RemoteId, usize), String>,
}

struct Slot<'a> {
    key: TunnelKey,
    group: (RemoteId, Option<usize>),
    listener: Listener,
    active: bool,
    remote: &'a RemoteConfig,
    preset: Option<&'a PresetConfig>,
    port: &'a PortConfig,
}

/// A stopped port cannot start while another port with the same listener is active, or
/// belongs to a different preset that is running. A preset cannot start its stopped ports
/// while any of them is blocked or two of them share a listener.
pub fn blocks(config: &AppConfig, active: impl Fn(TunnelKey) -> bool) -> Blocks {
    let mut slots = vec![];
    for remote in &config.remotes {
        let presets = remote
            .presets
            .iter()
            .enumerate()
            .map(|(i, p)| (Some(i), Some(p), &p.ports));
        for (index, preset, ports) in std::iter::once((None, None, &remote.ports)).chain(presets) {
            for port in ports {
                let key = TunnelKey {
                    remote_id: remote.id,
                    port_id: port.id,
                };
                let listener = match port.direction {
                    Forward::Local => Listener::Local(port.local_port),
                    Forward::Remote => Listener::Remote(remote.id, port.remote_port),
                };
                slots.push(Slot {
                    key,
                    group: (remote.id, index),
                    listener,
                    active: active(key),
                    remote,
                    preset,
                    port,
                });
            }
        }
    }
    let running: HashSet<_> = slots
        .iter()
        .filter(|s| s.active && s.preset.is_some())
        .map(|s| s.group)
        .collect();
    let mut blocks = Blocks::default();
    for slot in slots.iter().filter(|s| !s.active) {
        let Some(holder) = slots.iter().find(|h| {
            h.key != slot.key
                && h.listener == slot.listener
                && (h.active || h.group != slot.group && running.contains(&h.group))
        }) else {
            continue;
        };
        let reason = if holder.active {
            format!("{} is already used by {}.", slot.listener, describe(holder))
        } else {
            format!(
                "{} is reserved by running preset \"{}\" on {}.",
                slot.listener,
                holder.preset.map_or("", |p| &p.name),
                holder.remote.display_name()
            )
        };
        if let (remote, Some(index)) = slot.group {
            blocks
                .presets
                .entry((remote, index))
                .or_insert(reason.clone());
        }
        blocks.ports.insert(slot.key, reason);
    }
    // Starting the whole preset would start both stopped ports of a duplicate listener; one
    // would fail.
    for (i, slot) in slots.iter().enumerate() {
        let (remote, Some(index)) = slot.group else {
            continue;
        };
        if !slot.active
            && slots[i + 1..].iter().any(|other| {
                !other.active && other.group == slot.group && other.listener == slot.listener
            })
        {
            let reason = format!(
                "{} is used by more than one port in this preset.",
                slot.listener
            );
            blocks.presets.entry((remote, index)).or_insert(reason);
        }
    }
    blocks
}
fn describe(slot: &Slot) -> String {
    let what = slot
        .port
        .label
        .as_deref()
        .filter(|l| !l.trim().is_empty())
        .map_or_else(|| "a tunnel".into(), |l| format!("\"{l}\""));
    let within = slot
        .preset
        .map(|p| format!(" in preset \"{}\"", p.name))
        .unwrap_or_default();
    format!("{what}{within} on {}", slot.remote.display_name())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{PortId, SshTarget};
    fn port(id: u64, remote_port: u16, local_port: u16, direction: Forward) -> PortConfig {
        PortConfig {
            remote_port,
            local_port,
            direction,
            ..PortConfig::new(PortId::new(id).unwrap())
        }
    }
    fn remote(id: u64, ports: Vec<PortConfig>, presets: Vec<PresetConfig>) -> RemoteConfig {
        RemoteConfig {
            id: RemoteId::new(id).unwrap(),
            label: None,
            target: SshTarget::Config {
                alias: format!("host{id}"),
                host_name: None,
            },
            expanded: true,
            next_port_id: 100,
            ports,
            presets,
        }
    }
    fn preset(ports: Vec<PortConfig>) -> PresetConfig {
        PresetConfig {
            name: "Dev".into(),
            file: None,
            expanded: true,
            ports,
        }
    }
    fn key(remote: u64, port: u64) -> TunnelKey {
        TunnelKey {
            remote_id: RemoteId::new(remote).unwrap(),
            port_id: PortId::new(port).unwrap(),
        }
    }
    fn config(remotes: Vec<RemoteConfig>) -> AppConfig {
        AppConfig {
            next_remote_id: 10,
            remotes,
            ..Default::default()
        }
    }
    #[test]
    fn running_preset_reserves_its_listeners() {
        let c = config(vec![
            remote(
                1,
                vec![],
                vec![preset(vec![
                    port(1, 90, 9000, Forward::Local),
                    port(2, 80, 8080, Forward::Local),
                ])],
            ),
            remote(2, vec![port(1, 81, 8080, Forward::Local)], vec![]),
        ]);
        let blocks = blocks(&c, |k| k == key(1, 1));
        let reason = &blocks.ports[&key(2, 1)];
        assert!(
            reason.contains("reserved by running preset \"Dev\""),
            "{reason}"
        );
        // The preset's own stopped port isn't blocked by a stopped outside port.
        assert!(!blocks.ports.contains_key(&key(1, 2)));
        assert!(blocks.presets.is_empty());
    }
    #[test]
    fn active_port_blocks_preset_start() {
        let c = config(vec![remote(
            1,
            vec![port(1, 80, 8080, Forward::Local)],
            vec![preset(vec![port(2, 81, 8080, Forward::Local)])],
        )]);
        let blocks = blocks(&c, |k| k == key(1, 1));
        assert!(blocks.presets[&(key(1, 1).remote_id, 0)].contains("Local port 8080"));
        assert!(blocks.ports.contains_key(&key(1, 2)));
    }
    #[test]
    fn duplicate_listener_within_preset_blocks_start_all() {
        let c = config(vec![remote(
            1,
            vec![],
            vec![preset(vec![
                port(1, 80, 8080, Forward::Local),
                port(2, 81, 8080, Forward::Local),
            ])],
        )]);
        let blocks = blocks(&c, |_| false);
        let reason = &blocks.presets[&(key(1, 1).remote_id, 0)];
        assert!(reason.contains("more than one port"), "{reason}");
        // Either port can still be started on its own.
        assert!(blocks.ports.is_empty());
    }
    #[test]
    fn running_preset_checks_its_stopped_ports() {
        let c = config(vec![
            remote(
                1,
                vec![],
                vec![preset(vec![
                    port(1, 90, 9000, Forward::Local),
                    port(2, 80, 8080, Forward::Local),
                    port(3, 81, 8080, Forward::Local),
                ])],
            ),
            remote(
                2,
                vec![],
                vec![preset(vec![
                    port(1, 90, 9001, Forward::Local),
                    port(2, 91, 9000, Forward::Local),
                ])],
            ),
        ]);
        let blocks = blocks(&c, |k| k == key(1, 1) || k == key(2, 1));
        let reason = &blocks.presets[&(key(1, 1).remote_id, 0)];
        assert!(reason.contains("more than one port"), "{reason}");
        let reason = &blocks.presets[&(key(2, 1).remote_id, 0)];
        assert!(reason.contains("Local port 9000"), "{reason}");
    }
    #[test]
    fn remote_forwards_collide_only_on_the_same_remote() {
        let c = config(vec![
            remote(
                1,
                vec![
                    port(1, 9000, 80, Forward::Remote),
                    port(2, 9000, 81, Forward::Remote),
                    port(3, 80, 9000, Forward::Local),
                ],
                vec![],
            ),
            remote(2, vec![port(1, 9000, 80, Forward::Remote)], vec![]),
        ]);
        let blocks = blocks(&c, |k| k == key(1, 1));
        assert!(blocks.ports.contains_key(&key(1, 2)));
        assert!(!blocks.ports.contains_key(&key(1, 3)));
        assert!(!blocks.ports.contains_key(&key(2, 1)));
    }
    #[test]
    fn file_round_trip_allocates_fresh_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dev.json");
        let mut source = preset(vec![
            port(1, 80, 8080, Forward::Local),
            port(2, 5432, 15432, Forward::Remote),
        ]);
        source.ports[0].label = Some("web".into());
        source.ports[1].auto_reconnect = true;
        save(&path, &source).unwrap();
        let mut target = remote(1, vec![port(100, 1, 1, Forward::Local)], vec![]);
        target.next_port_id = 101;
        load_into(&mut target, &path).unwrap();
        let loaded = &target.presets[0];
        assert_eq!(loaded.name, "Dev");
        assert_eq!(loaded.file.as_deref(), Some(path.as_path()));
        assert_eq!(
            loaded.ports.iter().map(|p| p.id.get()).collect::<Vec<_>>(),
            [101, 102]
        );
        for (a, b) in loaded.ports.iter().zip(&source.ports) {
            assert_eq!(
                (
                    &a.label,
                    a.remote_port,
                    a.local_port,
                    a.direction,
                    a.auto_reconnect
                ),
                (
                    &b.label,
                    b.remote_port,
                    b.local_port,
                    b.direction,
                    b.auto_reconnect
                )
            );
        }
    }
}
