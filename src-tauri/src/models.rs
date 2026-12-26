use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Password,
    Key,
    Agent,
}

impl AuthType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Key => "key",
            Self::Agent => "agent",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "key" => Self::Key,
            "agent" => Self::Agent,
            _ => Self::Password,
        }
    }
}

/// A saved connection. Never carries secrets: those live in the OS credential store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Connection {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_type: AuthType,
    #[serde(default)]
    pub key_path: Option<String>,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub jump_id: Option<String>,
    #[serde(default)]
    pub keepalive_secs: Option<u32>,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    #[serde(default)]
    pub auto_reconnect: bool,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub last_connected_at: Option<i64>,
}

impl Connection {
    pub fn validate(&self) -> crate::error::Result<()> {
        use crate::error::AppError;
        validate_host(&self.host)?;
        if self.port == 0 {
            return Err(AppError::validation("Port must be between 1 and 65535"));
        }
        if self.username.is_empty() || self.username.len() > 256 || self.username.chars().any(|c| c.is_control()) {
            return Err(AppError::validation("A valid username is required"));
        }
        if self.auth_type == AuthType::Key && self.key_path.as_deref().unwrap_or("").is_empty() {
            return Err(AppError::validation("Choose a private key file"));
        }
        if self.name.len() > 200 {
            return Err(AppError::validation("The name is too long"));
        }
        if !self.id.is_empty() && self.jump_id.as_deref() == Some(self.id.as_str()) {
            return Err(AppError::validation("A connection cannot jump through itself"));
        }
        Ok(())
    }
}

pub fn validate_host(host: &str) -> crate::error::Result<()> {
    let ok = !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
    if ok { Ok(()) } else { Err(crate::error::AppError::validation("Enter a valid hostname or IP address")) }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: i64,
    pub connection_id: Option<String>,
    pub label: String,
    pub started_at: i64,
    pub outcome: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub category: String,
    pub command: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub favorite: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelKind {
    Local,
    Remote,
    Dynamic,
}

impl TunnelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Dynamic => "dynamic",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "remote" => Self::Remote,
            "dynamic" => Self::Dynamic,
            _ => Self::Local,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub kind: TunnelKind,
    pub bind_host: String,
    pub bind_port: u16,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
}

impl Tunnel {
    pub fn validate(&self) -> crate::error::Result<()> {
        use crate::error::AppError;
        validate_host(&self.bind_host)?;
        if self.bind_port == 0 {
            return Err(AppError::validation("Listening port must be 1-65535"));
        }
        if self.kind != TunnelKind::Dynamic {
            validate_host(&self.target_host)?;
            if self.target_port == 0 {
                return Err(AppError::validation("Target port must be 1-65535"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferRecord {
    pub id: String,
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub bytes: i64,
    pub files: i64,
    pub status: String,
    pub error: Option<String>,
    pub started_at: i64,
    pub finished_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProfile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub local_path: String,
    pub remote_path: String,
    pub options: crate::sync::SyncOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHostMeta {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub added_at: i64,
    pub last_seen_at: i64,
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
