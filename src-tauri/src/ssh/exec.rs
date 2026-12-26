//! Bounded, cancellable remote command execution.

use super::{Cmd, Session, auth::ask_sudo};
use crate::error::{AppError, ErrorKind, Result};
use russh::ChannelMsg;
use std::time::Duration;

#[derive(Debug, Default, Clone)]
pub struct Output {
    pub code: Option<u32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

impl Output {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
    pub fn err_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).trim().to_string()
    }
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
    /// Turn a non-zero exit into an error, noticing when elevation would help.
    pub fn check(self) -> Result<Self> {
        if self.ok() {
            return Ok(self);
        }
        let mut msg = self.err_text();
        if msg.is_empty() {
            msg = self.text().trim().chars().take(500).collect();
        }
        if msg.is_empty() {
            msg = match self.code {
                Some(c) => format!("The command exited with status {c}"),
                None => "The command was terminated".into(),
            };
        }
        let low = msg.to_lowercase();
        let needs_privilege = [
            "interactive authentication required",
            "authentication is required",
            "permission denied",
            "access denied",
            "operation not permitted",
            "must be root",
            "not in the sudoers",
        ]
        .iter()
        .any(|p| low.contains(p));
        Err(AppError::new(if needs_privilege { ErrorKind::PrivilegeRequired } else { ErrorKind::Remote }, msg))
    }
}

pub struct Limits {
    pub time: Duration,
    pub bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { time: Duration::from_secs(30), bytes: 8 * 1024 * 1024 }
    }
}

impl Session {
    pub async fn exec(&self, cmd: &Cmd) -> Result<Output> {
        self.exec_with(cmd.as_str(), None, Limits::default()).await
    }

    /// Feed a fixed script to `sh` over stdin, which works whatever the login shell is.
    pub async fn exec_script(&self, script: &'static str) -> Result<Output> {
        self.exec_with("sh -s", Some(script.as_bytes()), Limits::default()).await
    }

    /// Runs a complete command line. Callers build it with `Cmd`, except snippets, which run text
    /// the user has reviewed.
    pub async fn exec_with(&self, line: &str, stdin: Option<&[u8]>, limits: Limits) -> Result<Output> {
        let _slot = self.exec_slots.acquire().await.map_err(|_| AppError::cancelled())?;
        let run = async {
            let mut channel = self.open_channel().await?;
            channel.exec(true, line).await?;
            if let Some(input) = stdin {
                channel.data_bytes(input.to_vec()).await?;
            }
            channel.eof().await?;
            let mut out = Output::default();
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let room = limits.bytes.saturating_sub(out.stdout.len());
                        out.truncated |= data.len() > room;
                        out.stdout.extend_from_slice(&data[..data.len().min(room)]);
                    }
                    ChannelMsg::ExtendedData { data, .. } => {
                        let room = (64 * 1024usize).saturating_sub(out.stderr.len());
                        out.stderr.extend_from_slice(&data[..data.len().min(room)]);
                    }
                    ChannelMsg::ExitStatus { exit_status } => out.code = Some(exit_status),
                    ChannelMsg::Failure => {
                        return Err(AppError::remote("The server refused to run the command"));
                    }
                    _ => {}
                }
                if out.truncated {
                    let _ = channel.close().await;
                    break;
                }
            }
            if out.code.is_none() && !out.truncated && self.closed().is_cancelled() {
                return Err(AppError::network("The connection was lost while the command was running"));
            }
            Ok(out)
        };
        tokio::time::timeout(limits.time, run)
            .await
            .map_err(|_| AppError::new(ErrorKind::Timeout, "The remote command timed out"))?
    }

    /// Run an administrative command. Elevation only happens when the user asked for it.
    pub async fn exec_admin(&self, cmd: Cmd, elevate: bool) -> Result<Output> {
        self.touch();
        if !elevate {
            return self.exec(&cmd).await?.check();
        }
        let first = self.exec(&cmd.clone().sudo(false)).await?;
        let err = first.err_text();
        if first.code == Some(127) || err.contains("sudo: not found") {
            return Err(AppError::new(ErrorKind::Unsupported, "sudo is not installed on this server"));
        }
        // Anything not printed by sudo itself means the command already ran.
        let wants_password = !first.ok()
            && err.starts_with("sudo:")
            && (err.contains("password") || err.contains("terminal") || err.contains("authentication"));
        if !wants_password {
            return first.check();
        }
        let password = ask_sudo(&self.core, &self.profile, cmd.as_str()).await?;
        let line = zeroize::Zeroizing::new(format!("{}\n", password.as_str()));
        let out = self.exec_with(cmd.sudo(true).as_str(), Some(line.as_bytes()), Limits::default()).await?;
        let err = out.err_text().to_lowercase();
        if !out.ok() && ["incorrect password", "try again", "no password was provided"].iter().any(|m| err.contains(m))
        {
            return Err(AppError::new(ErrorKind::Auth, "The sudo password was rejected"));
        }
        out.check()
    }
}
