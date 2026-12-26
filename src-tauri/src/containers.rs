//! Docker and Podman through their command-line tools.

use crate::{
    error::{AppError, ErrorKind, Result},
    ssh::{Cmd, Session, exec::Output},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Docker,
    Podman,
}

impl Engine {
    pub fn cmd(self) -> Cmd {
        Cmd::new(match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        })
    }
}

#[derive(Debug, Serialize)]
pub struct EngineInfo {
    pub engine: Engine,
    pub version: Option<String>,
    /// Why the engine cannot be used, for example missing permissions on the socket.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub ports: String,
    pub project: Option<String>,
    pub service: Option<String>,
    pub compose_file: Option<String>,
}

pub fn validate_ref(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= 255
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if ok { Ok(()) } else { Err(AppError::validation("Invalid container reference")) }
}

/// Docker prints one JSON object per line and Podman an array. Accept either.
pub fn parse_json(text: &str) -> Vec<Value> {
    let t = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return match v {
            Value::Array(a) => a,
            Value::Null => vec![],
            o => vec![o],
        };
    }
    t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

fn text(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| match &v[*k] {
            Value::String(s) if !s.is_empty() => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            Value::Array(a) => a.first().and_then(|x| x.as_str()).map(Into::into),
            _ => None,
        })
        .unwrap_or_default()
}

fn label(v: &Value, key: &str) -> Option<String> {
    match &v["Labels"] {
        Value::Object(m) => m.get(key)?.as_str().map(Into::into),
        Value::String(s) => s.split(',').find_map(|p| p.strip_prefix(key)?.strip_prefix('=')).map(Into::into),
        _ => None,
    }
}

