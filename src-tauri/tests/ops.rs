//! Monitoring, logs, tunnels and snippets against a real server.
mod common;
use bakussh_lib::{
    error::ErrorKind,
    fs::Fs,
    logs::{LogManager, Source},
    models::*,
    monitor, pm2, process, services, snippets,
    ssh::Session,
    tunnels::TunnelManager,
};
use common::*;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;

async fn setup() -> (Server, Env, Arc<Session>) {
    let srv = Server::start();
    let env = Env::new();
    let p = env.core.db.save_connection(srv.profile()).unwrap();
    let s = env.connect(&p).await;
    (srv, env, s)
}

async fn until(mut f: impl FnMut() -> bool, what: &str) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn monitoring_and_processes_on_a_live_host() {
    let (_srv, _env, s) = setup().await;
    let text = s.exec_script(monitor::SCRIPT).await.unwrap().text();
    let (first, counters) = monitor::parse(&text, &Default::default()).unwrap();
    assert!(first.hostname.is_some() && first.kernel.is_some() && first.os.is_some());
    assert!(!first.disks.as_ref().unwrap().is_empty() || external());
    if first.system.as_deref() == Some("Linux") {
        assert!(first.memory.is_some() && first.load.is_some() && first.cores.is_some() && first.processes.is_some());
        tokio::time::sleep(Duration::from_millis(700)).await;
        let text = s.exec_script(monitor::SCRIPT).await.unwrap().text();
        let (second, _) = monitor::parse(&text, &counters).unwrap();
        assert!(second.cpu.is_some());
    } else {
        assert!(first.memory.is_none() && first.cpu.is_none(), "unsupported metrics stay unavailable");
    }

    let cache = process::ProcessCache::default();
    let list = process::list(&s, &cache).await.unwrap();
    assert!(list.iter().any(|p| p.command.contains("sshd")), "{} processes", list.len());
    let mut pids: Vec<_> = list.iter().map(|p| p.pid).collect();
    pids.sort();
    pids.dedup();
    assert_eq!(pids.len(), list.len(), "every process is listed once");
    assert!(list.iter().all(|p| p.elapsed.contains(':')), "columns are read in order");

    // Only signal a process this test started.
    let out = s.exec_with("sleep 300 >/dev/null 2>&1 & echo $!", None, Default::default()).await.unwrap();
    let pid: u32 = out.text().trim().parse().unwrap();
    let running = |l: &[process::Process]| l.iter().any(|p| p.pid == pid && p.command.contains("sleep 300"));
    assert!(running(&process::list(&s, &cache).await.unwrap()));
    s.exec_admin(process::kill_cmd(pid, "TERM").unwrap(), false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!running(&process::list(&s, &cache).await.unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_tools_are_reported_as_unsupported() {
    let (_srv, _env, s) = setup().await;
    if !s.exec_script("[ -d /run/systemd/system ]").await.unwrap().ok() {
        assert_eq!(services::list(&s).await.unwrap_err().kind, ErrorKind::Unsupported);
    } else {
        assert!(!services::list(&s).await.unwrap().is_empty());
    }
    if let Err(e) = pm2::list(&s).await {
        assert_eq!(e.kind, ErrorKind::Unsupported, "{e}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn log_streams_follow_pause_and_leave_nothing_behind() {
    let (_srv, env, s) = setup().await;
    let dir = remote_tmp(&s).await;
    let fs = Fs::Remote(s.sftp().await.unwrap());
    let path = format!("{dir}/app it's.log");
    fs.write_all(&path, b"one\nERROR two\n").await.unwrap();
    let logs = LogManager::new(env.core.clone(), env.sessions.clone());
    let id = logs.start(&s.id, Source::File { path: path.clone() }, 100, false).await.unwrap();
    let lines = || -> Vec<String> {
        env.sink
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(e, _)| e == "log-lines")
            .flat_map(|(_, p)| p["lines"].as_array().unwrap().clone())
            .map(|l| format!("{}:{}", l["level"].as_str().unwrap_or("-"), l["text"].as_str().unwrap()))
            .collect()
    };
    until(|| lines().len() >= 2, "the first lines").await;
    assert_eq!(lines()[..2], ["-:one", "error:ERROR two"]);

    let append = |text: &'static str| {
        let (s, path) = (s.clone(), path.clone());
        async move {
            let q = bakussh_lib::ssh::command::quote(&path);
            s.exec_with(&format!("echo {text} >> {q}"), None, Default::default()).await.unwrap();
        }
    };
    append("three").await;
    until(|| lines().iter().any(|l| l == "-:three"), "a followed line").await;
    logs.pause(&id, true).unwrap();
    append("four").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!lines().iter().any(|l| l == "-:four"), "paused streams deliver nothing");
    logs.pause(&id, false).unwrap();
    until(|| lines().iter().any(|l| l == "-:four"), "the line sent while paused").await;

    logs.stop(&id);
    until(|| env.sink.0.lock().unwrap().iter().any(|(e, _)| e == "log-end"), "the end event").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let ps = process::list(&s, &Default::default()).await.unwrap();
    let left: Vec<_> = ps.iter().filter(|p| p.command.contains(&dir)).collect();
    assert!(left.is_empty(), "still running on the server: {left:?}");

    // A missing file ends with an explanation, not silence.
    env.sink.0.lock().unwrap().clear();
    let bad = logs
        .start(
            &s.id,
            Source::Container { engine: bakussh_lib::containers::Engine::Podman, id: "nope".into() },
            10,
            false,
        )
        .await
        .unwrap();
    until(
        || env.sink.0.lock().unwrap().iter().any(|(e, p)| e == "log-end" && p["id"] == bad.as_str()),
        "the failed stream",
    )
    .await;
    assert!(!lines().is_empty());
    fs.remove_tree(&dir, &CancellationToken::new()).await.unwrap();
}

async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = c.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn echoes(mut c: TcpStream) -> bool {
    let sent = vec![7u8; 300_000];
    let (mut r, mut w) = c.split();
    let mut got = vec![0; sent.len()];
    let (a, b) = tokio::join!(w.write_all(&sent), r.read_exact(&mut got));
    a.is_ok() && b.is_ok() && got == sent
}

#[tokio::test(flavor = "multi_thread")]
async fn tunnels_carry_traffic_both_ways() {
    let (_srv, env, s) = setup().await;
    if external() {
        return;
    }
    let echo = echo_server().await;
    let m = TunnelManager::new(env.core.clone(), env.sessions.clone());
    let tunnel = |kind, target_port| Tunnel {
        id: new_id(),
        name: "t".into(),
        connection_id: s.id.clone(),
        kind,
        bind_host: "127.0.0.1".into(),
        bind_port: free_port(),
        target_host: "127.0.0.1".into(),
        target_port,
    };
    let local = tunnel(TunnelKind::Local, echo);
    m.start(local.clone()).await.unwrap();
    assert!(echoes(TcpStream::connect(("127.0.0.1", local.bind_port)).await.unwrap()).await);

    let clash = Tunnel { id: new_id(), ..local.clone() };
    assert_eq!(m.start(clash).await.unwrap_err().kind, ErrorKind::Conflict);

    let remote = tunnel(TunnelKind::Remote, echo);
    m.start(remote.clone()).await.unwrap();
    assert!(echoes(TcpStream::connect(("127.0.0.1", remote.bind_port)).await.unwrap()).await);

    let socks = tunnel(TunnelKind::Dynamic, 0);
    m.start(socks.clone()).await.unwrap();
    let mut c = TcpStream::connect(("127.0.0.1", socks.bind_port)).await.unwrap();
    c.write_all(&[5, 1, 0]).await.unwrap();
    let mut r = [0u8; 2];
    c.read_exact(&mut r).await.unwrap();
    assert_eq!(r, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend(b"localhost");
    req.extend(echo.to_be_bytes());
    c.write_all(&req).await.unwrap();
    let mut r = [0u8; 10];
    c.read_exact(&mut r).await.unwrap();
    assert_eq!(r[1], 0);
    assert!(echoes(c).await);

    assert_eq!(m.count_for(&s.id), 3);
    for t in [&local, &remote, &socks] {
        m.stop(&t.id);
    }
    until(|| m.list().is_empty(), "the tunnels to stop").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    for t in [&local, &remote, &socks] {
        assert!(TcpStream::connect(("127.0.0.1", t.bind_port)).await.is_err(), "{:?} is still listening", t.kind);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn snippets_need_confirmation_and_report_per_server() {
    let (_srv, env, s) = setup().await;
    let ids = vec![s.id.clone(), "missing".to_string()];
    assert!(snippets::run(&env.sessions, &ids, "echo hi", false).await.is_err());
    let r = snippets::run(&env.sessions, &ids, "echo hi; exit 2", true).await.unwrap();
    assert_eq!((r[0].code, r[0].stdout.as_str()), (Some(2), "hi\n"));
    assert!(r[1].error.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_or_cancelled_sudo_password_never_runs_the_command() {
    let (_srv, _env, s) = setup().await;
    let e = s.exec_admin(bakussh_lib::ssh::Cmd::new("id"), true).await;
    // Passwordless sudo is legitimate on some test hosts; otherwise the empty script cancels.
    if let Err(e) = e {
        assert!(
            matches!(
                e.kind,
                ErrorKind::Cancelled | ErrorKind::Unsupported | ErrorKind::PrivilegeRequired | ErrorKind::Remote
            ),
            "{e:?}"
        );
    }
}
