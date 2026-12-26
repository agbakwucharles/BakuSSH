mod common;
use bakussh_lib::terminal::{OutputFn, TerminalManager};
use common::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

type Buf = Arc<Mutex<Vec<u8>>>;

fn output() -> (Buf, OutputFn) {
    let buf: Buf = Default::default();
    let b = buf.clone();
    (
        buf,
        Arc::new(move |d| {
            b.lock().unwrap().extend(d);
            true
        }),
    )
}

async fn wait_for(buf: &Buf, needle: &str) {
    for _ in 0..500 {
        if String::from_utf8_lossy(&buf.lock().unwrap()).contains(needle) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never saw {needle:?} in {:?}", String::from_utf8_lossy(&buf.lock().unwrap()));
}

fn exited(env: &Env, id: &str) -> Option<serde_json::Value> {
    env.sink.0.lock().unwrap().iter().find(|(e, p)| e == "terminal-exit" && p["id"] == id).map(|(_, p)| p.clone())
}

async fn wait_exit(env: &Env, id: &str) -> serde_json::Value {
    for _ in 0..500 {
        if let Some(e) = exited(env, id) {
            return e;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the terminal never exited");
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_shell_is_a_real_pty() {
    let srv = Server::start();
    let env = Env::new();
    let s = env.connect(&srv.profile()).await;
    let t = TerminalManager::new(env.core.clone(), env.sessions.clone());
    let (buf, out) = output();
    let id = t.open_remote(&s.id, 91, 33, out).await.unwrap();
    let (buf2, out2) = output();
    let id2 = t.open_remote(&s.id, 80, 24, out2).await.unwrap();

    // The marker is split by quotes so the echoed command line does not match it.
    t.write(&id, b"test -t 0 && echo is'_'tty; stty size; echo $TERM; echo h\xc3\xa9'_'\xe2\x9c\x93\r".to_vec())
        .await
        .unwrap();
    wait_for(&buf, "is_tty").await;
    wait_for(&buf, "33 91").await;
    wait_for(&buf, "xterm-256color").await;
    wait_for(&buf, "hé_✓").await;
    t.resize(&id, 120, 40).await.unwrap();
    t.write(&id, b"stty size\r".to_vec()).await.unwrap();
    wait_for(&buf, "40 120").await;

    // Ctrl-C reaches the foreground program.
    t.write(&id, b"sleep 100; echo inter'_'rupted\r".to_vec()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    t.write(&id, vec![3]).await.unwrap();
    t.write(&id, b"echo after'_'int\r".to_vec()).await.unwrap();
    wait_for(&buf, "after_int").await;

    // The second terminal is an independent shell on the same connection.
    t.write(&id2, b"echo sec'_'ond\r".to_vec()).await.unwrap();
    wait_for(&buf2, "sec_ond").await;
    assert_eq!(t.count_for(&s.id), 2);

    t.write(&id, b"exit 7\r".to_vec()).await.unwrap();
    assert_eq!(wait_exit(&env, &id).await["code"], 7);
    env.sessions.disconnect(&s.id);
    assert_eq!(wait_exit(&env, &id2).await["reason"], "The connection was lost");
}

#[tokio::test(flavor = "multi_thread")]
async fn full_screen_editor_works() {
    let srv = Server::start();
    let env = Env::new();
    let s = env.connect(&srv.profile()).await;
    if !s.exec_script("command -v vim").await.unwrap().ok() {
        eprintln!("vim is not installed on the test server");
        return;
    }
    let dir = remote_tmp(&s).await;
    let t = TerminalManager::new(env.core.clone(), env.sessions.clone());
    let (buf, out) = output();
    let id = t.open_remote(&s.id, 80, 24, out).await.unwrap();
    t.write(&id, format!("vim -u NONE {dir}/note\r").into_bytes()).await.unwrap();
    wait_for(&buf, "\x1b[?1049h").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    t.write(&id, b"ihello from vim\x1b".to_vec()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    t.write(&id, b":wq\r".to_vec()).await.unwrap();
    wait_for(&buf, "\x1b[?1049l").await;
    let text = s.sftp().await.unwrap().read(format!("{dir}/note")).await.unwrap();
    assert_eq!(text, b"hello from vim\n");
    s.exec(&bakussh_lib::ssh::Cmd::new("rm").lit("-r").lit("--").arg(&dir).unwrap()).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn floods_pause_until_the_ui_catches_up() {
    let srv = Server::start();
    let env = Env::new();
    let s = env.connect(&srv.profile()).await;
    let t = TerminalManager::new(env.core.clone(), env.sessions.clone());
    let (buf, out) = output();
    let id = t.open_remote(&s.id, 80, 24, out).await.unwrap();
    const TOTAL: usize = 12_000_000;
    t.write(&id, format!("yes 0123456789 | head -c {TOTAL}; echo; echo fin'_'ished\r").into_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let paused = buf.lock().unwrap().len();
    assert!(paused < 6_000_000, "{paused} bytes were sent without any acknowledgement");
    // Another channel on the same connection keeps working meanwhile.
    let echo = tokio::time::timeout(Duration::from_secs(5), s.exec_script("echo alive")).await.unwrap().unwrap();
    assert_eq!(echo.text().trim(), "alive");
    let mut acked = 0;
    for _ in 0..3000 {
        let len = buf.lock().unwrap().len();
        t.ack(&id, len - acked);
        acked = len;
        let tail = String::from_utf8_lossy(&buf.lock().unwrap()[len.saturating_sub(400)..]).contains("fin_ished");
        if tail {
            assert!(len > TOTAL);
            t.close(&id);
            wait_exit(&env, &id).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the output never finished");
}

#[tokio::test(flavor = "multi_thread")]
async fn local_shell() {
    let env = Env::new();
    let mut settings = env.core.db.settings();
    settings.default_shell = "/bin/sh".into();
    env.core.db.save_settings(&settings).unwrap();
    let t = TerminalManager::new(env.core.clone(), env.sessions.clone());
    let (buf, out) = output();
    let id = t.open_local(70, 20, out).unwrap();
    t.write(&id, b"stty size; echo lo'_'cal\r".to_vec()).await.unwrap();
    wait_for(&buf, "20 70").await;
    wait_for(&buf, "lo_cal").await;
    t.close(&id);
    wait_exit(&env, &id).await;
}