fn ports(v: &Value) -> String {
    match &v["Ports"] {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|p| {
                let host = text(p, &["host_ip"]);
                let host = if host.is_empty() { "0.0.0.0".into() } else { host };
                format!("{host}:{}->{}/{}", p["host_port"], p["container_port"], text(p, &["protocol"]))
            })
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

pub fn parse_containers(out: &str) -> Vec<Container> {
    parse_json(out)
        .iter()
        .map(|v| Container {
            id: text(v, &["ID", "Id"]),
            name: text(v, &["Names", "Name"]),
            image: text(v, &["Image"]),
            state: text(v, &["State"]).to_lowercase(),
            status: text(v, &["Status"]),
            ports: ports(v),
            project: label(v, "com.docker.compose.project"),
            service: label(v, "com.docker.compose.service"),
            compose_file: label(v, "com.docker.compose.project.config_files"),
        })
        .filter(|c| !c.id.is_empty())
        .collect()
}

fn friendly(e: AppError) -> AppError {
    if e.message.contains("docker.sock") && e.message.to_lowercase().contains("permission denied") {
        return AppError::new(
            ErrorKind::PrivilegeRequired,
            "This user may not access Docker. Use sudo, or add the user to the docker group on the server.",
        );
    }
    e
}

async fn run(s: &Session, cmd: Cmd, elevate: bool) -> Result<Output> {
    s.exec_admin(cmd, elevate).await.map_err(friendly)
}

pub async fn detect(s: &Session, elevate: bool) -> Result<Vec<EngineInfo>> {
    let found = s
        .exec_script("for e in docker podman; do command -v $e >/dev/null 2>&1 && echo $e; done; exit 0")
        .await?
        .text();
    let mut out = Vec::new();
    for engine in [Engine::Docker, Engine::Podman] {
        let name = if engine == Engine::Docker { "docker" } else { "podman" };
        if !found.lines().any(|l| l.trim() == name) {
            continue;
        }
        let cmd = match engine {
            Engine::Docker => engine.cmd().lit("version").lit("--format").lit("{{.Server.Version}}"),
            Engine::Podman => engine.cmd().lit("version").lit("--format").lit("{{.Client.Version}}"),
        };
        out.push(match run(s, cmd, elevate).await {
            Ok(o) => {
                let v = o.text().trim().to_string();
                // Fedora's podman-docker package installs a `docker` that is really Podman.
                let shim = engine == Engine::Docker && o.err_text().contains("Emulate Docker CLI using podman");
                if shim {
                    continue;
                }
                EngineInfo { engine, version: Some(v), error: None }
            }
            Err(e) if e.kind == ErrorKind::Cancelled => return Err(e),
            Err(e) => EngineInfo { engine, version: None, error: Some(e.message) },
        });
    }
    Ok(out)
}

fn json_format(engine: Engine, cmd: Cmd) -> Cmd {
    match engine {
        Engine::Docker => cmd.lit("--format").lit("{{json .}}"),
        Engine::Podman => cmd.lit("--format").lit("json"),
    }
}

pub async fn list(s: &Session, engine: Engine, elevate: bool) -> Result<Vec<Container>> {
    let cmd = json_format(engine, engine.cmd().lit("ps").lit("--all").lit("--no-trunc"));
    Ok(parse_containers(&run(s, cmd, elevate).await?.text()))
}

/// Images, volumes, networks and stats, normalised to the columns the UI shows.
pub async fn resources(s: &Session, engine: Engine, kind: &str, elevate: bool) -> Result<Vec<Value>> {
    let base = engine.cmd();
    let cmd = match kind {
        "images" => base.lit("images"),
        "volumes" => base.lit("volume").lit("ls"),
        "networks" => base.lit("network").lit("ls"),
        "stats" => base.lit("stats").lit("--no-stream"),
        _ => return Err(AppError::validation("Unknown resource type")),
    };
    let out = run(s, json_format(engine, cmd), elevate).await?.text();
    Ok(parse_json(&out).iter().map(|v| normalise(kind, v)).collect())
}

pub fn normalise(kind: &str, v: &Value) -> Value {
    use serde_json::json;
    match kind {
        "images" => {
            // Podman lists full names; Docker splits repository and tag.
            let repo = text(v, &["Repository"]);
            let name =
                if repo.is_empty() { text(v, &["Names", "RepoTags"]) } else { format!("{repo}:{}", text(v, &["Tag"])) };
            json!({ "id": text(v, &["ID", "Id"]), "name": if name.is_empty() { "<none>".into() } else { name },
                    "size": text(v, &["Size"]), "created": text(v, &["CreatedSince", "CreatedAt", "Created"]) })
        }
        "volumes" => {
            json!({ "name": text(v, &["Name"]), "driver": text(v, &["Driver"]), "mount": text(v, &["Mountpoint"]) })
        }
        "networks" => json!({ "id": text(v, &["ID", "id"]), "name": text(v, &["Name", "name"]),
                              "driver": text(v, &["Driver", "driver"]), "scope": text(v, &["Scope"]) }),
        _ => json!({ "id": text(v, &["ID", "id", "ContainerID"]), "name": text(v, &["Name", "name"]),
                     "cpu": text(v, &["CPUPerc", "cpu_percent", "CPU"]), "memory": text(v, &["MemUsage", "mem_usage"]),
                     "memoryPercent": text(v, &["MemPerc", "mem_percent"]), "net": text(v, &["NetIO", "net_io"]),
                     "block": text(v, &["BlockIO", "block_io"]), "pids": text(v, &["PIDs", "pids"]) }),
    }
}

/// Inspect output with environment values hidden: they often hold credentials.
pub async fn inspect(s: &Session, engine: Engine, id: &str, elevate: bool) -> Result<Value> {
    validate_ref(id)?;
    let cmd = engine.cmd().lit("container").lit("inspect").arg(id)?;
    let out = run(s, cmd, elevate).await?.text();
    let mut v = parse_json(&out).into_iter().next().ok_or_else(|| AppError::not_found("Container not found"))?;
    mask_env(&mut v);
    Ok(v)
}

pub fn mask_env(v: &mut Value) {
    if let Some(env) = v.pointer_mut("/Config/Env").and_then(Value::as_array_mut) {
        for e in env {
            if let Some((k, _)) = e.as_str().and_then(|s| s.split_once('=')) {
                *e = Value::String(format!("{k}=••••••"));
            }
        }
    }
}

pub fn action_cmd(engine: Engine, id: &str, action: &str) -> Result<Cmd> {
    validate_ref(id)?;
    let c = engine.cmd();
    match action {
        "start" => c.lit("start"),
        "stop" => c.lit("stop"),
        "restart" => c.lit("restart"),
        // No --force: a running container has to be stopped first.
        "remove" => c.lit("rm"),
        _ => return Err(AppError::validation("Unsupported container action")),
    }
    .arg(id)
}

pub async fn action(s: &Session, engine: Engine, id: &str, action: &str, elevate: bool) -> Result<()> {
    run(s, action_cmd(engine, id, action)?, elevate).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_docker_and_podman_output() {
        let docker = r#"{"ID":"abc","Names":"web","Image":"nginx","State":"running","Status":"Up 2 hours","Ports":"0.0.0.0:80->80/tcp","Labels":"a=b,com.docker.compose.project=shop,com.docker.compose.service=web"}
{"ID":"def","Names":"db","Image":"pg","State":"exited","Status":"Exited (0)","Ports":"","Labels":""}"#;
        let c = parse_containers(docker);
        assert_eq!((c.len(), c[0].project.as_deref(), c[1].project.as_deref()), (2, Some("shop"), None));
        let podman = r#"[{"Id":"abc","Names":["web"],"Image":"docker.io/nginx","State":"running","Status":"Up 2 hours","Ports":[{"host_ip":"","container_port":80,"host_port":8080,"range":1,"protocol":"tcp"}],"Labels":{"com.docker.compose.project":"shop"}}]"#;
        let p = parse_containers(podman);
        assert_eq!((p[0].name.as_str(), p[0].ports.as_str()), ("web", "0.0.0.0:8080->80/tcp"));
        assert_eq!(p[0].project.as_deref(), Some("shop"));
        assert!(parse_containers("").is_empty() && parse_containers("null").is_empty());
    }

    #[test]
    fn environment_values_are_masked() {
        let mut v = serde_json::json!({"Config":{"Env":["DB_PASSWORD=hunter2","PATH=/bin"]}});
        mask_env(&mut v);
        assert!(!v.to_string().contains("hunter2") && v.to_string().contains("DB_PASSWORD"));
    }

    #[test]
    fn references_are_validated() {
        for bad in ["", "-f", "a b", "a;id", "../x", "$(id)"] {
            assert!(action_cmd(Engine::Docker, bad, "stop").is_err());
        }
        assert!(action_cmd(Engine::Docker, "a", "kill").is_err());
        assert_eq!(action_cmd(Engine::Podman, "my_app-1", "remove").unwrap().as_str(), "podman rm my_app-1");
    }
}
