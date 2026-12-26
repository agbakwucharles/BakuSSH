//! Host key verification. BakuSSH writes to its own OpenSSH-format file and also reads
//! `~/.ssh/known_hosts`, which it never modifies.

use crate::error::{AppError, ErrorKind, Result};
use russh::keys::{HashAlg, PublicKey, known_hosts::known_host_keys_path, parse_public_key_base64};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Trusted,
    /// Nothing recorded. `other_types` lists key types already trusted for this host.
    Unknown {
        other_types: Vec<String>,
    },
    Changed {
        file: String,
        expected: String,
    },
    Revoked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHost {
    pub host: String,
    pub key_type: String,
    pub fingerprint: String,
}

pub struct KnownHosts {
    app_file: PathBuf,
    user_file: Option<PathBuf>,
    write_lock: Mutex<()>,
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

fn host_label(host: &str, port: u16) -> String {
    if port == 22 { host.to_string() } else { format!("[{host}]:{port}") }
}

fn is_revoked(path: &Path, key: &PublicKey) -> bool {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.starts_with("@revoked"))
        // A revoked key is refused for every host, which is stricter than OpenSSH.
        .filter_map(|l| parse_public_key_base64(l.split_whitespace().nth(3)?).ok())
        .any(|k| k.key_data() == key.key_data())
}

impl KnownHosts {
    pub fn new(app_file: PathBuf, user_file: Option<PathBuf>) -> Self {
        Self { app_file, user_file, write_lock: Mutex::new(()) }
    }

    pub fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<Verdict> {
        let files: Vec<&PathBuf> = std::iter::once(&self.app_file).chain(self.user_file.as_ref()).collect();
        if files.iter().any(|f| is_revoked(f, key)) {
            return Ok(Verdict::Revoked);
        }
        let mut trusted = false;
        let mut changed = None;
        let mut other_types = Vec::new();
        for file in files {
            // An unreadable record fails closed instead of being treated as "unknown host".
            let recorded = known_host_keys_path(host, port, file).map_err(|e| {
                AppError::new(ErrorKind::HostKey, format!("Could not read host keys from {}: {e}", file.display()))
            })?;
            for (_, known) in recorded {
                if known.key_data() == key.key_data() {
                    trusted = true;
                } else if known.algorithm() == key.algorithm() {
                    changed =
                        Some(Verdict::Changed { file: file.display().to_string(), expected: fingerprint(&known) });
                } else {
                    other_types.push(known.algorithm().to_string());
                }
            }
        }
        Ok(match (trusted, changed) {
            // Several keys of one type may be listed; a match with any of them is trust.
            (true, _) => Verdict::Trusted,
            (false, Some(c)) => c,
            (false, None) => Verdict::Unknown { other_types },
        })
    }

    pub fn trust(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(dir) = self.app_file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let line = key.to_openssh().map_err(|e| AppError::new(ErrorKind::HostKey, e.to_string()))?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.app_file)?;
        writeln!(f, "{} {}", host_label(host, port), line)?;
        f.sync_all()?;
        Ok(())
    }

    pub fn list(&self) -> Vec<KnownHost> {
        std::fs::read_to_string(&self.app_file)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                let (host, key_type, key) = (p.next()?, p.next()?, p.next()?);
                Some(KnownHost {
                    host: host.into(),
                    key_type: key_type.into(),
                    fingerprint: fingerprint(&parse_public_key_base64(key).ok()?),
                })
            })
            .collect()
    }

    /// Forget a host by its label as returned by `list`.
    pub fn remove(&self, label: &str) -> Result<()> {
        let _guard = self.write_lock.lock().unwrap_or_else(|p| p.into_inner());
        let kept: String = std::fs::read_to_string(&self.app_file)?
            .lines()
            .filter(|l| l.split_whitespace().next() != Some(label))
            .map(|l| format!("{l}\n"))
            .collect();
        let tmp = self.app_file.with_extension("tmp");
        std::fs::write(&tmp, kept)?;
        std::fs::rename(tmp, &self.app_file)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
    const B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA6rWI3G1sz07DnfFlrouTcysQlj2P+jpNSOEWD9OJ3X";

    #[test]
    fn unknown_trusted_changed_removed() {
        let dir = tempfile::tempdir().unwrap();
        let kh = KnownHosts::new(dir.path().join("kh"), None);
        let (a, b) = (parse_public_key_base64(A).unwrap(), parse_public_key_base64(B).unwrap());
        assert!(matches!(kh.check("h", 2222, &a).unwrap(), Verdict::Unknown { .. }));
        kh.trust("h", 2222, &a).unwrap();
        assert_eq!(kh.check("h", 2222, &a).unwrap(), Verdict::Trusted);
        assert!(matches!(kh.check("h", 22, &a).unwrap(), Verdict::Unknown { .. }));
        assert!(matches!(kh.check("h", 2222, &b).unwrap(), Verdict::Changed { .. }));
        assert_eq!(kh.list()[0].host, "[h]:2222");
        kh.remove("[h]:2222").unwrap();
        assert!(matches!(kh.check("h", 2222, &b).unwrap(), Verdict::Unknown { .. }));
    }

    #[test]
    fn user_file_is_honoured_and_revocations_win() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        std::fs::write(&user, format!("h ssh-ed25519 {A}\n@revoked * ssh-ed25519 {B}\n")).unwrap();
        let kh = KnownHosts::new(dir.path().join("kh"), Some(user));
        let (a, b) = (parse_public_key_base64(A).unwrap(), parse_public_key_base64(B).unwrap());
        assert_eq!(kh.check("h", 22, &a).unwrap(), Verdict::Trusted);
        assert_eq!(kh.check("other", 22, &b).unwrap(), Verdict::Revoked);
    }
}
