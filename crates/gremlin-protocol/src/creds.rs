/*
######################################################
||                                                  ||
||  File:     creds.rs                              ||
||  Abstract: Encrypted player.hash store.          ||
||  Date:     12/11/2026                            ||
||  Author:   Humiditron and Gemini                 ||
||                                                  ||
######################################################
*/

//! Encrypted `player.hash` (`WGPH1:`) credential persistence and environment resolution.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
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
    let mut offset = 0usize;
    while offset < input.len() {
        let mut h = Sha256::new();
        h.update(secret);
        h.update(salt);
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        let take = (input.len() - offset).min(block.len());
        for i in 0..take {
            out.push(input[offset + i] ^ block[i]);
        }
        offset += take;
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

/// Encrypts and writes Pandora credentials to `<data_dir>/player.hash`.
///
/// # Errors
///
/// Returns [`CredsError`] if `data_dir` cannot be created, JSON serialization fails,
/// or `player.hash` cannot be written.
pub fn save_player_hash(data_dir: &Path, username: &str, password: &str) -> Result<(), CredsError> {
    fs::create_dir_all(data_dir).map_err(|source| CredsError::CreateDir {
        path: data_dir.display().to_string(),
        source,
    })?;
    let path = data_dir.join("player.hash");
    let creds = StoredCreds {
        username: username.trim().to_string(),
        password: password.to_string(),
    };
    let json = serde_json::to_vec(&creds)?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut salt_h = Sha256::new();
    salt_h.update(nanos.to_le_bytes());
    salt_h.update(std::process::id().to_le_bytes());
    let salt_full = salt_h.finalize();
    let salt = &salt_full[..16];

    let secret = machine_secret();
    let cipher = keystream_xor(&secret, salt, &json);
    let mac = compute_mac(&secret, salt, &cipher);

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

/// Loads and verifies `<data_dir>/player.hash`, returning empty credentials if missing or invalid.
#[must_use]
pub fn load_player_hash(data_dir: &Path) -> StoredCreds {
    let path = data_dir.join("player.hash");
    let Ok(raw) = fs::read_to_string(&path) else {
        return StoredCreds::default();
    };
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 4 || parts[0] != HASH_PREFIX {
        return StoredCreds::default();
    }
    let Ok(salt) = hex::decode(parts[1]) else {
        return StoredCreds::default();
    };
    let Ok(cipher) = hex::decode(parts[2]) else {
        return StoredCreds::default();
    };
    let secret = machine_secret();
    if compute_mac(&secret, &salt, &cipher) != parts[3] {
        return StoredCreds::default();
    }
    let plain = keystream_xor(&secret, &salt, &cipher);
    serde_json::from_slice(&plain).unwrap_or_default()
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

    #[allow(clippy::pedantic, clippy::nursery)]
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
        }
    }
}
