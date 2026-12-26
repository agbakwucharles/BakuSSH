//! Running reviewed snippets on several servers.

use crate::{
    error::{AppError, Result},
    ssh::{SessionManager, exec::Limits},
};
use serde::Serialize;
use std::time::Duration;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub session_id: String,
    pub code: Option<u32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Runs text exactly as the user confirmed it. This is the only place where free text reaches a
/// remote shell, and it is never called without that confirmation.
pub async fn run(sessions: &SessionManager, ids: &[String], command: &str, confirmed: bool) -> Result<Vec<RunResult>> {
    if !confirmed {
        return Err(AppError::validation("Review and confirm the command first"));
    }
    if command.trim().is_empty() || command.contains('\0') {
        return Err(AppError::validation("The command is empty"));
    }
    let jobs = ids.iter().map(|id| async move {
        let result = async {
            let s = sessions.get(id)?;
            s.touch();
            let limits = Limits { time: Duration::from_secs(300), bytes: 1024 * 1024 };
            s.exec_with(command, None, limits).await
        }
        .await;
        match result {
            Ok(o) => RunResult {
                session_id: id.clone(),
                code: o.code,
                stdout: o.text(),
                stderr: o.err_text(),
                truncated: o.truncated,
                error: None,
            },
            Err(e) => RunResult {
                session_id: id.clone(),
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                truncated: false,
                error: Some(e.message),
            },
        }
    });
    Ok(futures::future::join_all(jobs).await)
}
