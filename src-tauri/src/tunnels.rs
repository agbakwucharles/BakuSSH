//! Local, remote and dynamic (SOCKS5) port forwarding.

use crate::{
    error::{AppError, ErrorKind, Result},
    models::{Tunnel, TunnelKind},
    ssh::{
        Session, SessionManager,
        session::{Core, SessionState},
    },
};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

const MAX_CLIENTS: usize = 256;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelView {
    pub id: String,
    /// active | waiting | error | stopped
    pub status: &'static str,
    pub error: Option<String>,
    pub connections: usize,
}

struct Active {
    session_id: String,
    cancel: CancellationToken,
    clients: Arc<AtomicUsize>,
    state: Mutex<(&'static str, Option<String>)>,
}

pub struct TunnelManager {
    core: Arc<Core>,
    sessions: Arc<SessionManager>,
    active: Mutex<HashMap<String, Arc<Active>>>,
}

pub async fn bind(host: &str, port: u16) -> Result<TcpListener> {
    TcpListener::bind((host, port)).await.map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => {
            AppError::new(ErrorKind::Conflict, format!("Port {port} on {host} is already in use by another program"))
        }
        std::io::ErrorKind::PermissionDenied => AppError::new(
            ErrorKind::Permission,
            format!("Port {port} needs administrator rights. Use a port above 1023."),
        ),
        _ => AppError::network(format!("Could not listen on {host}:{port}: {e}")),
    })
}

/// Minimal SOCKS5 server side: no authentication, CONNECT only. Returns the requested target.
async fn socks_target(s: &mut TcpStream) -> std::io::Result<(String, u16)> {
    let bad = |m: &'static str| std::io::Error::new(std::io::ErrorKind::InvalidData, m);
    if s.read_u8().await? != 5 {
        return Err(bad("not SOCKS5"));
    }
    let mut methods = vec![0; s.read_u8().await?.into()];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(bad("no supported method"));
    }
    s.write_all(&[5, 0]).await?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).await?;
    if head[0] != 5 || head[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(bad("only CONNECT is supported"));
    }
    let host = match head[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        3 => {
            let mut a = vec![0; s.read_u8().await?.into()];
            s.read_exact(&mut a).await?;
            String::from_utf8(a).map_err(|_| bad("host name"))?
        }
        _ => return Err(bad("address type")),
    };
    Ok((host, s.read_u16().await?))
}

struct Count(Arc<AtomicUsize>);
impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

async fn serve(session: Arc<Session>, t: Arc<Tunnel>, mut client: TcpStream, peer: std::net::SocketAddr) {
    let _ = client.set_nodelay(true);
    let dynamic = t.kind == TunnelKind::Dynamic;
    let (host, port) = if dynamic {
        match timeout(Duration::from_secs(10), socks_target(&mut client)).await {
            Ok(Ok(target)) => target,
            _ => return,
        }
    } else {
        (t.target_host.clone(), t.target_port)
    };
    let opened = match session.handle() {
        Ok(h) => timeout(
            Duration::from_secs(20),
            h.channel_open_direct_tcpip(host, port.into(), peer.ip().to_string(), peer.port().into()),
        )
        .await
        .ok()
        .and_then(|r| r.ok()),
        Err(_) => None,
    };
    if dynamic {
        let code = if opened.is_some() { 0 } else { 5 };
        if client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_err() {
            return;
        }
    }
    if let Some(ch) = opened {
        let _ = copy_bidirectional(&mut client, &mut ch.into_stream()).await;
    }
}

impl TunnelManager {
    pub fn new(core: Arc<Core>, sessions: Arc<SessionManager>) -> Arc<Self> {
        Arc::new(Self { core, sessions, active: Mutex::default() })
    }

    fn publish(&self, id: &str, a: &Active, status: &'static str, error: Option<String>) {
        *a.state.lock().unwrap() = (status, error);
        self.core.emit("tunnel-state", view(id, a));
    }

