mod common;
use bakussh_lib::{
    error::ErrorKind,
    events::HostKeyDecision,
    models::*,
    secrets::SecretKind,
    ssh::{Cmd, exec::Limits, session::SessionState},
};
use common::*;
use std::time::Duration;

#[tokio::test]
async fn connects_runs_commands_and_disconnects() {
    let srv = Server::start();
    let env = Env::new();
    let p = env.core.db.save_connection(srv.profile()).unwrap();
    let s = env.connect(&p).await;
    // A second connect to the same profile shares the connection.
    assert!(std::sync::Arc::ptr_eq(&s, &env.sessions.connect(p.clone()).unwrap()));

    let nasty = "a'b\\ $(id) `id` ; \"x\" * é";
    let out = s.exec(&Cmd::new("printf").lit("%s").arg(nasty).unwrap()).await.unwrap();
    assert_eq!(out.text(), nasty);

    let out = s.exec_with("echo out; echo err >&2; exit 3", None, Limits::default()).await.unwrap();
    assert_eq!((out.code, out.text().trim(), out.err_text().as_str()), (Some(3), "out", "err"));
    assert!(out.check().is_err());

    let limits = Limits { time: Duration::from_secs(10), bytes: 1000 };
    let out = s.exec_with("yes", None, limits).await.unwrap();
    assert!(out.truncated && out.stdout.len() == 1000);

    let limits = Limits { time: Duration::from_millis(300), bytes: 1000 };
    assert_eq!(s.exec_with("sleep 5", None, limits).await.unwrap_err().kind, ErrorKind::Timeout);

    env.sessions.disconnect(&p.id);
    let mut rx = s.watch();
    tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|s| *s == SessionState::Disconnected))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.exec(&Cmd::new("true")).await.unwrap_err().kind, ErrorKind::Network);
    let outcomes: Vec<_> = env.core.db.history().unwrap().into_iter().map(|h| h.outcome).collect();
    assert_eq!(outcomes, ["disconnected", "connected"]);
}

#[tokio::test]
async fn host_keys_are_verified() {
    let srv = Server::start();
    let env = Env::new();
    let p = srv.profile();

    *env.script.host_key.lock().unwrap() = HostKeyDecision::Reject;
    let s = env.sessions.connect(p.clone()).unwrap();
    assert_eq!(s.wait_ready().await.unwrap_err().kind, ErrorKind::HostKey);

    // "Once" does not record anything, so the next connection asks again.
    *env.script.host_key.lock().unwrap() = HostKeyDecision::Once;
    env.connect(&p).await;
    assert!(env.core.known_hosts.list().is_empty());

    *env.script.host_key.lock().unwrap() = HostKeyDecision::Always;
    env.connect(&p).await;
    let asked = env.asked().len();
    env.connect(&p).await;
    assert_eq!(env.asked().len(), asked, "a trusted host is not asked about again");

    // Record a different key for this host: the connection must be refused without any prompt.
    keygen(&env.dir.path().join("other"), "");
    let other = std::fs::read_to_string(env.path("other.pub")).unwrap();
    let algorithm = env.core.known_hosts.list()[0].key_type.clone();
    if algorithm == "ssh-ed25519" {
        std::fs::write(env.path("known_hosts"), format!("[{}]:{} {other}", srv.host, srv.port)).unwrap();
        let s = env.sessions.connect(p).unwrap();
        let e = s.wait_ready().await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::HostKey);
        assert!(e.message.contains("CHANGED"), "{}", e.message);
        assert_eq!(env.asked().len(), asked);
    }
}

#[tokio::test]
async fn encrypted_keys_ask_once_and_can_be_saved() {
    let srv = Server::start();
    if external() {
        return;
    }
    let env = Env::new();
    keygen(&env.dir.path().join("enc"), "open sesame");
    let public = std::fs::read_to_string(env.path("enc.pub")).unwrap();
    std::fs::write(srv.dir.path().join("authorized"), public).unwrap();
    let mut p = srv.profile();
    p.key_path = Some(env.path("enc"));
    let p = env.core.db.save_connection(p).unwrap();
    env.answer("wrong", false);
    env.answer("open sesame", true);
    env.connect(&p).await;
    assert_eq!(env.asked().iter().filter(|a| *a == "passphrase").count(), 2);
    let saved = env.core.secrets.get(&p.id, SecretKind::Passphrase).unwrap().unwrap();
    assert_eq!(saved.as_str(), "open sesame");

    env.sessions.forget(&p.id);
    env.connect(&p).await;
    assert_eq!(env.asked().iter().filter(|a| *a == "passphrase").count(), 2, "the saved one is used");
}

#[tokio::test]
async fn failures_are_reported_accurately() {
    let srv = Server::start();
    let env = Env::new();
    keygen(&env.dir.path().join("stranger"), "");
    let mut p = srv.profile();
    p.key_path = Some(env.path("stranger"));
    assert_eq!(env.sessions.connect(p.clone()).unwrap().wait_ready().await.unwrap_err().kind, ErrorKind::Auth);
    p.key_path = Some(env.path("missing"));
    assert_eq!(env.sessions.connect(p.clone()).unwrap().wait_ready().await.unwrap_err().kind, ErrorKind::Auth);
    p.host = "127.0.0.1".into();
    p.port = 1;
    assert_eq!(env.sessions.connect(p).unwrap().wait_ready().await.unwrap_err().kind, ErrorKind::Network);

    // A server that accepts TCP but never speaks SSH must time out.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut q = quick("127.0.0.1", silent.local_addr().unwrap().port(), AuthType::Password);
    q.timeout_secs = Some(1);
    assert_eq!(env.sessions.connect(q).unwrap().wait_ready().await.unwrap_err().kind, ErrorKind::Timeout);
}

#[tokio::test]
async fn reaches_a_server_through_a_jump_host() {
    let (a, b) = (Server::start(), Server::start());
    if external() {
        return;
    }
    let env = Env::new();
    let jump = env.core.db.save_connection(a.profile()).unwrap();
    let mut p = b.profile();
    p.jump_id = Some(jump.id);
    let s = env.connect(&p).await;
    assert_eq!(s.exec(&Cmd::new("echo").lit("via")).await.unwrap().text().trim(), "via");
    assert_eq!(env.core.known_hosts.list().len(), 2, "both hops are verified");
}

#[tokio::test]
async fn reconnects_after_the_server_restarts() {
    let mut srv = Server::start();
    if external() {
        return;
    }
    let env = Env::new();
    let mut p = srv.profile();
    p.auto_reconnect = true;
    let s = env.connect(&p).await;
    let mut rx = s.watch();
    // Stopping the listener leaves the per-connection process alive, so end that one as well.
    srv.stop();
    let _ = s.exec_with("kill -9 $PPID", None, Limits::default()).await;
    let wait = rx.wait_for(|s| matches!(s, SessionState::Reconnecting { .. }));
    tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap().unwrap();
    srv.launch();
    let wait = rx.wait_for(|s| *s == SessionState::Connected);
    tokio::time::timeout(Duration::from_secs(20), wait).await.unwrap().unwrap();
    assert_eq!(s.exec(&Cmd::new("echo").lit("back")).await.unwrap().text().trim(), "back");
}
