use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use directories::UserDirs;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHostEntry {
    pub alias: String,
    pub host_name: Option<String>,
}

pub fn load_user_ssh_config() -> Result<Vec<SshHostEntry>, String> {
    let Some(user_dirs) = UserDirs::new() else {
        return Ok(Vec::new());
    };

    let path = user_dirs.home_dir().join(".ssh").join("config");
    load_ssh_config(&path)
}

pub fn load_ssh_config(path: &Path) -> Result<Vec<SshHostEntry>, String> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(parse_ssh_config(&contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("Could not read SSH config at {}: {error}", path.display())),
    }
}

pub fn parse_ssh_config(contents: &str) -> Vec<SshHostEntry> {
    let mut entries = Vec::new();
    let mut current_aliases: Vec<String> = Vec::new();
    let mut current_host_name: Option<String> = None;

    for raw_line in contents.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }

        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else {
            continue;
        };

        if keyword.eq_ignore_ascii_case("Host") {
            flush_entries(&mut entries, &current_aliases, &current_host_name);
            current_aliases = parts
                .filter(|alias| is_selectable_alias(alias))
                .map(ToOwned::to_owned)
                .collect();
            current_host_name = None;
        } else if keyword.eq_ignore_ascii_case("HostName") {
            if let Some(host_name) = parts.next() {
                current_host_name = Some(host_name.to_owned());
            }
        }
    }

    flush_entries(&mut entries, &current_aliases, &current_host_name);
    deduplicate(entries)
}

fn flush_entries(
    entries: &mut Vec<SshHostEntry>,
    aliases: &[String],
    host_name: &Option<String>,
) {
    for alias in aliases {
        entries.push(SshHostEntry {
            alias: alias.clone(),
            host_name: host_name.clone(),
        });
    }
}

fn is_selectable_alias(alias: &str) -> bool {
    !alias.starts_with('!')
        && !alias.contains('*')
        && !alias.contains('?')
        && alias != "Host"
        && !alias.trim().is_empty()
}

fn strip_comment(line: &str) -> &str {
    line.split_once('#')
        .map(|(before_comment, _)| before_comment)
        .unwrap_or(line)
}

fn deduplicate(entries: Vec<SshHostEntry>) -> Vec<SshHostEntry> {
    let mut unique = BTreeMap::new();
    for entry in entries {
        unique.entry(entry.alias.clone()).or_insert(entry);
    }
    unique.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_aliases_and_host_names() {
        let config = r#"
            # personal machines
            Host workstation workstation-short
              HostName 192.168.1.100

            Host prod-*
              HostName ignored.example

            Host bastion
              User deploy
              HostName bastion.example.com # trailing comment
        "#;

        let entries = parse_ssh_config(config);

        assert_eq!(
            entries,
            vec![
                SshHostEntry {
                    alias: "bastion".to_owned(),
                    host_name: Some("bastion.example.com".to_owned()),
                },
                SshHostEntry {
                    alias: "workstation".to_owned(),
                    host_name: Some("192.168.1.100".to_owned()),
                },
                SshHostEntry {
                    alias: "workstation-short".to_owned(),
                    host_name: Some("192.168.1.100".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn excludes_wildcards_negations_and_blank_lines() {
        let config = r#"
            Host *
              ForwardAgent no

            Host !blocked concrete ?question
              HostName host.example
        "#;

        let entries = parse_ssh_config(config);

        assert_eq!(
            entries,
            vec![SshHostEntry {
                alias: "concrete".to_owned(),
                host_name: Some("host.example".to_owned()),
            }]
        );
    }
}
