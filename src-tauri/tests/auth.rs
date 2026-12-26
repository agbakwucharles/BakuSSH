//! Password, keyboard-interactive and multi-factor logins against an in-process server.
mod common;
use bakussh_lib::{error::ErrorKind, models::AuthType, secrets::SecretKind};
use common::*;
use russh::{
    MethodKind, MethodSet,
    keys::PrivateKey,
    server::{self, Auth, Response, Server as _},
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Password,
    Interactive,
    TwoFactor,
}

#[derive(Clone)]
struct Fake(Mode);

fn reject(kinds: &[MethodKind], partial: bool) -> Auth {
    Auth::Reject { proceed_with_methods: Some(MethodSet::from(kinds)), partial_success: partial }
}

impl server::Server for Fake {
    type Handler = Fake;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Fake {
        self.clone()
    }
}

impl server::Handler for Fake {
    type Error = russh::Error;
    async fn auth_none(&mut self, _: &str) -> Result<Auth, Self::Error> {
        Ok(match self.0 {
            Mode::Interactive => reject(&[MethodKind::KeyboardInteractive], false),
            _ => reject(&[MethodKind::Password], false),
        })
    }
    async fn auth_password(&mut self, _: &str, pw: &str) -> Result<Auth, Self::Error> {
        Ok(match (pw == "hunter2", self.0) {
            (true, Mode::TwoFactor) => reject(&[MethodKind::KeyboardInteractive], true),
            (true, _) => Auth::Accept,
            _ => reject(&[MethodKind::Password], false),
        })
    }
    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let (prompt, want) = if self.0 == Mode::TwoFactor { ("Code: ", "123456") } else { ("Password: ", "hunter2") };
        let Some(mut r) = response else {
            return Ok(Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![(prompt.into(), false)].into(),
            });
        };
        let ok = r.next().is_some_and(|a| &a[..] == want.as_bytes());
        Ok(if ok { Auth::Accept } else { reject(&[MethodKind::KeyboardInteractive], false) })
    }
}

async fn serve(mode: Mode) -> u16 {
    let dir = tempfile::tempdir().unwrap();
    keygen(&dir.path().join("k"), "");
    let key: PrivateKey = russh::keys::load_secret_key(dir.path().join("k"), None).unwrap();
    let mut config = server::Config::default();
    config.keys = vec![key];
    config.auth_rejection_time = std::time::Duration::from_millis(10);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { Fake(mode).run_on_socket(Arc::new(config), &listener).await });
    port
}

#[tokio::test]
async fn password_is_retried_then_saved_only_on_request() {
    let env = Env::new();
    let p = env.core.db.save_connection(quick("127.0.0.1", serve(Mode::Password).await, AuthType::Password)).unwrap();
    env.answer("nope", true);
    env.answer("hunter2", false);
    env.connect(&p).await;
    assert!(env.core.secrets.get(&p.id, SecretKind::Password).unwrap().is_none());

    env.sessions.forget(&p.id);
    env.answer("hunter2", true);
    env.connect(&p).await;
    assert_eq!(env.core.secrets.get(&p.id, SecretKind::Password).unwrap().unwrap().as_str(), "hunter2");

    env.sessions.forget(&p.id);
    let asked = env.asked().len();
    env.connect(&p).await;
    assert_eq!(env.asked().len(), asked);
}

#[tokio::test]
async fn wrong_password_fails_after_three_tries_and_events_carry_no_secret() {
    let env = Env::new();
    let p = quick("127.0.0.1", serve(Mode::Password).await, AuthType::Password);
    for _ in 0..3 {
        env.answer("topsecretvalue", false);
    }
    let e = env.sessions.connect(p).unwrap().wait_ready().await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth);
    assert_eq!(env.asked().iter().filter(|a| *a == "password").count(), 3);
    let events = format!("{:?}", env.sink.0.lock().unwrap());
    assert!(!events.contains("topsecretvalue"));
}

#[tokio::test]
async fn cancelling_the_prompt_ends_the_attempt() {
    let env = Env::new();
    let p = quick("127.0.0.1", serve(Mode::Password).await, AuthType::Password);
    let e = env.sessions.connect(p).unwrap().wait_ready().await.unwrap_err();
    assert_eq!(e.kind, ErrorKind::Cancelled);
}

#[tokio::test]
async fn keyboard_interactive_and_two_factor() {
    let env = Env::new();
    env.answer("hunter2", false);
    env.connect(&quick("127.0.0.1", serve(Mode::Interactive).await, AuthType::Password)).await;
    env.answer("hunter2", false);
    env.answer("123456", false);
    env.connect(&quick("127.0.0.1", serve(Mode::TwoFactor).await, AuthType::Password)).await;
    assert_eq!(env.asked().last().unwrap(), "interactive");
}
