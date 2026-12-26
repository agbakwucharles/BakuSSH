//! systemd service management.

use crate::{
    error::{AppError, ErrorKind, Result},
    ssh::{Cmd, Session},
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Service {
    pub unit: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    /// enabled, disabled, static, masked... `None` when the unit has no file.
    pub enabled: Option<String>,
    pub description: String,
}

pub fn validate_unit(unit: &str) -> Result<()> {
    let ok = unit.len() <= 255
        && unit.ends_with(".service")
        && !unit.starts_with(['-', '.'])
        && unit.bytes().all(|b| b.is_ascii_alphanumeric() || b":_.\\@-".contains(&b));
    if ok { Ok(()) } else { Err(AppError::validation("Invalid service name")) }
}

pub fn parse(units: &str, files: &str) -> Vec<Service> {
    let mut map: BTreeMap<String, Service> = BTreeMap::new();
    for l in files.lines() {
        let mut f = l.split_whitespace();
        let (Some(unit), Some(state)) = (f.next(), f.next()) else { continue };
        // "name@.service" is a template and cannot be started by itself.
        if !unit.ends_with(".service") || unit.contains("@.") {
            continue;
        }
        map.insert(
            unit.into(),
            Service {
                unit: unit.into(),
                load: "not loaded".into(),
                active: "inactive".into(),
                sub: "dead".into(),
                enabled: Some(state.into()),
                description: String::new(),
            },
        );
    }
    for l in units.lines() {
        // Old systemd versions put a bullet in front of failed units even with --plain.
        let l = l.trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
        let mut f = l.split_whitespace();
        let (Some(unit), Some(load), Some(active), Some(sub)) = (f.next(), f.next(), f.next(), f.next()) else {
            continue;
        };
        if !unit.ends_with(".service") {
            continue;
        }
        let enabled = map.get(unit).and_then(|s| s.enabled.clone());
        map.insert(
            unit.into(),
            Service {
                unit: unit.into(),
                load: load.into(),
                active: active.into(),
                sub: sub.into(),
                enabled,
                description: f.collect::<Vec<_>>().join(" "),
            },
        );
    }
    map.into_values().collect()
}

pub async fn list(s: &Session) -> Result<Vec<Service>> {
    let out = s
        .exec_script(
            "LC_ALL=C; export LC_ALL\n[ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1 || exit 44\n\
             systemctl list-units --type=service --all --no-legend --no-pager --plain --full || exit 1\n\
             echo @@files\nsystemctl list-unit-files --type=service --no-legend --no-pager --full\nexit 0\n",
        )
        .await?;
    if out.code == Some(44) {
        return Err(AppError::new(ErrorKind::Unsupported, "This server does not use systemd"));
    }
    let text = out.check()?.text();
    let (units, files) = text.split_once("@@files").unwrap_or((&text, ""));
    Ok(parse(units, files))
}

pub async fn details(s: &Session, unit: &str) -> Result<BTreeMap<String, String>> {
    validate_unit(unit)?;
    let cmd = Cmd::new("systemctl")
        .lit("show")
        .lit("--no-pager")
        .lit("--property=Id,Description,LoadState,ActiveState,SubState,UnitFileState,FragmentPath,MainPID,ExecMainStatus,Result,NRestarts,MemoryCurrent,TasksCurrent,ActiveEnterTimestamp,InactiveEnterTimestamp,User,Restart,Documentation,After,Wants,Requires")
        .lit("--")
        .arg(unit)?;
    Ok(s.exec(&cmd)
        .await?
        .check()?
        .text()
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(_, v)| !v.is_empty() && *v != "[not set]")
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect())
}

pub fn action_cmd(unit: &str, action: &str) -> Result<Cmd> {
    validate_unit(unit)?;
    let action = match action {
        "start" => "start",
        "stop" => "stop",
        "restart" => "restart",
        "enable" => "enable",
        "disable" => "disable",
        _ => return Err(AppError::validation("Unsupported service action")),
    };
    // Without this flag systemctl could wait forever for a password on a terminal we don't have.
    Cmd::new("systemctl").lit("--no-ask-password").lit(action).lit("--").arg(unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_units_with_unit_files() {
        let s = parse(
            "nginx.service loaded active running A high performance web server\n● bad.service loaded failed failed Broken\nghost.service not-found inactive dead ghost.service\n",
            "\nnginx.service enabled enabled\nidle.service disabled disabled\ngetty@.service enabled enabled\nbad.service static -\n",
        );
        let get = |u: &str| s.iter().find(|x| x.unit == u).unwrap();
        assert_eq!(s.len(), 4);
        assert_eq!(get("nginx.service").enabled.as_deref(), Some("enabled"));
        assert_eq!(get("nginx.service").description, "A high performance web server");
        assert_eq!(get("bad.service").active, "failed");
        assert_eq!(get("idle.service").active, "inactive");
        assert_eq!(get("ghost.service").enabled, None);
    }

    #[test]
    fn unit_names_cannot_carry_options_or_shell() {
        for bad in ["--all.service", "a;id.service", "a b.service", "x.socket", "$(id).service", ""] {
            assert!(action_cmd(bad, "stop").is_err(), "{bad}");
        }
        assert!(action_cmd("a.service", "mask").is_err());
        let c = action_cmd(r"dev-disk\x2d1@a.service", "restart").unwrap();
        assert!(c.as_str().starts_with("systemctl --no-ask-password restart -- "));
    }
}
