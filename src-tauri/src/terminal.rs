//! Interactive terminals: SSH shells on a PTY channel and local shells on a native PTY.

use crate::{
    error::{AppError, Result},
    models::new_id,
    ssh::{SessionManager, session::Core},
};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use russh::ChannelMsg;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{Read, Write},
    sync::{Arc, Mutex},
};
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

/// Output the UI has not drawn yet. Past this, reading pauses and flow control reaches the server.
const CREDIT: usize = 2 * 1024 * 1024;
const TERM: &str = "xterm-256color";

/// Receives raw output. Returns false when the UI is gone.
pub type OutputFn = Arc<dyn Fn(Vec<u8>) -> bool + Send + Sync>;

enum Input {
    Data(Vec<u8>),
    Resize(u16, u16),
}

struct Terminal {
    session: Option<String>,
    input: mpsc::Sender<Input>,
    credit: Arc<Semaphore>,
    cancel: CancellationToken,
}

pub struct TerminalManager {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    terminals: Mutex<HashMap<String, Terminal>>,
}

fn size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(2, 1000), rows.clamp(1, 500))
}

impl TerminalManager {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Arc<Self> {
        Arc::new(Self { core, sessions, terminals: Mutex::default() })
    }

    fn register(&self, session: Option<String>) -> (String, mpsc::Receiver<Input>, Arc<Semaphore>, CancellationToken) {
        let id = new_id();
        let (input, rx) = mpsc::channel(256);
        let credit = Arc::new(Semaphore::new(CREDIT));
        let cancel = CancellationToken::new();
        self.terminals
            .lock()
            .unwrap()
            .insert(id.clone(), Terminal { session, input, credit: credit.clone(), cancel: cancel.clone() });
        (id, rx, credit, cancel)
    }

    fn finish(&self, id: &str, code: Option<u32>, reason: &str) {
        self.terminals.lock().unwrap().remove(id);
        self.core.emit("terminal-exit", json!({ "id": id, "code": code, "reason": reason }));
    }

