//! Read-only alias discovery. Never evaluates Match exec or runs ssh.
use directories::UserDirs;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshHostEntry {
    pub alias: String,
    pub host_name: Option<String>,
}
#[derive(Default)]
struct Parser {
    entries: BTreeMap<String, SshHostEntry>,
    aliases: Vec<String>,
    host_name: Option<String>,
    stack: HashSet<PathBuf>,
    bytes: usize,
}
pub fn load_user_ssh_config() -> Result<Vec<SshHostEntry>, String> {
    let home = UserDirs::new().ok_or("Cannot locate user SSH directory")?;
    load_ssh_config(&home.home_dir().join(".ssh/config"))
}
pub fn load_ssh_config(path: &Path) -> Result<Vec<SshHostEntry>, String> {
    let mut parser = Parser::default();
    match fs::metadata(path) {
        Ok(_) => parser.file(path, path.parent().unwrap_or(Path::new(".")), 0)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Cannot inspect {}: {e}", path.display())),
    }
    parser.flush();
    Ok(parser.entries.into_values().collect())
}
pub fn parse_ssh_config(contents: &str) -> Vec<SshHostEntry> {
    let mut p = Parser::default();
    for line in contents.lines() {
        if let Ok(tokens) = tokenize(line) {
            p.directive(&tokens);
        }
    }
    p.flush();
    p.entries.into_values().collect()
}
impl Parser {
    fn flush(&mut self) {
        for alias in self.aliases.drain(..) {
            self.entries
                .entry(alias.clone())
                .or_insert_with(|| SshHostEntry {
                    alias,
                    host_name: self.host_name.clone(),
                });
        }
        self.host_name = None;
    }
    fn directive(&mut self, tokens: &[String]) {
        let Some(key) = tokens.first() else { return };
        if key.eq_ignore_ascii_case("host") {
            self.flush();
            self.aliases = tokens[1..]
                .iter()
                .filter(|a| {
                    !a.starts_with('!')
                        && !a.contains(['*', '?', '['])
                        && crate::config::validate_destination(a).is_ok()
                })
                .cloned()
                .collect();
        } else if key.eq_ignore_ascii_case("match") {
            self.flush();
        } else if key.eq_ignore_ascii_case("hostname")
            && self.host_name.is_none()
            && !self.aliases.is_empty()
        {
            self.host_name = tokens.get(1).cloned();
        }
    }
    fn file(&mut self, path: &Path, ssh_dir: &Path, depth: usize) -> Result<(), String> {
        if depth >= 16 {
            return Err("SSH Include recursion exceeds 16 levels".into());
        }
        let canonical =
            fs::canonicalize(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        if !self.stack.insert(canonical.clone()) {
            return Err(format!("SSH Include cycle at {}", path.display()));
        }
        let remaining = (4 * 1024 * 1024usize).saturating_sub(self.bytes);
        let mut bytes = vec![];
        fs::File::open(path)
            .and_then(|f| f.take(remaining as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| e.to_string())?;
        self.bytes += bytes.len();
        if self.bytes > 4 * 1024 * 1024 {
            return Err("SSH discovery input exceeds 4 MiB".into());
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("SSH config {} is not UTF-8", path.display()))?;
        for (line_number, line) in text.lines().enumerate() {
            let tokens = tokenize(line)
                .map_err(|e| format!("{}:{}: {e}", path.display(), line_number + 1))?;
            if tokens
                .first()
                .is_some_and(|k| k.eq_ignore_ascii_case("include"))
            {
                for pattern in &tokens[1..] {
                    let path = if let Some(relative) = pattern.strip_prefix("~/") {
                        ssh_dir.parent().unwrap_or(ssh_dir).join(relative)
                    } else {
                        let p = PathBuf::from(pattern);
                        if p.is_absolute() { p } else { ssh_dir.join(p) }
                    };
                    for included in expand_glob(&path)? {
                        self.file(&included, ssh_dir, depth + 1)?;
                    }
                }
            } else {
                self.directive(&tokens);
            }
        }
        self.stack.remove(&canonical);
        Ok(())
    }
}
fn tokenize(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = vec![];
    let mut token = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    let mut keyword_done = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' if quoted && chars.peek() == Some(&'"') => {
                token.push(chars.next().unwrap());
            }
            '#' if !quoted => break,
            '=' if !quoted && !keyword_done => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
                keyword_done = true;
            }
            c if c.is_whitespace() && !quoted => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
                // Keep the first '=' separator legal after whitespace.
            }
            _ => {
                if tokens.len() > 1 || tokens.len() == 1 && !token.is_empty() {
                    keyword_done = true;
                }
                token.push(c);
            }
        }
    }
    if quoted {
        return Err("Unterminated quoted SSH value".into());
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    // Whitespace-separated "Host = name" leaves no literal '=' token.
    Ok(tokens)
}
fn expand_glob(pattern: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![PathBuf::new()];
    for component in pattern.components() {
        let part = component.as_os_str().to_string_lossy();
        if part.contains(['*', '?', '[']) {
            let mut expanded = vec![];
            for parent in paths {
                let entries = match fs::read_dir(&parent) {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e.to_string()),
                };
                for entry in entries {
                    let entry = entry.map_err(|e| e.to_string())?;
                    if glob_match(&part, &entry.file_name().to_string_lossy()) {
                        expanded.push(entry.path());
                    }
                }
            }
            paths = expanded;
        } else {
            for path in &mut paths {
                path.push(component.as_os_str());
            }
        }
        if paths.len() > 4096 {
            return Err("SSH Include expands to more than 4096 paths".into());
        }
    }
    paths.retain(|p| p.is_file());
    paths.sort();
    Ok(paths)
}
fn glob_match(pattern: &str, value: &str) -> bool {
    fn check(
        p: &[char],
        v: &[char],
        memo: &mut std::collections::HashMap<(usize, usize), bool>,
    ) -> bool {
        let key = (p.len(), v.len());
        if let Some(value) = memo.get(&key) {
            return *value;
        }
        let result = match p.first() {
            None => v.is_empty(),
            Some('*') => check(&p[1..], v, memo) || !v.is_empty() && check(p, &v[1..], memo),
            Some('?') => !v.is_empty() && check(&p[1..], &v[1..], memo),
            Some('[') => {
                let Some(end) = p.iter().position(|c| *c == ']') else {
                    return false;
                };
                if v.is_empty() {
                    return false;
                }
                let mut set = &p[1..end];
                let negate = set.first() == Some(&'!');
                if negate {
                    set = &set[1..];
                }
                let mut matched = false;
                let mut i = 0;
                while i < set.len() {
                    if i + 2 < set.len() && set[i + 1] == '-' {
                        matched |= set[i] <= v[0] && v[0] <= set[i + 2];
                        i += 3;
                    } else {
                        matched |= set[i] == v[0];
                        i += 1;
                    }
                }
                matched != negate && check(&p[end + 1..], &v[1..], memo)
            }
            Some(c) => v.first() == Some(c) && check(&p[1..], &v[1..], memo),
        };
        memo.insert(key, result);
        result
    }
    // Cap pattern size to keep wildcard expansion work bounded.
    pattern.len() <= 512
        && value.len() <= 512
        && check(
            &pattern.chars().collect::<Vec<_>>(),
            &value.chars().collect::<Vec<_>>(),
            &mut std::collections::HashMap::new(),
        )
}
pub struct DiscoveryWorker {
    request: SyncSender<()>,
    results: Receiver<Result<Vec<SshHostEntry>, String>>,
}
impl DiscoveryWorker {
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let (etx, erx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            while rx.recv().is_ok() {
                if etx.send(load_user_ssh_config()).is_err() {
                    break;
                }
                wake();
            }
        });
        let worker = Self {
            request: tx,
            results: erx,
        };
        worker.refresh();
        worker
    }
    pub fn refresh(&self) {
        let _ = self.request.try_send(());
    }
    pub fn results(&self) -> impl Iterator<Item = Result<Vec<SshHostEntry>, String>> + '_ {
        self.results.try_iter()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supports_equals_quotes_and_first_value() {
        let p = parse_ssh_config(
            "Host = \"demo\" alias\nHostName=\"right.example\" # note\nHostName wrong.example\nMatch host other\nHostName another.example",
        );
        assert_eq!(p.len(), 2);
        assert!(
            p.iter()
                .all(|p| p.host_name.as_deref() == Some("right.example"))
        );
    }
    #[test]
    fn match_does_not_contaminate_preceding_host() {
        assert_eq!(
            parse_ssh_config("Host a\nHostName right\nMatch host b\nHostName wrong")[0]
                .host_name
                .as_deref(),
            Some("right")
        );
    }
    #[test]
    fn includes_are_sorted_relative_and_cycles_rejected() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("conf")).unwrap();
        fs::write(d.path().join("config"), "Include conf/*.conf").unwrap();
        fs::write(d.path().join("conf/a.conf"), "Host a\nHostName first").unwrap();
        fs::write(d.path().join("conf/b.conf"), "Host b").unwrap();
        assert_eq!(load_ssh_config(&d.path().join("config")).unwrap().len(), 2);
        fs::write(d.path().join("conf/b.conf"), "Include config").unwrap();
        assert!(load_ssh_config(&d.path().join("config")).is_err());
    }
    #[test]
    fn glob_character_classes() {
        assert!(glob_match("a[0-9]?.conf", "a3b.conf"));
        assert!(!glob_match("a[!0-9]*", "a3"));
    }
    #[test]
    fn match_exec_is_never_evaluated() {
        assert_eq!(
            parse_ssh_config("Match exec \"never execute me\"\nHost real").len(),
            1
        );
    }
    #[test]
    fn discovery_bounds_depth_size_and_wildcard_work() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..17 {
            fs::write(
                d.path().join(format!("c{i}")),
                format!("Include c{}", i + 1),
            )
            .unwrap();
        }
        assert!(
            load_ssh_config(&d.path().join("c0"))
                .unwrap_err()
                .contains("16 levels")
        );
        fs::write(d.path().join("large"), vec![b' '; 4 * 1024 * 1024 + 1]).unwrap();
        assert!(
            load_ssh_config(&d.path().join("large"))
                .unwrap_err()
                .contains("4 MiB")
        );
        assert!(!glob_match(
            &format!("{}z", "*a".repeat(100)),
            &"a".repeat(200)
        ));
    }
}
