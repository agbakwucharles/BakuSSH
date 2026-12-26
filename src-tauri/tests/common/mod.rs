//! Disposable SSH servers for integration tests. By default this starts an unprivileged OpenSSH
//! server on a random loopback port with throwaway keys. CI points it at a container instead with
//! BAKUSSH_TEST_HOST/PORT/USER/KEY. Nothing outside a temporary folder is modified.
#![allow(dead_code)]

use async_trait::async_trait;
use bakussh_lib::{
    db::Db,
    events::*,
    models::*,
    secrets::MemoryStore,
    ssh::{Session, SessionManager, known_hosts::KnownHosts, session::Core},
};
use std::{
    collections::VecDeque,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};
use tempfile::TempDir;
use zeroize::Zeroizing;

#[derive(Default)]
pub struct Sink(pub Mutex<Vec<(String, serde_json::Value)>>);

impl EventSink for Sink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        self.0.lock().unwrap().push((event.into(), payload));
    }
}

/// Answers prompts from a script and records them.
pub struct Script {
    pub host_key: Mutex<HostKeyDecision>,
    pub answers: Mutex<VecDeque<(String, bool)>>,
    pub asked: Mutex<Vec<String>>,
}

#[async_trait]
impl Prompter for Script {
    async fn host_key(&self, p: HostKeyPrompt) -> HostKeyDecision {
        self.asked.lock().unwrap().push(format!("host_key {}", p.fingerprint));
        *self.host_key.lock().unwrap()
    }
    async fn secret(&self, p: SecretPrompt) -> Option<SecretAnswer> {
        self.asked.lock().unwrap().push(p.kind.to_string());
        let (v, save) = self.answers.lock().unwrap().pop_front()?;
        Some(SecretAnswer { value: Zeroizing::new(v), save })
    }
}

pub struct Env {
    pub dir: TempDir,
    pub core: Arc<Core>,
    pub sessions: Arc<SessionManager>,
    pub script: Arc<Script>,
    pub sink: Arc<Sink>,
}

impl Env {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = Arc::new(Script {
            host_key: Mutex::new(HostKeyDecision::Always),
            answers: Mutex::default(),
            asked: Mutex::default(),
        });
        let sink = Arc::new(Sink::default());
        let core = Arc::new(Core {
            db: Db::in_memory().unwrap(),
            secrets: Arc::new(MemoryStore::default()),
            known_hosts: KnownHosts::new(dir.path().join("known_hosts"), None),
            prompter: script.clone(),
            sink: sink.clone(),
        });
        Self { sessions: Arc::new(SessionManager::new(core.clone())), core, script, sink, dir }
    }
    pub fn path(&self, rel: &str) -> String {
        self.dir.path().join(rel).to_string_lossy().into_owned()
    }
    pub fn answer(&self, value: &str, save: bool) {
        self.script.answers.lock().unwrap().push_back((value.into(), save));
    }
    pub fn asked(&self) -> Vec<String> {
        self.script.asked.lock().unwrap().clone()
    }
    pub async fn connect(&self, p: &Connection) -> Arc<Session> {
        let s = self.sessions.connect(p.clone()).unwrap();
        tokio::time::timeout(Duration::from_secs(20), s.wait_ready()).await.unwrap().unwrap();
        s
    }
}

pub struct Server {
    child: Option<Child>,
    pub dir: TempDir,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn keygen(path: &std::path::Path, passphrase: &str) {
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
        .arg(path)
        .status()
        .unwrap()
        .success();
    assert!(ok);
}

pub fn external() -> bool {
    std::env::var_os("BAKUSSH_TEST_HOST").is_some()
}

impl Server {
    pub fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        if external() {
            let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set"));
            return Self {
                child: None,
                dir,
                host: var("BAKUSSH_TEST_HOST"),
                port: var("BAKUSSH_TEST_PORT").parse().unwrap(),
                user: var("BAKUSSH_TEST_USER"),
                key: var("BAKUSSH_TEST_KEY").into(),
            };
        }
        let p = |s: &str| dir.path().join(s);
        keygen(&p("host"), "");
        keygen(&p("user"), "");
        std::fs::copy(p("user.pub"), p("authorized")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let d = dir.path().display();
        std::fs::write(
            p("config"),
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host\nPidFile none\nAuthorizedKeysFile {d}/authorized\n\
                 StrictModes no\nUsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
                 AllowTcpForwarding yes\nGatewayPorts no\nSubsystem sftp internal-sftp\nMaxStartups 100\n"
            ),
        )
        .unwrap();
        let user = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap();
        let mut s = Self { child: None, host: "127.0.0.1".into(), port, user: user.trim().into(), key: p("user"), dir };
        s.launch();
        s
    }

    pub fn launch(&mut self) {
        let sshd = ["/usr/sbin/sshd", "/usr/bin/sshd"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .expect("OpenSSH server is required for integration tests");
        let log = std::fs::File::create(self.dir.path().join("log")).unwrap();
        self.child = Some(
            Command::new(sshd)
                .args(["-D", "-e", "-f"])
                .arg(self.dir.path().join("config"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .unwrap(),
        );
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("sshd did not start: {}", std::fs::read_to_string(self.dir.path().join("log")).unwrap());
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn profile(&self) -> Connection {
        Connection {
            id: String::new(),
            name: "test".into(),
            host: self.host.clone(),
            port: self.port,
            username: self.user.clone(),
            auth_type: AuthType::Key,
            key_path: Some(self.key.to_string_lossy().into_owned()),
            group_id: None,
            favorite: false,
            jump_id: None,
            keepalive_secs: None,
            timeout_secs: Some(5),
            auto_reconnect: false,
            notes: String::new(),
            last_connected_at: None,
        }
    }
}

pub fn quick(host: &str, port: u16, auth: AuthType) -> Connection {
    Connection {
        id: String::new(),
        name: "quick".into(),
        host: host.into(),
        port,
        username: "tester".into(),
        auth_type: auth,
        key_path: None,
        group_id: None,
        favorite: false,
        jump_id: None,
        keepalive_secs: None,
        timeout_secs: Some(5),
        auto_reconnect: false,
        notes: String::new(),
        last_connected_at: None,
    }
}

/// Create a private scratch folder on the server and return its path.
pub async fn remote_tmp(s: &Session) -> String {
    let out = s.exec_script("mktemp -d /tmp/bakussh-test.XXXXXX").await.unwrap().check().unwrap();
    let raw = out.text().trim().to_string();
    assert!(raw.starts_with("/tmp/bakussh-test."), "{raw}");
    s.sftp().await.unwrap().canonicalize(raw).await.unwrap()
}
