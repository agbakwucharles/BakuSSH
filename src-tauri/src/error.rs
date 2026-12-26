use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    Validation,
    NotFound,
    Conflict,
    Auth,
    HostKey,
    Network,
    Timeout,
    Permission,
    PrivilegeRequired,
    Unsupported,
    Cancelled,
    Database,
    Credentials,
    Io,
    Remote,
    Internal,
}

/// The one error type that crosses the IPC boundary. Messages must never contain secrets.
#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct AppError {
    pub kind: ErrorKind,
    pub message: String,
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

impl AppError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
    pub fn validation(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Validation, m)
    }
    pub fn not_found(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::NotFound, m)
    }
    pub fn network(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Network, m)
    }
    pub fn remote(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Remote, m)
    }
    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "Cancelled")
    }
    pub fn internal(m: impl Into<String>) -> Self {
        Self::new(ErrorKind::Internal, m)
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::QueryReturnedNoRows => Self::not_found("Record not found"),
            rusqlite::Error::SqliteFailure(f, ref m) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                Self::new(
                    ErrorKind::Validation,
                    format!("Database constraint failed: {}", m.clone().unwrap_or_default()),
                )
            }
            e => Self::new(ErrorKind::Database, format!("Database error: {e}")),
        }
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        let kind = match e.kind() {
            K::NotFound => ErrorKind::NotFound,
            K::PermissionDenied => ErrorKind::Permission,
            K::AlreadyExists => ErrorKind::Conflict,
            K::TimedOut => ErrorKind::Timeout,
            _ => ErrorKind::Io,
        };
        Self::new(kind, e.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        Self::new(ErrorKind::Internal, format!("Invalid data: {e}"))
    }
}

impl From<russh::Error> for AppError {
    fn from(e: russh::Error) -> Self {
        use russh::Error as R;
        let kind = match &e {
            R::ConnectionTimeout | R::KeepaliveTimeout | R::InactivityTimeout | R::Elapsed(_) => ErrorKind::Timeout,
            R::UnknownKey | R::KeyChanged { .. } | R::WrongServerSig => ErrorKind::HostKey,
            R::NoAuthMethod | R::NotAuthenticated | R::UnsupportedAuthMethod => ErrorKind::Auth,
            R::RequestDenied | R::ChannelOpenFailure(_) => ErrorKind::Remote,
            _ => ErrorKind::Network,
        };
        let message = match &e {
            R::SendError | R::Disconnect | R::HUP => "The SSH connection was closed".to_string(),
            other => format!("SSH error: {other}"),
        };
        Self::new(kind, message)
    }
}

impl From<russh_sftp::client::error::Error> for AppError {
    fn from(e: russh_sftp::client::error::Error) -> Self {
        use russh_sftp::client::error::Error as S;
        use russh_sftp::protocol::StatusCode as C;
        match e {
            S::Status(s) => {
                let kind = match s.status_code {
                    C::NoSuchFile => ErrorKind::NotFound,
                    C::PermissionDenied => ErrorKind::Permission,
                    C::OpUnsupported => ErrorKind::Unsupported,
                    C::NoConnection | C::ConnectionLost => ErrorKind::Network,
                    _ => ErrorKind::Remote,
                };
                let detail = if s.error_message.is_empty() { s.status_code.to_string() } else { s.error_message };
                Self::new(kind, detail)
            }
            S::Timeout => Self::new(ErrorKind::Timeout, "The SFTP request timed out"),
            other => Self::new(ErrorKind::Remote, format!("SFTP error: {other}")),
        }
    }
}
