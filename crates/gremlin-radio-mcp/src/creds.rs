/*
######################################################
||                                                  ||
||  File:       creds.rs                            ||
||  Abstract:   Encrypted player.hash store.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};

const HASH_PREFIX: &str = "WGPH1";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StoredCreds {
    pub username: String,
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

#[cfg(test)]
pub fn save_player_hash(data_dir: &Path, username: &str, password: &str) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed to create {}: {e}", data_dir.display()))?;
    let path = data_dir.join("player.hash");
    let creds = StoredCreds {
        username: username.trim().to_string(),
        password: password.to_string(),
    };
    let json =
        serde_json::to_vec(&creds).map_err(|e| format!("Failed serializing credentials: {e}"))?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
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
    fs::write(&path, line).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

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
    use super::{load_player_hash, save_player_hash};
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn round_trip_player_hash() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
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
}
