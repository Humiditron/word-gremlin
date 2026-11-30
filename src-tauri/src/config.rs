use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub ctx_size: u32,
    pub idle_unload_seconds: u64,
    pub model_filename: String,
    pub server_config_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConfig {
    pub enabled: bool,
    pub config_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub profile: String,
    pub active_skin: String,
    pub hotkey: String,
    pub clipboard_watch: bool,
    pub auto_paste_on_accept: bool,
    pub llm: LlmConfig,
    pub mcp: McpConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBackendConfig {
    pub server_exe: String,
    pub n_gpu_layers: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub active_backend: String,
    pub backends: HashMap<String, ServerBackendConfig>,
    pub models_dir: String,
}

impl ServerConfig {
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!(
                "Required server_config.json not found at {}",
                path.display()
            ));
        }
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("Failed to parse {}: {e}", path.display()))
    }

    pub fn active_backend_config(&self) -> Result<&ServerBackendConfig, String> {
        self.backends.get(&self.active_backend).ok_or_else(|| {
            let keys: Vec<&str> = self.backends.keys().map(String::as_str).collect();
            format!(
                "active_backend '{}' not found in server_config.json (available: {:?})",
                self.active_backend, keys
            )
        })
    }
}

impl AppConfig {
    /// Load configuration strictly from explicit path, `.word-gremlin/config.json`, or `config.default.json`.
    /// Fails loudly if no configuration file exists or if parsing fails.
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        if let Some(p) = path {
            if !p.is_file() {
                return Err(format!("Config file not found at {}", p.display()));
            }
            let raw = fs::read_to_string(p)
                .map_err(|e| format!("Failed to read config {}: {e}", p.display()))?;
            return serde_json::from_str(&raw)
                .map_err(|e| format!("Failed to parse config {}: {e}", p.display()));
        }

        let candidates = [
            resolve_data_dir().join("config.json"),
            resolve_repo_root().join("config.default.json"),
        ];

        for candidate in &candidates {
            if candidate.is_file() {
                let raw = fs::read_to_string(candidate)
                    .map_err(|e| format!("Failed to read config {}: {e}", candidate.display()))?;
                return serde_json::from_str(&raw)
                    .map_err(|e| format!("Failed to parse config {}: {e}", candidate.display()));
            }
        }

        Err(format!(
            "No configuration file found (checked {} and {})",
            candidates[0].display(),
            candidates[1].display()
        ))
    }
}

/// Locate the repository/portable root by walking up from current_dir or current_exe.
pub fn resolve_repo_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            if ancestor.join("config.default.json").is_file() || ancestor.join("skins").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("config.default.json").is_file() || ancestor.join("skins").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Resolve the `.word-gremlin` data directory (preferring workspace `.word-gremlin`, else `~/.word-gremlin`).
pub fn resolve_data_dir() -> PathBuf {
    let repo_data = resolve_repo_root().join(".word-gremlin");
    if repo_data.is_dir() {
        return repo_data;
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join(".word-gremlin");
    }
    repo_data
}

pub fn resolve_dict_db_path() -> PathBuf {
    resolve_data_dir().join("dict.db")
}

pub fn resolve_frequency_dict_path() -> PathBuf {
    resolve_data_dir().join("frequency_dictionary_en.txt")
}

pub fn resolve_skins_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![resolve_repo_root().join("skins")];
    let user_skins = resolve_data_dir().join("skins");
    if user_skins != dirs[0] {
        dirs.push(user_skins);
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_default_config_and_server_config() {
        let cfg = AppConfig::load(None).expect("default config should load");
        assert_eq!(cfg.active_skin, "gremlin_default");
        assert_eq!(cfg.llm.host, "127.0.0.1");
        assert_eq!(cfg.llm.port, 8080);

        let server_cfg_path = resolve_repo_root().join(&cfg.llm.server_config_path);
        let sc = ServerConfig::load(&server_cfg_path).expect("server_config.json should load");
        assert_eq!(sc.active_backend, "cpu");
        assert!(sc.active_backend_config().is_ok());
    }

    #[test]
    fn missing_config_fails_loudly() {
        let res = AppConfig::load(Some(Path::new("nonexistent_config_xyz.json")));
        assert!(res.is_err());
    }
}
