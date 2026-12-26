//! Live log streams with bounded buffers and real backpressure while paused.

use crate::{
    containers::{Engine, validate_ref},
    error::{AppError, ErrorKind, Result},
    models::new_id,
    pm2::pm2,
    services::validate_unit,
    ssh::{Cmd, SessionManager, auth::ask_sudo, session::Core},
};
use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const MAX_LINE: usize = 16 * 1024;
const MAX_BATCH: usize = 1000;

/// Runs "$@" and ends it when our side of the channel closes. Without this a quiet `tail -F`
/// would stay behind on the server.
const FOLLOW: &str = r#"exec 3<&0; "$@" 3<&- & p=$!; { cat <&3; kill $p; } >/dev/null 2>&1 & k=$!; wait $p; s=$?; kill $k 2>/dev/null; exit $s"#;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Journal { unit: Option<String>, priority: Option<u8> },
    File { path: String },
    Container { engine: Engine, id: String },
    Pm2 { id: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    /// Milliseconds since the epoch, when the source provides it.
    pub ts: Option<i64>,
    /// error | warning | info | debug, or none when unknown.
    pub level: Option<&'static str>,
    pub source: Option<String>,
    pub text: String,
}

fn follow() -> Cmd {
    Cmd::script(FOLLOW)
}

pub fn command(source: &Source, lines: u32) -> Result<Cmd> {
    let n = lines.min(10_000).to_string();
    Ok(match source {
        Source::Journal { unit, priority } => {
            let mut c = follow()
                .lit("journalctl")
                .lit("--follow")
                .lit("--no-pager")
                .lit("--output=json")
                .lit("--output-fields=MESSAGE,PRIORITY,SYSLOG_IDENTIFIER,_SYSTEMD_UNIT")
                .lit("-n")
                .arg(&n)?;
            if let Some(p) = priority {
                c = c.lit("-p").arg(&(*p).min(7).to_string())?;
            }
            if let Some(u) = unit.as_ref().filter(|u| !u.is_empty()) {
                validate_unit(u)?;
                c = c.lit("-u").arg(u)?;
            }
            c
        }
        Source::File { path } => {
            if !path.starts_with('/') {
                return Err(AppError::validation("Enter the full path of the log file"));
            }
            follow().lit("tail").lit("-n").arg(&n)?.lit("-F").lit("--").arg(path)?
        }
        Source::Container { engine, id } => {
            validate_ref(id)?;
            let name = if *engine == Engine::Docker { "docker" } else { "podman" };
            follow().lit(name).lit("logs").lit("--follow").lit("--timestamps").lit("--tail").arg(&n)?.arg(id)?
        }
        Source::Pm2 { id } => {
            // The resolver script replaces itself with PM2, so both scripts nest cleanly.
            let inner = pm2().lit("logs").arg(&id.to_string())?.lit("--raw").lit("--lines").arg(&n)?;
            follow().lit("sh").lit("-c").arg(inner.as_str())?
        }
    })
}

/// Best effort: the first severity word near the start of a line.
fn guess_level(text: &str) -> Option<&'static str> {
    let head: String = text.chars().take(160).collect::<String>().to_ascii_lowercase();
    head.split(|c: char| !c.is_ascii_alphabetic()).find_map(|w| match w {
        "error" | "err" | "fatal" | "critical" | "crit" | "panic" | "emerg" | "alert" => Some("error"),
        "warn" | "warning" => Some("warning"),
        "info" | "notice" => Some("info"),
        "debug" | "trace" => Some("debug"),
        _ => None,
    })
}

