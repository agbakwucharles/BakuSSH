//! Credential storage. Secrets only ever live in the OS keychain (macOS Keychain, Windows
//! Credential Manager, Linux Secret Service) or in zeroizing memory for a live session.

use crate::error::{AppError, ErrorKind, Result};
use std::{collections::HashMap, sync::Mutex};
use zeroize::Zeroizing;

pub type Secret = Zeroizing<String>;

const SERVICE: &str = "app.techwithbaku.bakussh";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Password,
    Passphrase,
}

impl SecretKind {
    fn suffix(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Passphrase => "passphrase",
        }
    }
}

fn account(connection_id: &str, kind: SecretKind) -> String {
    format!("{connection_id}:{}", kind.suffix())
}

/// Calls may block on the OS, so async code goes through `spawn_blocking`.
pub trait SecretStore: Send + Sync {
    fn get(&self, connection_id: &str, kind: SecretKind) -> Result<Option<Secret>>;
    fn set(&self, connection_id: &str, kind: SecretKind, value: &str) -> Result<()>;
    fn delete(&self, connection_id: &str, kind: SecretKind) -> Result<()>;
}

pub struct KeyringStore;

fn keyring_err(e: impl std::fmt::Display) -> AppError {
    AppError::new(ErrorKind::Credentials, format!("The system credential store is unavailable: {e}"))
}

impl KeyringStore {
    fn entry(id: &str, kind: SecretKind) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, &account(id, kind)).map_err(keyring_err)
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, id: &str, kind: SecretKind) -> Result<Option<Secret>> {
        match Self::entry(id, kind)?.get_password() {
            Ok(p) => Ok(Some(Zeroizing::new(p))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(keyring_err(e)),
        }
    }
    fn set(&self, id: &str, kind: SecretKind, value: &str) -> Result<()> {
        Self::entry(id, kind)?.set_password(value).map_err(keyring_err)
    }
    fn delete(&self, id: &str, kind: SecretKind) -> Result<()> {
        match Self::entry(id, kind)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(keyring_err(e)),
        }
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, Secret>>);

impl SecretStore for MemoryStore {
    fn get(&self, id: &str, kind: SecretKind) -> Result<Option<Secret>> {
        Ok(self.0.lock().unwrap().get(&account(id, kind)).cloned())
    }
    fn set(&self, id: &str, kind: SecretKind, value: &str) -> Result<()> {
        self.0.lock().unwrap().insert(account(id, kind), Zeroizing::new(value.into()));
        Ok(())
    }
    fn delete(&self, id: &str, kind: SecretKind) -> Result<()> {
        self.0.lock().unwrap().remove(&account(id, kind));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_passphrase_are_separate() {
        let s = MemoryStore::default();
        s.set("a", SecretKind::Password, "pw").unwrap();
        assert!(s.get("a", SecretKind::Passphrase).unwrap().is_none());
        assert_eq!(&**s.get("a", SecretKind::Password).unwrap().unwrap(), "pw");
        s.delete("a", SecretKind::Password).unwrap();
        assert!(s.get("a", SecretKind::Password).unwrap().is_none());
    }
}
