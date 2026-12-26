//! Reads hosts from an OpenSSH client configuration.

use super::auth::expand_home;
use crate::models::{AuthType, Connection, validate_host};
use serde::Serialize;
use std::{collections::HashMap, path::Path};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHost {
    pub alias: String,
    pub connection: Connection,
    /// Alias or host named by ProxyJump (first hop only).
    pub jump: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub hosts: Vec<ImportedHost>,
    pub warnings: Vec<String>,
}

struct Block {
    patterns: Vec<String>,
    options: Vec<(String, String)>,
}

fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let value = line[end..].trim_start_matches(|c: char| c.is_whitespace() || c == '=');
    Some((line[..end].to_lowercase(), value.trim().trim_matches('"').to_string()))
}

fn wildcard(pattern: &str, name: &str) -> bool {
    fn m(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => m(&p[1..], n) || (!n.is_empty() && m(p, &n[1..])),
            (Some(b'?'), Some(_)) => m(&p[1..], &n[1..]),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && m(&p[1..], &n[1..]),
            _ => false,
        }
    }
    m(pattern.as_bytes(), name.as_bytes())
}

impl Block {
    fn matches(&self, alias: &str) -> bool {
        let mut hit = false;
        for p in &self.patterns {
            match p.strip_prefix('!') {
                Some(neg) if wildcard(neg, alias) => return false,
                Some(_) => {}
                None => hit |= wildcard(p, alias),
            }
        }
        hit
    }
}

fn parse_into(text: &str, base: &Path, depth: u8, blocks: &mut Vec<Block>, warnings: &mut Vec<String>) {
    let mut skipping = false;
    for (key, value) in text.lines().filter_map(split_line) {
        match key.as_str() {
            "host" => {
                skipping = false;
                blocks.push(Block {
                    patterns: value.split_whitespace().map(|s| s.trim_matches('"').into()).collect(),
                    options: vec![],
                });
            }
            "match" => {
                skipping = true;
                warnings.push(format!("Skipped a conditional block: Match {value}"));
            }
            _ if skipping => {}
            "include" => {
                if depth >= 8 {
                    warnings.push("Skipped an Include nested too deeply".into());
                    continue;
                }
                for pattern in value.split_whitespace() {
                    include(pattern, base, depth, blocks, warnings);
                }
            }
            _ => {
                if let Some(b) = blocks.last_mut() {
                    b.options.push((key, value));
                }
            }
        }
    }
}

fn include(pattern: &str, base: &Path, depth: u8, blocks: &mut Vec<Block>, warnings: &mut Vec<String>) {
    let path = expand_home(pattern);
    let path = if path.is_absolute() { path } else { base.join(path) };
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| wildcard(name, &e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    for f in files {
        match std::fs::read_to_string(&f) {
            Ok(text) => parse_into(&text, base, depth + 1, blocks, warnings),
            Err(e) => warnings.push(format!("Could not read {}: {e}", f.display())),
        }
    }
}

pub fn parse(text: &str, base: &Path, default_user: &str) -> ImportResult {
    let mut blocks = vec![Block { patterns: vec!["*".into()], options: vec![] }];
    let mut warnings = Vec::new();
    parse_into(text, base, 0, &mut blocks, &mut warnings);

    let mut hosts: Vec<ImportedHost> = Vec::new();
    let aliases: Vec<String> =
        blocks.iter().flat_map(|b| &b.patterns).filter(|p| !p.contains(['*', '?', '!'])).cloned().collect();
    for alias in aliases {
        if hosts.iter().any(|h| h.alias == alias) {
            continue;
        }
        // OpenSSH semantics: the first value obtained for each option wins.
        let mut opt: HashMap<&str, &str> = HashMap::new();
        for (k, v) in blocks.iter().filter(|b| b.matches(&alias)).flat_map(|b| &b.options) {
            opt.entry(k).or_insert(v);
        }
        let host = opt.get("hostname").map_or(alias.clone(), |h| h.replace("%h", &alias));
        if validate_host(&host).is_err() {
            warnings.push(format!("Skipped {alias}: \"{host}\" is not a usable host name"));
            continue;
        }
        let key = opt.get("identityfile").filter(|k| !k.eq_ignore_ascii_case("none"));
        let jump = opt
            .get("proxyjump")
            .filter(|j| !j.eq_ignore_ascii_case("none"))
            .and_then(|j| j.split(',').next_back())
            .map(|j| {
                let j = j.trim().rsplit('@').next().unwrap_or(j);
                j.split(':').next().unwrap_or(j).to_string()
            });
        if opt.contains_key("proxycommand") {
            warnings.push(format!("{alias} uses ProxyCommand, which is not supported"));
        }
        hosts.push(ImportedHost {
            connection: Connection {
                id: String::new(),
                name: alias.clone(),
                host,
                port: opt.get("port").and_then(|p| p.parse().ok()).unwrap_or(22),
                username: opt.get("user").map_or(default_user, |u| u).to_string(),
                auth_type: if key.is_some() { AuthType::Key } else { AuthType::Agent },
                key_path: key.map(|k| k.to_string()),
                group_id: None,
                favorite: false,
                jump_id: None,
                keepalive_secs: opt.get("serveraliveinterval").and_then(|v| v.parse().ok()),
                timeout_secs: opt.get("connecttimeout").and_then(|v| v.parse().ok()),
                auto_reconnect: false,
                notes: String::new(),
                last_connected_at: None,
            },
            alias,
            jump,
        });
    }
    ImportResult { hosts, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_defaults_wildcards_jumps_and_includes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("conf.d")).unwrap();
        std::fs::write(dir.path().join("conf.d/a.conf"), "Host inc\n  HostName 10.0.0.9\n").unwrap();
        let r = parse(
            "Include conf.d/*.conf\n# c\nHost web web2\n  HostName=web.example.com\n  Port 2222\n  IdentityFile \"~/.ssh/id web\"\n\
             Host db\n  ProxyJump admin@web:2222\n  User postgres\nMatch user x\n  Port 9\nHost *\n  User deploy\n  Port 22\n",
            dir.path(),
            "me",
        );
        let get = |a: &str| r.hosts.iter().find(|h| h.alias == a).unwrap();
        assert_eq!(r.hosts.len(), 4);
        assert_eq!(get("web").connection.port, 2222);
        assert_eq!(get("web").connection.username, "deploy");
        assert_eq!(get("web").connection.key_path.as_deref(), Some("~/.ssh/id web"));
        assert_eq!(get("db").jump.as_deref(), Some("web"));
        assert_eq!(get("db").connection.username, "postgres");
        assert_eq!(get("inc").connection.host, "10.0.0.9");
        assert_eq!(r.warnings.len(), 1);
    }
}
