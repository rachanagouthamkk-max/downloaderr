//! Refresh tokens live in the operating system's credential storage:
//! macOS Keychain or Windows Credential Manager. Never in SQLite or logs.

use std::collections::HashMap;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

const SERVICE: &str = "com.downloaderr.desktop";
/// Windows Credential Manager limits a secret to 2560 bytes (stored as
/// UTF-16), so long Microsoft refresh tokens are split into chunks.
const CHUNK_CHARS: usize = 1000;

pub struct KeyringStore;

impl KeyringStore {
    pub fn new() -> Self {
        KeyringStore
    }

    fn entry(user: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, user).map_err(|e| e.to_string())
    }

    fn read(user: &str) -> Result<Option<String>, String> {
        match Self::entry(user)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn remove(user: &str) -> Result<(), String> {
        match Self::entry(user)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStore for KeyringStore {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.delete(key)?;
        let chars: Vec<char> = value.chars().collect();
        let chunks: Vec<String> = chars.chunks(CHUNK_CHARS).map(|c| c.iter().collect()).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            Self::entry(&format!("{key}#{i}"))?
                .set_password(chunk)
                .map_err(|e| e.to_string())?;
        }
        Self::entry(key)?
            .set_password(&format!("chunks:{}", chunks.len()))
            .map_err(|e| e.to_string())
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let Some(header) = Self::read(key)? else {
            return Ok(None);
        };
        let Some(n) = header.strip_prefix("chunks:").and_then(|n| n.parse::<usize>().ok()) else {
            return Ok(Some(header));
        };
        let mut out = String::new();
        for i in 0..n {
            match Self::read(&format!("{key}#{i}"))? {
                Some(part) => out.push_str(&part),
                None => return Ok(None),
            }
        }
        Ok(Some(out))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        if let Some(header) = Self::read(key)? {
            if let Some(n) = header.strip_prefix("chunks:").and_then(|n| n.parse::<usize>().ok()) {
                for i in 0..n {
                    Self::remove(&format!("{key}#{i}"))?;
                }
            }
        }
        Self::remove(key)
    }
}

/// In-memory store for tests and for platforms without a credential store.
#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<HashMap<String, String>>,
}

impl SecretStore for MemoryStore {
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.map
            .lock()
            .map_err(|e| e.to_string())?
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock().map_err(|e| e.to_string())?.get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.map.lock().map_err(|e| e.to_string())?.remove(key);
        Ok(())
    }
}