    /// Returns once the port is really listening, or with the reason it is not.
    pub async fn start(self: &Arc<Self>, t: Tunnel) -> Result<()> {
        t.validate()?;
        let session = self.sessions.get(&t.connection_id)?;
        session.handle()?;
        if self.active.lock().unwrap().contains_key(&t.id) {
            return Err(AppError::new(ErrorKind::Conflict, "This tunnel is already running"));
        }
        let listener = match t.kind {
            TunnelKind::Remote => None,
            _ => Some(bind(&t.bind_host, t.bind_port).await?),
        };
        let a = Arc::new(Active {
            session_id: session.id.clone(),
            cancel: CancellationToken::new(),
            clients: Arc::default(),
            state: Mutex::new(("active", None)),
        });
        if t.kind == TunnelKind::Remote {
            self.request_remote(&session, &t).await?;
        }
        self.active.lock().unwrap().insert(t.id.clone(), a.clone());
        self.publish(&t.id, &a, "active", None);
        let me = self.clone();
        tokio::spawn(async move {
            let _hold = session.hold();
            let t = Arc::new(t);
            let error = tokio::select! {
                _ = a.cancel.cancelled() => None,
                e = me.follow(&session, &t, &a) => Some(e),
                _ = accept(&session, &t, &a, listener) => None,
            };
            if t.kind == TunnelKind::Remote {
                session.forwards.lock().unwrap().remove(&t.bind_port.into());
                if let Ok(h) = session.handle() {
                    let cancel = h.cancel_tcpip_forward(t.bind_host.clone(), t.bind_port.into());
                    let _ = timeout(Duration::from_secs(5), cancel).await;
                }
            }
            me.active.lock().unwrap().remove(&t.id);
            // Stops clients that are still connected through this tunnel.
            a.cancel.cancel();
            me.publish(&t.id, &a, if error.is_some() { "error" } else { "stopped" }, error);
        });
        Ok(())
    }

    async fn request_remote(&self, session: &Session, t: &Tunnel) -> Result<()> {
        let port = u32::from(t.bind_port);
        {
            let mut f = session.forwards.lock().unwrap();
            if f.contains_key(&port) {
                return Err(AppError::new(
                    ErrorKind::Conflict,
                    format!("Another tunnel already uses server port {port}"),
                ));
            }
            f.insert(port, (t.target_host.clone(), t.target_port));
        }
        let handle = session.handle()?;
        let ask = handle.tcpip_forward(t.bind_host.clone(), port);
        let result = timeout(Duration::from_secs(15), ask).await;
        if !matches!(result, Ok(Ok(_))) {
            session.forwards.lock().unwrap().remove(&port);
            return Err(AppError::remote(format!(
                "The server refused to listen on port {port}. It may be in use, or AllowTcpForwarding may be off."
            )));
        }
        Ok(())
    }

    /// Track the SSH session. Returns the reason when the tunnel can no longer work.
    async fn follow(&self, session: &Arc<Session>, t: &Tunnel, a: &Active) -> String {
        let mut rx = session.watch();
        let mut down = false;
        loop {
            let state = rx.borrow_and_update().clone();
            match state {
                SessionState::Connected if down => {
                    down = false;
                    if t.kind == TunnelKind::Remote {
                        session.forwards.lock().unwrap().remove(&t.bind_port.into());
                        if let Err(e) = self.request_remote(session, t).await {
                            return e.message;
                        }
                    }
                    self.publish(&t.id, a, "active", None);
                }
                SessionState::Connected => {}
                SessionState::Disconnected | SessionState::Failed { .. } => return "The SSH connection ended".into(),
                _ => {
                    down = true;
                    self.publish(&t.id, a, "waiting", Some("Waiting for the SSH connection to come back".into()));
                }
            }
            if rx.changed().await.is_err() {
                return "The SSH connection ended".into();
            }
        }
    }

    pub fn stop(&self, id: &str) {
        if let Some(a) = self.active.lock().unwrap().get(id) {
            a.cancel.cancel();
        }
    }
    pub fn stop_all(&self) {
        for a in self.active.lock().unwrap().values() {
            a.cancel.cancel();
        }
    }
    pub fn list(&self) -> Vec<TunnelView> {
        self.active.lock().unwrap().iter().map(|(id, a)| view(id, a)).collect()
    }
    pub fn count_for(&self, session_id: &str) -> usize {
        self.active.lock().unwrap().values().filter(|a| a.session_id == session_id).count()
    }
}

fn view(id: &str, a: &Active) -> TunnelView {
    let (status, error) = a.state.lock().unwrap().clone();
    TunnelView { id: id.into(), status, error, connections: a.clients.load(SeqCst) }
}

async fn accept(session: &Arc<Session>, t: &Arc<Tunnel>, a: &Arc<Active>, listener: Option<TcpListener>) {
    let Some(listener) = listener else {
        return std::future::pending().await;
    };
    let slots = Arc::new(Semaphore::new(MAX_CLIENTS));
    loop {
        let Ok(permit) = slots.clone().acquire_owned().await else { return };
        match listener.accept().await {
            Ok((client, peer)) => {
                a.clients.fetch_add(1, SeqCst);
                let count = Count(a.clients.clone());
                let (session, t, cancel) = (session.clone(), t.clone(), a.cancel.clone());
                tokio::spawn(async move {
                    let _keep = (permit, count);
                    tokio::select! {
                        _ = serve(session, t, client, peer) => {}
                        _ = cancel.cancelled() => {}
                    }
                });
            }
            // For example too many open files: wait briefly instead of spinning.
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    }
}