pub fn parse_line(source: &Source, raw: &str) -> Line {
    let plain = |text: &str| Line { ts: None, level: guess_level(text), source: None, text: text.into() };
    match source {
        Source::Journal { .. } => {
            let Ok(v) = serde_json::from_str::<Value>(raw) else { return plain(raw) };
            let text = match &v["MESSAGE"] {
                Value::String(s) => s.clone(),
                // journald sends non-UTF-8 messages as byte arrays.
                Value::Array(a) => {
                    let bytes: Vec<u8> = a.iter().filter_map(|b| b.as_u64()).map(|b| b as u8).collect();
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                _ => String::new(),
            };
            let level = v["PRIORITY"].as_str().and_then(|p| p.parse::<u8>().ok()).map(|p| match p {
                0..=3 => "error",
                4 => "warning",
                5 | 6 => "info",
                _ => "debug",
            });
            Line {
                ts: v["__REALTIME_TIMESTAMP"].as_str().and_then(|t| t.parse::<i64>().ok()).map(|t| t / 1000),
                level,
                source: v["SYSLOG_IDENTIFIER"].as_str().or(v["_SYSTEMD_UNIT"].as_str()).map(Into::into),
                text,
            }
        }
        _ => plain(raw),
    }
}

/// Splits bytes into lines and caps the length of each one.
#[derive(Default)]
struct Splitter {
    buf: Vec<u8>,
    skipping: bool,
}

impl Splitter {
    fn push(&mut self, data: &[u8], mut emit: impl FnMut(&str)) {
        for part in data.split_inclusive(|b| *b == b'\n') {
            let ends = part.ends_with(b"\n");
            if !self.skipping {
                let room = MAX_LINE.saturating_sub(self.buf.len());
                self.buf.extend_from_slice(&part[..part.len().min(room)]);
                if part.len() > room {
                    self.buf.extend_from_slice(" … [line truncated]".as_bytes());
                    self.skipping = true;
                }
            }
            if ends {
                emit(String::from_utf8_lossy(&self.buf).trim_end_matches(['\n', '\r']));
                self.buf.clear();
                self.skipping = false;
            }
        }
    }
}

struct Stream {
    paused: watch::Sender<bool>,
    cancel: CancellationToken,
}

pub struct LogManager {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    streams: Mutex<HashMap<String, Stream>>,
}

impl LogManager {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Arc<Self> {
        Arc::new(Self { core, sessions, streams: Mutex::default() })
    }

    pub async fn start(
        self: &Arc<Self>,
        session_id: &str,
        source: Source,
        lines: u32,
        elevate: bool,
    ) -> Result<String> {
        let session = self.sessions.get(session_id)?;
        let mut cmd = command(&source, lines)?;
        let mut password = None;
        if elevate {
            let free = session.exec(&Cmd::new("true").sudo(false)).await?.ok();
            if !free {
                password = Some(ask_sudo(&self.core, &session.profile, "read this log").await?);
            }
            cmd = cmd.sudo(password.is_some());
        }
        let mut channel = session.open_channel().await?;
        channel.exec(true, cmd.as_str()).await?;
        if let Some(p) = password {
            let line = zeroize::Zeroizing::new(format!("{}\n", p.as_str()));
            channel.data_bytes(line.as_bytes().to_vec()).await?;
        }
        let id = new_id();
        let (paused, mut pause_rx) = watch::channel(false);
        let cancel = CancellationToken::new();
        self.streams.lock().unwrap().insert(id.clone(), Stream { paused, cancel: cancel.clone() });
        let (me, sid, hold) = (self.clone(), id.clone(), session.hold());
        tokio::spawn(async move {
            let _hold = hold;
            let (mut out, mut err) = (Splitter::default(), Splitter::default());
            let mut batch: Vec<Line> = Vec::new();
            let mut tick = tokio::time::interval(Duration::from_millis(120));
            let mut code = None;
            let send = |batch: &mut Vec<Line>| {
                if !batch.is_empty() {
                    me.core.emit("log-lines", json!({ "id": sid, "lines": std::mem::take(batch) }));
                }
            };
            loop {
                // While paused nothing is read, so the server stops sending once its window is full.
                let is_paused = *pause_rx.borrow();
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    r = pause_rx.changed() => if r.is_err() { break },
                    _ = tick.tick() => send(&mut batch),
                    msg = channel.wait(), if !is_paused && batch.len() < MAX_BATCH => match msg {
                        Some(ChannelMsg::Data { data }) => out.push(&data, |l| batch.push(parse_line(&source, l))),
                        Some(ChannelMsg::ExtendedData { data, .. }) => err.push(&data, |l| batch.push(parse_line(&source, l))),
                        Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                        Some(ChannelMsg::Close) | None => break,
                        Some(_) => {}
                    },
                }
            }
            for s in [&mut out, &mut err] {
                s.push(b"\n", |l| {
                    if !l.is_empty() {
                        batch.push(parse_line(&source, l))
                    }
                });
            }
            send(&mut batch);
            let _ = channel.close().await;
            me.streams.lock().unwrap().remove(&sid);
            let lost = session.handle().is_err();
            me.core.emit("log-end", json!({ "id": sid, "code": code, "lost": lost }));
        });
        Ok(id)
    }

    pub fn pause(&self, id: &str, paused: bool) -> Result<()> {
        let streams = self.streams.lock().unwrap();
        let s = streams.get(id).ok_or_else(|| AppError::new(ErrorKind::NotFound, "This log stream has ended"))?;
        s.paused.send_replace(paused);
        Ok(())
    }
    pub fn stop(&self, id: &str) {
        if let Some(s) = self.streams.lock().unwrap().get(id) {
            s.cancel.cancel();
        }
    }
    pub fn stop_all(&self) {
        for s in self.streams.lock().unwrap().values() {
            s.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_entries() {
        let src = Source::Journal { unit: None, priority: None };
        let l = parse_line(
            &src,
            r#"{"MESSAGE":"boom","PRIORITY":"3","SYSLOG_IDENTIFIER":"nginx","__REALTIME_TIMESTAMP":"1700000000123456"}"#,
        );
        assert_eq!((l.level, l.ts, l.source.as_deref()), (Some("error"), Some(1_700_000_000_123), Some("nginx")));
        assert_eq!(parse_line(&src, r#"{"MESSAGE":[104,105,255]}"#).text, "hi\u{fffd}");
        assert_eq!(parse_line(&src, "-- No entries --").text, "-- No entries --");
    }

    #[test]
    fn levels_use_whole_words() {
        assert_eq!(guess_level("2026 WARN disk"), Some("warning"));
        assert_eq!(guess_level("GET /errors.html 200"), None);
        assert_eq!(guess_level("[ERROR] x"), Some("error"));
    }

    #[test]
    fn long_lines_are_bounded_and_chunks_join() {
        let mut s = Splitter::default();
        let mut got = Vec::new();
        s.push(b"par", |l| got.push(l.to_string()));
        s.push(b"tial\r\nnext\n", |l| got.push(l.to_string()));
        s.push(&vec![b'x'; 100_000], |l| got.push(l.to_string()));
        s.push(b"xx\nafter\n", |l| got.push(l.to_string()));
        assert_eq!((&got[0], &got[1], &got[3]), (&"partial".to_string(), &"next".to_string(), &"after".to_string()));
        assert!(got[2].len() < MAX_LINE + 40);
    }

    #[test]
    fn sources_are_validated() {
        let bad = |s: Source| command(&s, 10).is_err();
        assert!(bad(Source::File { path: "relative".into() }));
        assert!(bad(Source::File { path: "/a\nb".into() }));
        assert!(bad(Source::Journal { unit: Some("--root=/x".into()), priority: None }));
        assert!(bad(Source::Container { engine: Engine::Docker, id: "-x".into() }));
    }
}
