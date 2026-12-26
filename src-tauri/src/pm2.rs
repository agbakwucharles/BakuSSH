//! PM2 applications. Finds PM2 even when Node.js comes from NVM or another version manager that
//! only sets itself up in interactive shells.

use crate::{
    error::{AppError, ErrorKind, Result},
    ssh::{Cmd, Session},
};
use serde::Serialize;
use serde_json::Value;

/// Kept on one line so it can be passed through any login shell. Exit 44: not installed.
/// Exit 45: installed, but no daemon, which plain `pm2 jlist` would start as a side effect.
const RUN: &str = concat!(
    r#"p=$(command -v pm2 2>/dev/null); "#,
    r#"if [ -z "$p" ]; then for d in "$HOME"/.nvm/versions/node/*/bin "$HOME"/.local/share/fnm/node-versions/*/installation/bin "#,
    r#""$HOME"/.volta/bin "$HOME"/.asdf/shims "$HOME"/.npm-global/bin "$HOME"/.local/bin "$HOME"/.bun/bin /usr/local/bin /opt/homebrew/bin; "#,
    r#"do if [ -x "$d/pm2" ]; then p="$d/pm2"; fi; done; fi; "#,
    r#"if [ -z "$p" ]; then p=$("${SHELL:-sh}" -lic "command -v pm2" 2>/dev/null </dev/null | tail -n 1); fi; "#,
    r#"[ -x "$p" ] || exit 44; "#,
    r#"[ -S "${PM2_HOME:-$HOME/.pm2}/rpc.sock" ] || exit 45; "#,
    r#"PATH="${p%/*}:$PATH"; export PATH; exec "$p" "$@""#
);

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct App {
    pub id: u32,
    pub name: String,
    pub status: String,
    pub pid: Option<u32>,
    pub cpu: Option<f64>,
    pub memory: Option<u64>,
    pub started_at: Option<i64>,
    pub restarts: Option<u64>,
    pub mode: String,
    pub version: Option<String>,
    pub script: Option<String>,
}

pub fn pm2() -> Cmd {
    Cmd::script(RUN)
}

/// Only named fields are copied: the raw list includes every app's environment variables.
pub fn parse(out: &str) -> Result<Vec<App>> {
    // Update notices may be printed before the JSON.
    let start = out
        .match_indices('[')
        .map(|(i, _)| i)
        .find(|&i| out[i + 1..].trim_start().starts_with(['{', ']']))
        .ok_or_else(|| AppError::remote("PM2 did not return a list"))?;
    let mut de = serde_json::Deserializer::from_str(&out[start..]).into_iter::<Vec<Value>>();
    let list =
        de.next().and_then(|r| r.ok()).ok_or_else(|| AppError::remote("PM2 returned a list that could not be read"))?;
    Ok(list
        .iter()
        .filter_map(|v| {
            let env = &v["pm2_env"];
            let online = env["status"] == "online";
            Some(App {
                id: v["pm_id"].as_u64()? as u32,
                name: v["name"].as_str().unwrap_or("").into(),
                status: env["status"].as_str().unwrap_or("unknown").into(),
                pid: v["pid"].as_u64().filter(|p| *p > 0).map(|p| p as u32),
                cpu: v["monit"]["cpu"].as_f64().filter(|_| online),
                memory: v["monit"]["memory"].as_u64().filter(|_| online),
                started_at: env["pm_uptime"].as_i64().filter(|_| online),
                restarts: env["restart_time"].as_u64(),
                mode: env["exec_mode"].as_str().unwrap_or("").trim_end_matches("_mode").into(),
                version: env["version"].as_str().filter(|v| *v != "N/A").map(Into::into),
                script: env["pm_exec_path"].as_str().map(Into::into),
            })
        })
        .collect())
}

fn explain(code: Option<u32>) -> Option<AppError> {
    match code {
        Some(44) => Some(AppError::new(ErrorKind::Unsupported, "PM2 is not installed for this user")),
        Some(45) => {
            Some(AppError::new(ErrorKind::Unsupported, "PM2 is installed, but it is not running for this user"))
        }
        _ => None,
    }
}

pub async fn list(s: &Session) -> Result<Vec<App>> {
    let out = s.exec(&pm2().lit("jlist")).await?;
    if let Some(e) = explain(out.code) {
        return Err(e);
    }
    parse(&out.check()?.text())
}

pub async fn action(s: &Session, id: u32, action: &str) -> Result<()> {
    let action = match action {
        "start" => "start",
        "stop" => "stop",
        "restart" => "restart",
        "reload" => "reload",
        _ => return Err(AppError::validation("Unsupported PM2 action")),
    };
    let out = s.exec(&pm2().lit(action).arg(&id.to_string())?).await?;
    if let Some(e) = explain(out.code) {
        return Err(e);
    }
    out.check().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_named_fields_only() {
        let raw = r#"
[PM2] Notice: update available
>>>> In-memory PM2 is out-of-date
[{"pid":321,"name":"api","pm_id":0,"monit":{"memory":1048576,"cpu":2.5},"pm2_env":{"status":"online","pm_uptime":1700000000000,"restart_time":3,"exec_mode":"cluster_mode","version":"1.2.0","DB_PASSWORD":"hunter2","env":{"DB_PASSWORD":"hunter2"}}},
 {"pid":0,"name":"job","pm_id":1,"monit":{"memory":0,"cpu":0},"pm2_env":{"status":"stopped","restart_time":0,"exec_mode":"fork_mode","version":"N/A"}}]
"#;
        let apps = parse(raw).unwrap();
        assert_eq!((apps[0].cpu, apps[0].restarts, apps[0].mode.as_str()), (Some(2.5), Some(3), "cluster"));
        assert_eq!((apps[1].pid, apps[1].cpu, apps[1].started_at), (None, None, None));
        assert!(!serde_json::to_string(&apps).unwrap().contains("hunter2"));
        assert!(parse("[]").unwrap().is_empty());
        assert!(parse("command failed").is_err());
    }
}
