//! Connection lifecycle: one supervised SSH connection per profile, shared by every feature.

use super::{
    auth::{SecretCache, authenticate, expand_home},
    known_hosts::{KnownHosts, Verdict, fingerprint},
};
use crate::{
    db::Db,
    error::{AppError, ErrorKind, Result},
    events::{EventSink, HostKeyDecision, HostKeyPrompt, Prompter},
    models::{Connection, now},
    secrets::SecretStore,
};
use russh::{
    Channel, ChannelOpenFailure, Disconnect,
    client::{self, ChannelOpenHandle, Handle, Msg},
    keys::PublicKeyOrCertificate,
};
use russh_sftp::client::SftpSession;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpStream, sync::watch, time::timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

pub type SshHandle = Handle<ClientHandler>;

/// Shared services every feature needs.
pub struct Core {
    pub db: Db,
    pub secrets: Arc<dyn SecretStore>,
    pub known_hosts: KnownHosts,
    pub prompter: Arc<dyn Prompter>,
    pub sink: Arc<dyn EventSink>,
}

impl Core {
    pub fn emit(&self, event: &str, payload: impl Serialize) {
        self.sink.emit(event, serde_json::to_value(payload).unwrap_or_default());
    }
    pub fn notice(&self, level: &str, message: &str) {
        self.emit("notice", json!({ "level": level, "message": message }));
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SessionState {
    Connecting,
    Connected,
    Reconnecting { attempt: u32, error: String },
    Disconnected,
    Failed { error: AppErrorView },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppErrorView {
    pub kind: ErrorKind,
    pub message: String,
}

impl From<AppError> for AppErrorView {
    fn from(e: AppError) -> Self {
        Self { kind: e.kind, message: e.message }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub saved: bool,
    pub state: SessionState,
    pub latency_ms: Option<i64>,
}

/// Listening port on the server -> local target.
pub type RemoteForwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

pub struct ClientHandler {
    host: String,
    port: u16,
    core: Arc<Core>,
    prompting: Arc<AtomicBool>,
    rejection: Arc<Mutex<Option<AppError>>>,
    forwards: RemoteForwards,
    /// Dropped with the connection task, however it ends.
    _closed: DropGuard,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, russh::Error> {
        let key = key.public_key();
        let fp = fingerprint(&key);
        let key_type = key.algorithm().to_string();
        let refuse = |m: String| {
            *self.rejection.lock().unwrap() = Some(AppError::new(ErrorKind::HostKey, m));
            Ok(false)
        };
        match self.core.known_hosts.check(&self.host, self.port, &key) {
            Err(e) => refuse(e.message),
            Ok(Verdict::Trusted) => {
                let _ = self.core.db.touch_known_host(&self.host, self.port, &key_type, &fp);
                Ok(true)
            }
            Ok(Verdict::Revoked) => refuse("This host key is marked as revoked. Connection refused.".into()),
            Ok(Verdict::Changed { file, expected }) => refuse(format!(
                "The host key for {}:{} has CHANGED. Someone may be intercepting this connection, or the server was reinstalled.\n\
                 Expected {expected}\nReceived {fp}\n\
                 If you are sure this is right, remove the old key from {file} and connect again.",
                self.host, self.port
            )),
            Ok(Verdict::Unknown { other_types }) => {
                self.prompting.store(true, Ordering::SeqCst);
                let decision = self
                    .core
                    .prompter
                    .host_key(HostKeyPrompt {
                        host: self.host.clone(),
                        port: self.port,
                        key_type: key_type.clone(),
                        fingerprint: fp.clone(),
                        other_types,
                    })
                    .await;
                self.prompting.store(false, Ordering::SeqCst);
                match decision {
                    HostKeyDecision::Reject => refuse("The host key was not accepted".into()),
                    HostKeyDecision::Once => Ok(true),
                    HostKeyDecision::Always => {
                        if let Err(e) = self.core.known_hosts.trust(&self.host, self.port, &key) {
                            return refuse(format!("The host key could not be saved: {e}"));
                        }
                        let _ = self.core.db.touch_known_host(&self.host, self.port, &key_type, &fp);
                        Ok(true)
                    }
                }
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), russh::Error> {
        // Only ports this app asked for are connected to anything.
        let target = self.forwards.lock().unwrap().get(&connected_port).cloned();
        let Some((host, port)) = target else {
            reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        tokio::spawn(async move {
            match timeout(Duration::from_secs(10), TcpStream::connect((host.as_str(), port))).await {
                Ok(Ok(mut local)) => {
                    reply.accept().await;
                    let mut remote = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut local, &mut remote).await;
                }
                _ => reply.reject(ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }
}

struct Live {
    handle: Arc<SshHandle>,
    /// Jump hops must outlive the final hop.
    _jumps: Vec<Arc<SshHandle>>,
    closed: CancellationToken,
}

pub struct Session {
    pub id: String,
    pub profile: Connection,
    pub saved: bool,
    pub core: Arc<Core>,
    pub forwards: RemoteForwards,
    pub cancel: CancellationToken,
    pub exec_slots: tokio::sync::Semaphore,
    state: watch::Sender<SessionState>,
    live: RwLock<Option<Live>>,
    secrets: SecretCache,
    sftp: tokio::sync::Mutex<Option<Arc<SftpSession>>>,
    transfer_sftp: tokio::sync::Mutex<Option<Arc<SftpSession>>>,
    last_activity: AtomicI64,
    in_use: AtomicUsize,
    latency: AtomicI64,
}

/// Marks a session as busy (terminal, transfer, tunnel, log stream) so it is not timed out.
pub struct InUse(Arc<Session>);

impl Drop for InUse {
    fn drop(&mut self) {
        self.0.in_use.fetch_sub(1, Ordering::SeqCst);
        self.0.touch();
    }
}

impl Session {
    pub fn info(&self) -> SessionInfo {
        let latency = self.latency.load(Ordering::Relaxed);
        SessionInfo {
            id: self.id.clone(),
            name: self.profile.name.clone(),
            host: self.profile.host.clone(),
            port: self.profile.port,
            username: self.profile.username.clone(),
            saved: self.saved,
            state: self.state.borrow().clone(),
            latency_ms: (latency >= 0).then_some(latency),
        }
    }
    pub fn state(&self) -> SessionState {
        self.state.borrow().clone()
    }
    pub fn watch(&self) -> watch::Receiver<SessionState> {
        self.state.subscribe()
    }
    pub fn touch(&self) {
        self.last_activity.store(now(), Ordering::Relaxed);
    }
    pub fn hold(self: &Arc<Self>) -> InUse {
        self.in_use.fetch_add(1, Ordering::SeqCst);
        InUse(self.clone())
    }

    pub fn handle(&self) -> Result<Arc<SshHandle>> {
        self.live
            .read()
            .unwrap()
            .as_ref()
            .filter(|l| !l.closed.is_cancelled())
            .map(|l| l.handle.clone())
            .ok_or_else(|| AppError::network("This server is not connected"))
    }

    /// Fires when the current connection ends.
    pub fn closed(&self) -> CancellationToken {
        self.live.read().unwrap().as_ref().map_or_else(
            || {
                let t = CancellationToken::new();
                t.cancel();
                t
            },
            |l| l.closed.clone(),
        )
    }

    pub async fn open_channel(&self) -> Result<Channel<Msg>> {
        timeout(Duration::from_secs(20), self.handle()?.channel_open_session())
            .await
            .map_err(|_| AppError::new(ErrorKind::Timeout, "The server did not open a channel in time"))?
            .map_err(|e| match e {
                russh::Error::ChannelOpenFailure(_) => AppError::remote(
                    "The server refused another channel. Close a terminal or log stream, or raise MaxSessions in sshd_config.",
                ),
                e => e.into(),
            })
    }

    async fn open_sftp(&self) -> Result<Arc<SftpSession>> {
        let channel = self.open_channel().await?;
        channel.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| AppError::new(ErrorKind::Unsupported, format!("SFTP is not available on this server: {e}")))?;
        sftp.set_timeout(60);
        Ok(Arc::new(sftp))
    }

    /// The SFTP channel used for browsing.
    pub async fn sftp(&self) -> Result<Arc<SftpSession>> {
        let mut slot = self.sftp.lock().await;
        if slot.is_none() {
            *slot = Some(self.open_sftp().await?);
        }
        self.touch();
        Ok(slot.clone().unwrap())
    }

    /// A second channel shared by all transfers, so browsing stays quick and the connection does
    /// not run into the server's session limit.
    pub async fn transfer_sftp(&self) -> Result<Arc<SftpSession>> {
        let mut slot = self.transfer_sftp.lock().await;
        if slot.is_none() {
            *slot = Some(self.open_sftp().await?);
        }
        self.touch();
        Ok(slot.clone().unwrap())
    }

    pub async fn reset_sftp(&self) {
        *self.sftp.lock().await = None;
        *self.transfer_sftp.lock().await = None;
    }

    fn set_state(&self, state: SessionState) {
        self.state.send_replace(state);
        self.core.emit("session-state", self.info());
    }

    pub async fn wait_ready(&self) -> Result<()> {
        let mut rx = self.watch();
        loop {
            match rx.borrow_and_update().clone() {
                SessionState::Connected => return Ok(()),
                SessionState::Failed { error } => return Err(AppError::new(error.kind, error.message)),
                SessionState::Disconnected => return Err(AppError::cancelled()),
                _ => {}
            }
            rx.changed().await.map_err(|_| AppError::cancelled())?;
        }
    }

    /// Profiles from the first jump host to the target.
    fn chain(&self) -> Result<Vec<Connection>> {
        let mut chain = vec![self.profile.clone()];
        while let Some(id) = chain.last().and_then(|c| c.jump_id.clone()) {
            if chain.len() > 8 {
                return Err(AppError::validation("The jump host chain is too long"));
            }
            chain.push(self.core.db.connection(&id)?);
        }
        chain.reverse();
        Ok(chain)
    }

    async fn establish(&self) -> Result<Live> {
        let settings = self.core.db.settings();
        let mut hops: Vec<Arc<SshHandle>> = Vec::new();
        let mut closed = CancellationToken::new();
        for conn in self.chain()? {
            let limit = Duration::from_secs(conn.timeout_secs.unwrap_or(settings.connect_timeout_secs).max(1).into());
            let keepalive = conn.keepalive_secs.unwrap_or(settings.keepalive_secs);
            let mut config = client::Config::default();
            config.keepalive_interval = (keepalive > 0).then(|| Duration::from_secs(keepalive.into()));
            config.nodelay = true;
            let config = Arc::new(config);
            closed = CancellationToken::new();
            let prompting = Arc::new(AtomicBool::new(false));
            let rejection = Arc::new(Mutex::new(None));
            let handler = ClientHandler {
                host: conn.host.clone(),
                port: conn.port,
                core: self.core.clone(),
                prompting: prompting.clone(),
                rejection: rejection.clone(),
                forwards: self.forwards.clone(),
                _closed: closed.clone().drop_guard(),
            };
            let place = format!("{}:{}", conn.host, conn.port);
            let connect = async {
                match hops.last() {
                    None => {
                        let tcp = TcpStream::connect((conn.host.as_str(), conn.port))
                            .await
                            .map_err(|e| AppError::network(format!("Could not reach {place}: {e}")))?;
                        let _ = tcp.set_nodelay(true);
                        client::connect_stream(config, tcp, handler).await.map_err(AppError::from)
                    }
                    Some(jump) => {
                        let ch = jump
                            .channel_open_direct_tcpip(conn.host.clone(), conn.port.into(), "127.0.0.1", 0)
                            .await
                            .map_err(|e| AppError::network(format!("The jump host could not reach {place}: {e}")))?;
                        client::connect_stream(config, ch.into_stream(), handler).await.map_err(AppError::from)
                    }
                }
            };
            // Time spent waiting for the user to check a fingerprint does not count.
            let watchdog = async {
                let mut spent = Duration::ZERO;
                let tick = Duration::from_millis(200);
                while spent < limit {
                    tokio::time::sleep(tick).await;
                    if !prompting.load(Ordering::SeqCst) {
                        spent += tick;
                    }
                }
            };
            let connected = tokio::select! {
                r = connect => r,
                _ = watchdog => Err(AppError::new(ErrorKind::Timeout, format!("Connecting to {place} timed out"))),
            };
            let mut handle = connected.map_err(|e| rejection.lock().unwrap().take().unwrap_or(e))?;
            authenticate(&self.core, &self.secrets, &mut handle, &conn).await?;
            hops.push(Arc::new(handle));
        }
        let handle = hops.pop().ok_or_else(|| AppError::internal("empty connection chain"))?;
        Ok(Live { handle, _jumps: hops, closed })
    }

    async fn teardown(&self) {
        let live = self.live.write().unwrap().take();
        self.reset_sftp().await;
        self.latency.store(-1, Ordering::Relaxed);
        if let Some(l) = live {
            for h in std::iter::once(&l.handle).chain(&l._jumps) {
                let _ = timeout(Duration::from_secs(2), h.disconnect(Disconnect::ByApplication, "", "en")).await;
            }
        }
    }

    /// Returns when the live connection ends. `Some` explains an intentional local stop.
    async fn supervise(&self) -> Option<&'static str> {
        let closed = self.closed();
        let mut tick = tokio::time::interval(Duration::from_secs(15));
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => return Some("Disconnected"),
                _ = closed.cancelled() => return None,
                _ = tick.tick() => {
                    if let Ok(h) = self.handle() {
                        let start = std::time::Instant::now();
                        if let Ok(Ok(())) = timeout(Duration::from_secs(10), h.send_ping()).await {
                            let ms = start.elapsed().as_millis() as i64;
                            self.latency.store(ms, Ordering::Relaxed);
                            self.core.emit("session-latency", json!({ "id": self.id, "latencyMs": ms }));
                        }
                    }
                    let idle = i64::from(self.core.db.settings().idle_timeout_mins) * 60;
                    if idle > 0
                        && self.in_use.load(Ordering::SeqCst) == 0
                        && now() - self.last_activity.load(Ordering::Relaxed) > idle
                    {
                        return Some("Disconnected after being idle");
                    }
                }
            }
        }
    }

    async fn run(self: Arc<Self>) {
        let label = format!("{}@{}:{}", self.profile.username, self.profile.host, self.profile.port);
        let history = |outcome: &str, detail: &str| {
            if let Err(e) = self.core.db.add_history(Some(&self.id), &label, outcome, detail) {
                log::warn!("could not record history: {e}");
            }
        };
        let mut attempt = 0u32;
        loop {
            let result = tokio::select! {
                r = self.establish() => r,
                _ = self.cancel.cancelled() => Err(AppError::cancelled()),
            };
            let error = match result {
                Ok(live) => {
                    *self.live.write().unwrap() = Some(live);
                    attempt = 0;
                    self.touch();
                    log::info!("session {} connected", self.id);
                    history("connected", "");
                    self.set_state(SessionState::Connected);
                    let stopped = self.supervise().await;
                    self.teardown().await;
                    if let Some(why) = stopped {
                        history("disconnected", why);
                        self.secrets.clear();
                        self.set_state(SessionState::Disconnected);
                        return;
                    }
                    history("lost", "The connection was lost");
                    AppError::network("The connection was lost")
                }
                Err(e) if self.cancel.is_cancelled() || e.kind == ErrorKind::Cancelled => {
                    self.secrets.clear();
                    self.set_state(SessionState::Disconnected);
                    return;
                }
                Err(e) => {
                    log::warn!("session {} failed: {:?}", self.id, e.kind);
                    // Only a session that had been working retries, and only for network trouble.
                    let retry = attempt > 0 && matches!(e.kind, ErrorKind::Network | ErrorKind::Timeout);
                    if !retry {
                        history("failed", &e.message);
                        self.secrets.clear();
                        self.set_state(SessionState::Failed { error: e.into() });
                        return;
                    }
                    e
                }
            };
            attempt += 1;
            if !self.profile.auto_reconnect || attempt > self.core.db.settings().reconnect_attempts {
                self.secrets.clear();
                self.set_state(SessionState::Failed { error: error.into() });
                return;
            }
            self.set_state(SessionState::Reconnecting { attempt, error: error.message });
            let delay = Duration::from_secs(1 << attempt.min(5)).min(Duration::from_secs(30));
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = self.cancel.cancelled() => {
                    self.secrets.clear();
                    self.set_state(SessionState::Disconnected);
                    return;
                }
            }
        }
    }
}

pub struct SessionManager {
    core: Arc<Core>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

impl SessionManager {
    pub fn new(core: Arc<Core>) -> Self {
        Self { core, sessions: Mutex::default() }
    }

    /// Start connecting, or return the session already open for this profile.
    pub fn connect(&self, mut profile: Connection) -> Result<Arc<Session>> {
        profile.validate()?;
        let saved = !profile.id.is_empty();
        if !saved {
            profile.id = format!("quick-{}", crate::models::new_id());
        }
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(existing) = sessions.get(&profile.id)
            && !matches!(existing.state(), SessionState::Disconnected | SessionState::Failed { .. })
        {
            return Ok(existing.clone());
        }
        let session = Arc::new(Session {
            id: profile.id.clone(),
            profile,
            saved,
            core: self.core.clone(),
            forwards: Default::default(),
            cancel: CancellationToken::new(),
            exec_slots: tokio::sync::Semaphore::new(3),
            state: watch::Sender::new(SessionState::Connecting),
            live: RwLock::new(None),
            secrets: SecretCache::default(),
            sftp: Default::default(),
            transfer_sftp: Default::default(),
            last_activity: AtomicI64::new(now()),
            in_use: AtomicUsize::new(0),
            latency: AtomicI64::new(-1),
        });
        sessions.insert(session.id.clone(), session.clone());
        drop(sessions);
        self.core.emit("session-state", session.info());
        tokio::spawn(session.clone().run());
        Ok(session)
    }

    pub fn get(&self, id: &str) -> Result<Arc<Session>> {
        self.sessions
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::not_found("This server is not connected"))
    }
    pub fn list(&self) -> Vec<SessionInfo> {
        self.sessions.lock().unwrap().values().map(|s| s.info()).collect()
    }
    pub fn disconnect(&self, id: &str) {
        if let Ok(s) = self.get(id) {
            s.cancel.cancel();
        }
    }
    /// Retry a failed session with the same profile, including unsaved quick connections.
    pub fn reconnect(&self, id: &str) -> Result<Arc<Session>> {
        let old = self.get(id)?;
        let profile = self.core.db.connection(id).unwrap_or_else(|_| old.profile.clone());
        self.connect(profile)
    }
    pub fn forget(&self, id: &str) {
        self.disconnect(id);
        self.sessions.lock().unwrap().remove(id);
        self.core.emit("session-removed", json!({ "id": id }));
    }
    pub async fn shutdown(&self) {
        let all: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
        for s in &all {
            s.cancel.cancel();
        }
        for s in all {
            let mut rx = s.watch();
            let ended = rx.wait_for(|s| matches!(s, SessionState::Disconnected | SessionState::Failed { .. }));
            let _ = timeout(Duration::from_secs(3), ended).await;
        }
    }
}

pub fn user_known_hosts() -> Option<PathBuf> {
    Some(expand_home("~/.ssh/known_hosts"))
}
