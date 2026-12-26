//! File logger with credential redaction and single-file rotation.

use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEYS: &[&str] = &["password", "passwd", "passphrase", "secret", "token", "authorization", "api_key", "apikey"];

/// Mask values that follow a sensitive key, and drop anything that looks like key material.
pub fn redact(input: &str) -> String {
    if input.contains("PRIVATE KEY") {
        return "[redacted private key material]".into();
    }
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    'scan: while pos < input.len() {
        for key in KEYS {
            if !lower[pos..].starts_with(key) {
                continue;
            }
            let mut i = pos + key.len();
            while i < bytes.len() && matches!(bytes[i], b'"' | b'\'' | b' ') {
                i += 1;
            }
            if i >= bytes.len() || !matches!(bytes[i], b'=' | b':') {
                continue;
            }
            i += 1;
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            out.push_str(&input[pos..i]);
            out.push_str("[redacted]");
            // An authorization value spans words ("Bearer abc"), so drop the rest of the line.
            if *key == "authorization" {
                return out;
            }
            if i < bytes.len() && matches!(bytes[i], b'"' | b'\'') {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                i = (i + 1).min(bytes.len());
            } else {
                while i < bytes.len() && !matches!(bytes[i], b' ' | b',' | b'}' | b'&' | b'\n') {
                    i += 1;
                }
            }
            pos = i;
            continue 'scan;
        }
        let ch = input[pos..].chars().next().unwrap_or_default();
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

struct FileLogger {
    path: PathBuf,
    file: Mutex<Option<File>>,
}

fn open(path: &Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

impl log::Log for FileLogger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        // Protocol crates log packet contents at debug, so only their warnings are kept.
        m.target().starts_with("bakussh") || m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!(
            "{} {:5} {} {}\n",
            crate::models::now(),
            r.level(),
            r.target(),
            redact(&r.args().to_string()).replace('\n', "\\n")
        );
        let mut guard = self.file.lock().unwrap_or_else(|p| p.into_inner());
        if guard.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > MAX_LOG_BYTES) {
            *guard = None;
            let _ = std::fs::rename(&self.path, self.path.with_extension("log.1"));
            *guard = open(&self.path);
        }
        if let Some(f) = guard.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
    fn flush(&self) {}
}

pub fn init(dir: &Path, level: &str) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("bakussh.log");
    let logger = FileLogger { file: Mutex::new(open(&path)), path };
    let _ = log::set_boxed_logger(Box::new(logger));
    set_level(level);
}

pub fn set_level(level: &str) {
    log::set_max_level(level.parse().unwrap_or(log::LevelFilter::Info));
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_values() {
        assert_eq!(redact("password=hunter2 ok"), "password=[redacted] ok");
        assert_eq!(redact(r#"{"token": "a b", "x":1}"#), r#"{"token": [redacted], "x":1}"#);
        assert!(!redact("Authorization: Bearer abc").contains("abc"));
        assert!(!redact("-----BEGIN OPENSSH PRIVATE KEY-----\nzzz").contains("zzz"));
        assert_eq!(redact("héllo password rejected"), "héllo password rejected");
    }
}
