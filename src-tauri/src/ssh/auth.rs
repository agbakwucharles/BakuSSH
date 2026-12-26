//! Authentication for one hop. Secrets are read from the credential store or asked for, and are
//! never logged or returned to the UI.

use super::session::{Core, SshHandle};
use crate::{
    error::{AppError, ErrorKind, Result},
    events::SecretPrompt,
    models::{AuthType, Connection},
    secrets::{Secret, SecretKind},
};
use russh::{
    MethodKind, MethodSet,
    client::{AuthResult, KeyboardInteractiveAuthResponse as Kbd},
    keys::{
        Error as KeyError, PrivateKey, PrivateKeyWithHashAlg, agent::AgentIdentity, agent::client::AgentClient,
        load_secret_key,
    },
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use zeroize::Zeroizing;

const TRIES: usize = 3;

/// Secrets kept in zeroizing memory so an established session can reconnect.
#[derive(Default)]
pub struct SecretCache(Mutex<HashMap<(String, &'static str), Secret>>);

impl SecretCache {
    fn get(&self, id: &str, kind: SecretKind) -> Option<Secret> {
        self.0.lock().unwrap().get(&(id.into(), tag(kind))).cloned()
    }
    fn put(&self, id: &str, kind: SecretKind, value: &Secret) {
        self.0.lock().unwrap().insert((id.into(), tag(kind)), value.clone());
    }
    fn forget(&self, id: &str, kind: SecretKind) {
        self.0.lock().unwrap().remove(&(id.into(), tag(kind)));
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

fn tag(kind: SecretKind) -> &'static str {
    match kind {
        SecretKind::Password => "password",
        SecretKind::Passphrase => "passphrase",
    }
}

pub fn expand_home(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(path),
    }
}

fn auth_err(m: impl Into<String>) -> AppError {
    AppError::new(ErrorKind::Auth, m)
}

/// Yields the cached or stored secret first, then asks the user.
struct Source<'a> {
    core: &'a Core,
    cache: &'a SecretCache,
    conn: &'a Connection,
    kind: SecretKind,
    tried_saved: bool,
    failed: bool,
    save: bool,
}

impl<'a> Source<'a> {
    fn new(core: &'a Core, cache: &'a SecretCache, conn: &'a Connection, kind: SecretKind) -> Self {
        Self { core, cache, conn, kind, tried_saved: false, failed: false, save: false }
    }

    async fn next(&mut self) -> Result<Secret> {
        if !self.tried_saved {
            self.tried_saved = true;
            if let Some(s) = self.cache.get(&self.conn.id, self.kind) {
                return Ok(s);
            }
            let (store, id, kind) = (self.core.secrets.clone(), self.conn.id.clone(), self.kind);
            match tokio::task::spawn_blocking(move || store.get(&id, kind)).await {
                Ok(Ok(Some(s))) => return Ok(s),
                Ok(Ok(None)) => {}
                // A locked or missing keychain must not prevent a typed password.
                Ok(Err(e)) => log::warn!("credential lookup failed: {e}"),
                Err(e) => log::warn!("credential lookup failed: {e}"),
            }
        }
        let what = tag(self.kind);
        let target = match self.kind {
            SecretKind::Password => format!("{}@{}", self.conn.username, self.conn.host),
            SecretKind::Passphrase => self.conn.key_path.clone().unwrap_or_default(),
        };
        let lead = if self.failed { format!("The {what} was rejected. ") } else { String::new() };
        let answer = self
            .core
            .prompter
            .secret(SecretPrompt {
                kind: what,
                title: format!("Enter {what}"),
                message: format!("{lead}Enter the {what} for {target}"),
                echo: false,
                can_save: self.core.db.settings().save_credentials && self.core.db.connection(&self.conn.id).is_ok(),
            })
            .await
            .ok_or_else(AppError::cancelled)?;
        self.save = answer.save;
        Ok(answer.value)
    }

    fn reject(&mut self) {
        self.failed = true;
        self.cache.forget(&self.conn.id, self.kind);
    }

    async fn accept(&self, value: &Secret) {
        self.cache.put(&self.conn.id, self.kind, value);
        if self.save {
            let (store, id, kind, value) = (self.core.secrets.clone(), self.conn.id.clone(), self.kind, value.clone());
            let saved = tokio::task::spawn_blocking(move || store.set(&id, kind, &value)).await;
            if let Ok(Err(e)) = saved {
                self.core.notice("warning", &format!("Connected, but the {} was not saved. {e}", tag(self.kind)));
            }
        }
    }
}

async fn load_key(core: &Core, cache: &SecretCache, conn: &Connection) -> Result<PrivateKey> {
    let path = expand_home(conn.key_path.as_deref().unwrap_or_default());
    let shown = path.display().to_string();
    let load = |secret: Option<Secret>| {
        let path = path.clone();
        async move {
            // Passphrase derivation is deliberately slow, so keep it off the async threads.
            tokio::task::spawn_blocking(move || load_secret_key(path, secret.as_ref().map(|s| s.as_str())))
                .await
                .map_err(|e| AppError::internal(e.to_string()))
        }
    };
    match load(None).await? {
        Ok(key) => return Ok(key),
        Err(KeyError::KeyIsEncrypted) => {}
        Err(KeyError::IO(e)) => {
            return Err(auth_err(format!("Could not read the private key {shown}: {e}")));
        }
        Err(e) => return Err(auth_err(format!("{shown} is not a usable private key: {e}"))),
    }
    let mut source = Source::new(core, cache, conn, SecretKind::Passphrase);
    for _ in 0..=TRIES {
        let pass = source.next().await?;
        if let Ok(key) = load(Some(pass.clone())).await? {
            source.accept(&pass).await;
            return Ok(key);
        }
        source.reject();
    }
    Err(auth_err("The key passphrase was rejected"))
}

/// Answer a keyboard-interactive exchange. `password` fills the first hidden prompt.
async fn keyboard_interactive(
    core: &Core,
    handle: &mut SshHandle,
    conn: &Connection,
    mut password: Option<Secret>,
) -> Result<AuthResult> {
    let mut step = handle.authenticate_keyboard_interactive_start(conn.username.clone(), None).await?;
    for _ in 0..10 {
        let (name, instructions, prompts) = match step {
            Kbd::Success => return Ok(AuthResult::Success),
            Kbd::Failure { remaining_methods, partial_success } => {
                return Ok(AuthResult::Failure { remaining_methods, partial_success });
            }
            Kbd::InfoRequest { name, instructions, prompts } => (name, instructions, prompts),
        };
        let mut answers = Vec::with_capacity(prompts.len());
        for p in prompts {
            let is_password = !p.echo && p.prompt.to_lowercase().contains("password");
            if is_password && let Some(pw) = password.take() {
                answers.push(pw.to_string());
                continue;
            }
            let answer = core
                .prompter
                .secret(SecretPrompt {
                    kind: "interactive",
                    title: if name.is_empty() { format!("{} asks", conn.host) } else { name.clone() },
                    message: format!("{instructions}\n{}", p.prompt).trim().to_string(),
                    echo: p.echo,
                    can_save: false,
                })
                .await
                .ok_or_else(AppError::cancelled)?;
            answers.push(answer.value.to_string());
        }
        step = handle.authenticate_keyboard_interactive_respond(answers).await?;
    }
    Err(auth_err("The server asked too many authentication questions"))
}

fn allows(methods: &MethodSet, kind: MethodKind) -> bool {
    methods.contains(&kind)
}

async fn password_auth(
    core: &Core,
    cache: &SecretCache,
    handle: &mut SshHandle,
    conn: &Connection,
    mut methods: MethodSet,
) -> Result<AuthResult> {
    let mut source = Source::new(core, cache, conn, SecretKind::Password);
    let mut last = None;
    for _ in 0..TRIES {
        let use_password = allows(&methods, MethodKind::Password);
        let use_kbd = allows(&methods, MethodKind::KeyboardInteractive);
        if !use_password && !use_kbd {
            return Err(auth_err(format!("The server does not accept passwords. It offers: {}", describe(&methods))));
        }
        let pw = source.next().await?;
        let result = if use_password {
            handle.authenticate_password(conn.username.clone(), pw.to_string()).await?
        } else {
            keyboard_interactive(core, handle, conn, Some(pw.clone())).await?
        };
        match result {
            AuthResult::Success => {
                source.accept(&pw).await;
                return Ok(AuthResult::Success);
            }
            AuthResult::Failure { remaining_methods, partial_success } => {
                if partial_success {
                    source.accept(&pw).await;
                    return Ok(AuthResult::Failure { remaining_methods, partial_success });
                }
                source.reject();
                methods = remaining_methods.clone();
                last = Some(remaining_methods);
            }
        }
    }
    Ok(AuthResult::Failure { remaining_methods: last.unwrap_or_else(MethodSet::empty), partial_success: false })
}

fn describe(methods: &MethodSet) -> String {
    let names: Vec<&str> = methods.iter().map(|m| m.into()).collect();
    if names.is_empty() { "nothing".into() } else { names.join(", ") }
}

async fn agent_auth(handle: &mut SshHandle, user: &str) -> Result<AuthResult> {
    let unavailable = |e: KeyError| auth_err(format!("The SSH agent is not available: {e}"));
    #[cfg(unix)]
    let mut agent = AgentClient::connect_env().await.map_err(unavailable)?.dynamic();
    #[cfg(windows)]
    let mut agent = match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        Ok(a) => a.dynamic(),
        Err(_) => AgentClient::connect_pageant().await.map_err(unavailable)?.dynamic(),
    };
    let identities = agent.request_identities().await.map_err(unavailable)?;
    if identities.is_empty() {
        return Err(auth_err("The SSH agent holds no keys. Add one with ssh-add."));
    }
    let rsa_hash = handle.best_supported_rsa_hash().await?.flatten();
    let mut last = AuthResult::Failure { remaining_methods: MethodSet::empty(), partial_success: false };
    for identity in identities {
        let result = match identity {
            AgentIdentity::PublicKey { key, .. } => {
                handle.authenticate_publickey_with(user, key, rsa_hash, &mut agent).await
            }
            AgentIdentity::Certificate { certificate, .. } => {
                handle.authenticate_certificate_with(user, certificate, rsa_hash, &mut agent).await
            }
        };
        match result {
            Ok(AuthResult::Failure { partial_success: false, remaining_methods }) => {
                last = AuthResult::Failure { remaining_methods, partial_success: false }
            }
            Ok(done) => return Ok(done),
            Err(_) if handle.is_closed() => {
                return Err(auth_err("The server closed the connection after too many agent keys were tried"));
            }
            Err(e) => log::warn!("an agent key could not be used: {e:?}"),
        }
    }
    Ok(last)
}

pub async fn authenticate(core: &Core, cache: &SecretCache, handle: &mut SshHandle, conn: &Connection) -> Result<()> {
    let any_password = || MethodSet::from(&[MethodKind::Password, MethodKind::KeyboardInteractive][..]);
    let mut result = match conn.auth_type {
        AuthType::Password => {
            // Ask the server what it takes, so a keyboard-interactive-only server works too.
            match handle.authenticate_none(conn.username.clone()).await? {
                AuthResult::Success => return Ok(()),
                AuthResult::Failure { remaining_methods, .. } => {
                    let methods = if remaining_methods.is_empty() { any_password() } else { remaining_methods };
                    password_auth(core, cache, handle, conn, methods).await?
                }
            }
        }
        AuthType::Key => {
            let key = load_key(core, cache, conn).await?;
            let hash = handle.best_supported_rsa_hash().await?.flatten();
            handle
                .authenticate_publickey(conn.username.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await?
        }
        AuthType::Agent => agent_auth(handle, &conn.username).await?,
    };
    // Multi-factor servers accept one method and then ask for another.
    for _ in 0..TRIES {
        match result {
            AuthResult::Success => return Ok(()),
            AuthResult::Failure { partial_success: true, remaining_methods } => {
                result = if allows(&remaining_methods, MethodKind::KeyboardInteractive) {
                    keyboard_interactive(core, handle, conn, None).await?
                } else {
                    password_auth(core, cache, handle, conn, remaining_methods).await?
                };
            }
            AuthResult::Failure { remaining_methods, .. } => {
                let how = match conn.auth_type {
                    AuthType::Password => "password",
                    AuthType::Key => "private key",
                    AuthType::Agent => "SSH agent keys",
                };
                return Err(auth_err(format!(
                    "The server rejected the {how} for {}. It accepts: {}",
                    conn.username,
                    describe(&remaining_methods)
                )));
            }
        }
    }
    Err(auth_err("Authentication did not complete"))
}

/// Ask for a sudo password. It is used once and never stored.
pub async fn ask_sudo(core: &Core, conn: &Connection, command: &str) -> Result<Secret> {
    let answer = core
        .prompter
        .secret(SecretPrompt {
            kind: "sudo",
            title: "Administrator access".into(),
            message: format!("Enter the sudo password for {}@{} to run:\n{command}", conn.username, conn.host),
            echo: false,
            can_save: false,
        })
        .await
        .ok_or_else(AppError::cancelled)?;
    Ok(Zeroizing::new(answer.value.to_string()))
}
