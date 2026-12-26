/*
######################################################
||                                                  ||
||  File:       creds.rs                            ||
||  Abstract:   Encrypted player.hash store.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Encrypted `player.hash` (`WGPH1:`) credential persistence and environment resolution.

use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const HASH_PREFIX: &str = "WGPH1";

/// Errors returned when reading or writing encrypted `player.hash` credentials.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CredsError {
    /// Failed to create the parent directory for `player.hash`.
    #[error("failed to create credentials directory {path}: {source}")]
    CreateDir {
        /// Directory path that could not be created.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Failed to serialize credentials to JSON.
    #[error("failed to serialize credentials: {0}")]
    Serialize(#[from] serde_json::Error),
    /// Failed to write the encrypted `player.hash` file.
    #[error("failed to write credentials file {path}: {source}")]
    WriteFile {
        /// File path that could not be written.
        path: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

/// Decrypted Pandora credentials stored in `player.hash`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StoredCreds {
    /// Account username or email address.
    pub username: String,
    /// Account password.
    pub password: String,
}

/// Decrypted remote LLM API keys stored in `api_keys.hash`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StoredApiKeys {
    /// Google Gemini API key.
    #[serde(default)]
    pub gemini: String,
    /// `OpenRouter` API key.
    #[serde(default)]
    pub openrouter: String,
    /// Agnes / custom OpenAI-compatible API key.
    #[serde(default)]
    pub agnes: String,
}

impl StoredApiKeys {
    /// Returns `true` when all stored API key fields are empty or whitespace-only.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.gemini.trim().is_empty()
            && self.openrouter.trim().is_empty()
            && self.agnes.trim().is_empty()
    }
}

fn machine_secret() -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"word-gremlin-player-hash-v1:");
    for var in ["COMPUTERNAME", "HOSTNAME", "USERNAME", "USER"] {
        if let Ok(val) = std::env::var(var) {
            h.update(val.as_bytes());
        }
        h.update(b":");
    }
    h.finalize().to_vec()
}

fn keystream_xor(secret: &[u8], salt: &[u8], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut counter: u32 = 0;
    for chunk in input.chunks(32) {
        let mut h = Sha256::new();
        h.update(secret);
        h.update(salt);
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        for (&byte, &mask) in chunk.iter().zip(block.iter()) {
            out.push(byte ^ mask);
        }
        counter = counter.wrapping_add(1);
    }
    out
}

fn compute_mac(secret: &[u8], salt: &[u8], cipher: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"mac:");
    h.update(secret);
    h.update(salt);
    h.update(cipher);
    hex::encode(h.finalize())
}

fn save_encrypted_json<T: Serialize>(
    data_dir: &Path,
    filename: &str,
    value: &T,
) -> Result<(), CredsError> {
    fs::create_dir_all(data_dir).map_err(|source| CredsError::CreateDir {
        path: data_dir.display().to_string(),
        source,
    })?;
    let path = data_dir.join(filename);
    let json = serde_json::to_vec(value)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut salt_h = Sha256::new();
    salt_h.update(nanos.to_le_bytes());
    salt_h.update(std::process::id().to_le_bytes());
    salt_h.update(filename.as_bytes());
    let salt_full = salt_h.finalize();
    let mut salt = [0u8; 16];
    for (dst, &src) in salt.iter_mut().zip(salt_full.iter()) {
        *dst = src;
    }

    let secret = machine_secret();
    let cipher = keystream_xor(&secret, &salt, &json);
    let mac = compute_mac(&secret, &salt, &cipher);

    let line = format!(
        "{HASH_PREFIX}:{}:{}:{}",
        hex::encode(salt),
        hex::encode(&cipher),
        mac
    );
    fs::write(&path, line).map_err(|source| CredsError::WriteFile {
        path: path.display().to_string(),
        source,
    })
}

fn load_encrypted_json<T>(data_dir: &Path, filename: &str) -> T
where
    T: for<'de> Deserialize<'de> + Default,
{
    let path = data_dir.join(filename);
    let Ok(raw) = fs::read_to_string(&path) else {
        return T::default();
    };
    let parts: Vec<&str> = raw.trim().split(':').collect();
    let [prefix, salt_hex, cipher_hex, mac_hex] = parts.as_slice() else {
        return T::default();
    };
    if *prefix != HASH_PREFIX {
        return T::default();
    }
    let Ok(salt) = hex::decode(salt_hex) else {
        return T::default();
    };
    let Ok(cipher) = hex::decode(cipher_hex) else {
        return T::default();
    };
    let secret = machine_secret();
    if compute_mac(&secret, &salt, &cipher) != *mac_hex {
        return T::default();
    }
    let plain = keystream_xor(&secret, &salt, &cipher);
    serde_json::from_slice(&plain).unwrap_or_default()
}

/// Encrypts and writes Pandora credentials to `<data_dir>/player.hash`.
///
/// # Errors
///
/// Returns [`CredsError`] if `data_dir` cannot be created, JSON serialization fails,
/// or `player.hash` cannot be written.
pub fn save_player_hash(data_dir: &Path, username: &str, password: &str) -> Result<(), CredsError> {
    let creds = StoredCreds {
        username: username.trim().to_string(),
        password: password.to_string(),
    };
    save_encrypted_json(data_dir, "player.hash", &creds)
}

/// Loads and verifies `<data_dir>/player.hash`, returning empty credentials if missing or invalid.
#[must_use]
pub fn load_player_hash(data_dir: &Path) -> StoredCreds {
    load_encrypted_json(data_dir, "player.hash")
}

/// Encrypts and writes remote LLM API keys to `<data_dir>/api_keys.hash`.
///
/// Removes `<data_dir>/api_keys.hash` if all keys are empty.
///
/// # Errors
///
/// Returns [`CredsError`] if `data_dir` cannot be created, JSON serialization fails,
/// or `api_keys.hash` cannot be written or removed.
pub fn save_api_keys_hash(data_dir: &Path, keys: &StoredApiKeys) -> Result<(), CredsError> {
    let cleaned = StoredApiKeys {
        gemini: keys.gemini.trim().to_string(),
        openrouter: keys.openrouter.trim().to_string(),
        agnes: keys.agnes.trim().to_string(),
    };
    if cleaned.is_empty() {
        let path = data_dir.join("api_keys.hash");
        if path.exists() {
            fs::remove_file(&path).map_err(|source| CredsError::WriteFile {
                path: path.display().to_string(),
                source,
            })?;
        }
        return Ok(());
    }
    save_encrypted_json(data_dir, "api_keys.hash", &cleaned)
}

/// Loads and verifies `<data_dir>/api_keys.hash`, returning empty keys if missing or invalid.
#[must_use]
pub fn load_api_keys_hash(data_dir: &Path) -> StoredApiKeys {
    load_encrypted_json(data_dir, "api_keys.hash")
}

/// Resolves effective Pandora credentials with `PANDORA_USER` / `PANDORA_PASSWORD` env precedence.
#[must_use]
pub fn resolve_credentials(data_dir: &Path) -> (String, String, bool, bool) {
    let stored = load_player_hash(data_dir);
    let env_user = std::env::var("PANDORA_USER")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let env_pass = std::env::var("PANDORA_PASSWORD")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let has_env_user = env_user.is_some();
    let has_env_pass = env_pass.is_some();
    (
        env_user.unwrap_or(stored.username),
        env_pass.unwrap_or(stored.password),
        has_env_user,
        has_env_pass,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn round_trip_player_hash() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("wg_creds_test_{nanos}"));
        save_player_hash(&dir, "alice@example.com", "s3cr3t!").unwrap();
        let raw = std::fs::read_to_string(dir.join("player.hash")).unwrap();
        assert!(!raw.contains("alice@example.com"));
        assert!(!raw.contains("s3cr3t!"));
        let loaded = load_player_hash(&dir);
        assert_eq!(loaded.username, "alice@example.com");
        assert_eq!(loaded.password, "s3cr3t!");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trip_and_clear_api_keys_hash() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let keys = StoredApiKeys {
            gemini: "AIza-test-secret".to_string(),
            openrouter: "sk-or-v1-secret".to_string(),
            agnes: "ag-key-secret".to_string(),
        };
        save_api_keys_hash(dir.path(), &keys).expect("save api keys");
        let raw = std::fs::read_to_string(dir.path().join("api_keys.hash")).expect("read hash");
        assert!(raw.starts_with("WGPH1:"));
        assert!(!raw.contains("AIza-test-secret"));
        assert!(!raw.contains("sk-or-v1-secret"));
        assert!(!raw.contains("ag-key-secret"));

        let loaded = load_api_keys_hash(dir.path());
        assert_eq!(loaded, keys);

        save_api_keys_hash(dir.path(), &StoredApiKeys::default()).expect("clear api keys");
        assert!(!dir.path().join("api_keys.hash").exists());
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;
        use tempfile::TempDir;

        proptest! {
            #[test]
            fn prop_player_hash_utf8_round_trip(
                user in ".*",
                pass in ".*",
            ) {
                let dir = TempDir::new().expect("tempdir");
                save_player_hash(dir.path(), &user, &pass).expect("save_player_hash");
                let loaded = load_player_hash(dir.path());
                prop_assert_eq!(loaded.username, user.trim());
                prop_assert_eq!(loaded.password, pass);
            }

            #[test]
            fn prop_api_keys_hash_utf8_round_trip(
                gemini in ".*",
                openrouter in ".*",
                agnes in ".*",
            ) {
                let dir = TempDir::new().expect("tempdir");
                let keys = StoredApiKeys { gemini, openrouter, agnes };
                save_api_keys_hash(dir.path(), &keys).expect("save_api_keys_hash");
                let loaded = load_api_keys_hash(dir.path());
                prop_assert_eq!(loaded.gemini, keys.gemini.trim());
                prop_assert_eq!(loaded.openrouter, keys.openrouter.trim());
                prop_assert_eq!(loaded.agnes, keys.agnes.trim());
            }
        }
    }
}