    pub async fn open_remote(
        self: &Arc<Self>,
        session_id: &str,
        cols: u16,
        rows: u16,
        output: OutputFn,
    ) -> Result<String> {
        let session = self.sessions.get(session_id)?;
        let (cols, rows) = size(cols, rows);
        let mut channel = session.open_channel().await?;
        channel.request_pty(false, TERM, cols.into(), rows.into(), 0, 0, &[]).await?;
        channel.request_shell(true).await?;
        let (id, mut rx, credit, cancel) = self.register(Some(session_id.into()));
        let hold = session.hold();
        let closed = session.closed();
        let (me, tid) = (self.clone(), id.clone());
        tokio::spawn(async move {
            let _hold = hold;
            let mut code = None;
            let mut reason = "The shell ended";
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => { reason = "Closed"; break; }
                    _ = closed.cancelled() => { reason = "The connection was lost"; break; }
                    input = rx.recv() => match input {
                        Some(Input::Data(d)) => {
                            session.touch();
                            if channel.data_bytes(d).await.is_err() { reason = "The connection was lost"; break; }
                        }
                        Some(Input::Resize(c, r)) => { let _ = channel.window_change(c.into(), r.into(), 0, 0).await; }
                        None => break,
                    },
                    // Reading waits for credit; unread data stays within the SSH channel window.
                    msg = async {
                        if credit.available_permits() == 0 {
                            drop(credit.acquire().await);
                        }
                        channel.wait().await
                    } => match msg {
                        Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                            credit.forget_permits(data.len().min(CREDIT));
                            if !output(data.to_vec()) { reason = "Closed"; break; }
                        }
                        Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                        Some(ChannelMsg::Failure) => { reason = "The server refused to start a shell"; break; }
                        Some(ChannelMsg::Close) | None => {
                            if session.handle().is_err() { reason = "The connection was lost"; }
                            break;
                        }
                        Some(_) => {}
                    },
                }
            }
            let _ = channel.close().await;
            me.finish(&tid, code, reason);
        });
        Ok(id)
    }

    pub fn open_local(self: &Arc<Self>, cols: u16, rows: u16, output: OutputFn) -> Result<String> {
        let (cols, rows) = size(cols, rows);
        let fail = |e: String| AppError::internal(format!("Could not start a local shell: {e}"));
        let pair = native_pty_system()
            .openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })
            .map_err(|e| fail(e.to_string()))?;
        let configured = self.core.db.settings().default_shell;
        let mut cmd = if configured.trim().is_empty() {
            CommandBuilder::new_default_prog()
        } else {
            CommandBuilder::new(configured.trim())
        };
        cmd.env("TERM", TERM);
        cmd.env("COLORTERM", "truecolor");
        // Apps launched from a desktop icon may lack a locale, which breaks UTF-8 in shells.
        if cfg!(unix) && std::env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        if let Some(home) = std::env::home_dir() {
            cmd.cwd(home);
        }
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| fail(e.to_string()))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(|e| fail(e.to_string()))?;
        let mut writer = pair.master.take_writer().map_err(|e| fail(e.to_string()))?;
        let master = pair.master;
        let mut killer = child.clone_killer();
        let (id, mut rx, credit, cancel) = self.register(None);
        let rt = tokio::runtime::Handle::current();

        std::thread::spawn({
            let cancel = cancel.clone();
            move || {
                let mut buf = vec![0u8; 32 * 1024];
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 || cancel.is_cancelled() {
                        break;
                    }
                    let granted = rt.block_on(async {
                        tokio::select! {
                            p = credit.acquire_many(n as u32) => p.map(|p| p.forget()).is_ok(),
                            _ = cancel.cancelled() => false,
                        }
                    });
                    if !granted || !output(buf[..n].to_vec()) {
                        break;
                    }
                }
            }
        });
        // Writes to a PTY can block when the program is not reading, so they get a thread too.
        std::thread::spawn(move || {
            while let Some(msg) = rx.blocking_recv() {
                match msg {
                    Input::Data(d) => {
                        if writer.write_all(&d).and_then(|_| writer.flush()).is_err() {
                            break;
                        }
                    }
                    Input::Resize(cols, rows) => {
                        let _ = master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
                    }
                }
            }
        });
        let (me, tid) = (self.clone(), id.clone());
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code());
            me.finish(&tid, code, "The shell ended");
        });
        tokio::spawn(async move {
            cancel.cancelled().await;
            let _ = killer.kill();
        });
        Ok(id)
    }

    pub async fn write(&self, id: &str, data: Vec<u8>) -> Result<()> {
        self.send(id, Input::Data(data)).await
    }
    pub async fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let (c, r) = size(cols, rows);
        self.send(id, Input::Resize(c, r)).await
    }
    async fn send(&self, id: &str, msg: Input) -> Result<()> {
        let tx = self
            .terminals
            .lock()
            .unwrap()
            .get(id)
            .map(|t| t.input.clone())
            .ok_or_else(|| AppError::not_found("This terminal has ended"))?;
        tx.send(msg).await.map_err(|_| AppError::not_found("This terminal has ended"))
    }

    /// The UI has drawn `n` bytes, so more may be sent.
    pub fn ack(&self, id: &str, n: usize) {
        if let Some(t) = self.terminals.lock().unwrap().get(id) {
            let room = CREDIT.saturating_sub(t.credit.available_permits());
            t.credit.add_permits(n.min(room));
        }
    }

    pub fn close(&self, id: &str) {
        if let Some(t) = self.terminals.lock().unwrap().get(id) {
            t.cancel.cancel();
        }
    }
    pub fn close_all(&self) {
        for t in self.terminals.lock().unwrap().values() {
            t.cancel.cancel();
        }
    }
    pub fn count_for(&self, session_id: &str) -> usize {
        self.terminals.lock().unwrap().values().filter(|t| t.session.as_deref() == Some(session_id)).count()
    }
}
