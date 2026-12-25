/*
######################################################
||                                                  ||
||  File:       wgb.rs                              ||
||  Abstract:   .wgb backup, patcher & recovery.    ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Plain-text `.wgb` session backup staging, reverse-offset byte patching, live `SHA-256`
//! conflict verification, RAII cleanup on close, and startup orphan-PID crash recovery.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum file size accepted by the Proofread Review dialog (`1 MiB`).
pub const MAX_PROOFREAD_FILE_BYTES: usize = 1024 * 1024;

/// Maximum number of recent document directories retained for orphan `.wgb` polling.
pub const MAX_RECENT_DOC_DIRS: usize = 16;

const WGB_META_BEGIN: &str = "---WGB-META-BEGIN---";
const WGB_META_END: &str = "---WGB-META-END---";
const WGB_SCHEMA_VERSION: u32 = 1;

/// Errors returned by `.wgb` staging, patching, and recovery operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WgbError {
    /// Filesystem I/O failure.
    #[error("{context}: {source}")]
    Io {
        /// Human-readable operation context.
        context: String,
        /// Underlying OS I/O error.
        #[source]
        source: io::Error,
    },
    /// File exceeded [`MAX_PROOFREAD_FILE_BYTES`].
    #[error(
        "File {path} is {size_bytes} bytes, exceeding the {MAX_PROOFREAD_FILE_BYTES}-byte limit"
    )]
    FileTooLarge {
        /// Path that exceeded the size limit.
        path: PathBuf,
        /// Actual byte length.
        size_bytes: usize,
    },
    /// Source file was not valid UTF-8.
    #[error("File {0} is not valid UTF-8 text")]
    InvalidUtf8(PathBuf),
    /// Malformed `.wgb` metadata header.
    #[error("Malformed .wgb archive header in {0}: {1}")]
    InvalidHeader(PathBuf, String),
    /// Live file on disk diverged from the staged `.wgb` `SHA-256` digest.
    #[error("External edit conflict on {path}: expected SHA-256 {expected}, found {actual}")]
    Sha256Mismatch {
        /// Source file path.
        path: PathBuf,
        /// Digest recorded when the document was opened.
        expected: String,
        /// Current live file digest.
        actual: String,
    },
    /// Patch span was out of bounds or not on a UTF-8 character boundary.
    #[error(
        "Patch span [{start_byte}, {end_byte}) is out of bounds or invalid UTF-8 boundary (len={doc_len})"
    )]
    PatchOutOfBounds {
        /// Patch start byte.
        start_byte: usize,
        /// Patch end byte.
        end_byte: usize,
        /// Document byte length.
        doc_len: usize,
    },
    /// Two patches overlapped in byte range.
    #[error("Overlapping patch spans: [{prev_start}, {prev_end}) and [{next_start}, {next_end})")]
    PatchOverlap {
        /// Previous patch start byte.
        prev_start: usize,
        /// Previous patch end byte.
        prev_end: usize,
        /// Next patch start byte.
        next_start: usize,
        /// Next patch end byte.
        next_end: usize,
    },
    /// Registry JSON serialization failure.
    #[error("Failed to serialize .wgb session registry: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// Plain-text metadata header stored at the top of a `.wgb` archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgbMeta {
    /// Archive schema version (`1`).
    pub schema_version: u32,
    /// Canonical or original path to the live source document.
    pub source_path: PathBuf,
    /// Creation timestamp (UTC epoch seconds formatted as string).
    pub created_utc: String,
    /// OS process ID that staged the `.wgb` backup.
    pub session_pid: u32,
    /// Lowercase hex `SHA-256` digest of the verbatim original bytes.
    pub sha256_original: String,
    /// Character encoding label (`utf-8`).
    pub encoding: String,
}

/// Active `.wgb` session handle created when opening a file in Proofread Review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgbSession {
    /// Path to the staged `<doc_root_dir>/.<filename>.wgb` file.
    pub wgb_path: PathBuf,
    /// Parsed archive metadata.
    pub meta: WgbMeta,
}

/// Orphaned `.wgb` archive discovered during startup crash recovery polling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WgbOrphan {
    /// Path to the orphaned `.wgb` file.
    pub wgb_path: PathBuf,
    /// Parsed archive metadata.
    pub meta: WgbMeta,
    /// Whether `meta.source_path` still exists on disk.
    pub live_exists: bool,
    /// Whether the live file currently matches `meta.sha256_original`.
    pub live_matches_original: bool,
}

/// User resolution action for a discovered crash-recovery orphan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrphanResolution {
    /// Atomically restore verbatim original bytes from `.wgb` back to `source_path` and delete `.wgb`.
    RestoreOriginal,
    /// Keep the live file on disk and return its contents to resume proofreading.
    KeepLiveAndResume,
    /// Leave the live file untouched and delete the orphaned `.wgb`.
    DiscardBackup,
}

/// Single UTF-8 byte-range replacement applied to a document buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BytePatch {
    /// Inclusive UTF-8 start byte offset.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset.
    pub end_byte: usize,
    /// Replacement UTF-8 string.
    pub replacement: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ActiveWgbRegistry {
    #[serde(default)]
    sessions: Vec<ActiveWgbEntry>,
    #[serde(default)]
    recent_doc_dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ActiveWgbEntry {
    wgb_path: PathBuf,
    source_path: PathBuf,
    session_pid: u32,
}

/// RAII guard that removes a staged `.wgb` backup when dropped unless explicitly disarmed.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "RAII cleanup guard for scoped .wgb sessions and tests"
    )
)]
#[must_use = "dropping WgbSessionGuard immediately deletes the staged .wgb backup"]
pub struct WgbSessionGuard {
    wgb_path: PathBuf,
    registry_path: PathBuf,
    armed: bool,
}

impl WgbSessionGuard {
    /// Create an armed guard bound to `wgb_path` and `registry_path`.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "RAII cleanup guard constructor for scoped .wgb sessions"
        )
    )]
    pub const fn new(wgb_path: PathBuf, registry_path: PathBuf) -> Self {
        Self {
            wgb_path,
            registry_path,
            armed: true,
        }
    }

    /// Disarm automatic cleanup (for example after explicit cleanup already succeeded).
    #[expect(
        dead_code,
        reason = "RAII guard disarm method for callers retaining .wgb on intentional exit"
    )]
    pub const fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for WgbSessionGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = cleanup_wgb_session(&self.wgb_path, &self.registry_path);
        }
    }
}

/// Compute lowercase hex `SHA-256` digest of `bytes`.
///
/// # Returns
///
/// 64-character lowercase hexadecimal string.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Derive the `.wgb` staging path (`<doc_root_dir>/.<filename>.wgb`) for `source_path`.
///
/// # Returns
///
/// Hidden sibling `.wgb` path in the source document's directory.
///
/// # Errors
///
/// Returns [`WgbError::InvalidHeader`] if `source_path` has no file name.
pub fn wgb_path_for(source_path: &Path) -> Result<PathBuf, WgbError> {
    let file_name = source_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| {
            WgbError::InvalidHeader(
                source_path.to_path_buf(),
                "Source path has no valid UTF-8 filename".to_string(),
            )
        })?;
    let parent = source_path.parent().unwrap_or_else(|| Path::new("."));
    Ok(parent.join(format!(".{file_name}.wgb")))
}

fn atomic_write_bytes(target: &Path, bytes: &[u8]) -> Result<(), WgbError> {
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| WgbError::Io {
            context: format!("Failed to create directory {}", parent.display()),
            source,
        })?;
    }
    let tmp_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| "tmp.part".to_string(), |n| format!("{n}.tmp"));
    let tmp_path = target.with_file_name(tmp_name);
    fs::write(&tmp_path, bytes).map_err(|source| WgbError::Io {
        context: format!("Failed to write temporary file {}", tmp_path.display()),
        source,
    })?;
    fs::rename(&tmp_path, target).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        WgbError::Io {
            context: format!(
                "Failed to atomically move {} to {}",
                tmp_path.display(),
                target.display()
            ),
            source,
        }
    })
}

fn format_wgb_payload(meta: &WgbMeta, original_bytes: &[u8]) -> Vec<u8> {
    let header = format!(
        "{WGB_META_BEGIN}\n\
         schema_version: {}\n\
         source_path: {}\n\
         created_utc: {}\n\
         session_pid: {}\n\
         sha256_original: {}\n\
         encoding: {}\n\
         {WGB_META_END}\n",
        meta.schema_version,
        meta.source_path.display(),
        meta.created_utc,
        meta.session_pid,
        meta.sha256_original,
        meta.encoding,
    );
    let mut payload = Vec::with_capacity(header.len() + original_bytes.len());
    payload.extend_from_slice(header.as_bytes());
    payload.extend_from_slice(original_bytes);
    payload
}

fn load_registry(registry_path: &Path) -> ActiveWgbRegistry {
    let Ok(raw) = fs::read_to_string(registry_path) else {
        return ActiveWgbRegistry::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_registry(registry_path: &Path, registry: &ActiveWgbRegistry) -> Result<(), WgbError> {
    let bytes = serde_json::to_vec_pretty(registry)?;
    atomic_write_bytes(registry_path, &bytes)
}

/// Stage a plain-text `.wgb` backup alongside `source_path` and register the active session.
///
/// # Returns
///
/// Tuple of `(WgbSession, utf8_contents)` for the opened document.
///
/// # Errors
///
/// Returns [`WgbError`] if the file cannot be read, exceeds `1 MiB`, is not UTF-8, or if
/// staging or registry persistence fails.
pub fn stage_wgb_backup(
    source_path: &Path,
    registry_path: &Path,
) -> Result<(WgbSession, String), WgbError> {
    let bytes = fs::read(source_path).map_err(|source| WgbError::Io {
        context: format!("Failed to read {}", source_path.display()),
        source,
    })?;
    if bytes.len() > MAX_PROOFREAD_FILE_BYTES {
        return Err(WgbError::FileTooLarge {
            path: source_path.to_path_buf(),
            size_bytes: bytes.len(),
        });
    }
    let text = String::from_utf8(bytes.clone())
        .map_err(|_| WgbError::InvalidUtf8(source_path.to_path_buf()))?;

    let wgb_path = wgb_path_for(source_path)?;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let meta = WgbMeta {
        schema_version: WGB_SCHEMA_VERSION,
        source_path: source_path.to_path_buf(),
        created_utc: now_secs.to_string(),
        session_pid: std::process::id(),
        sha256_original: sha256_hex(&bytes),
        encoding: "utf-8".to_string(),
    };
    let payload = format_wgb_payload(&meta, &bytes);
    atomic_write_bytes(&wgb_path, &payload)?;

    let mut registry = load_registry(registry_path);
    registry.sessions.retain(|s| s.wgb_path != wgb_path);
    registry.sessions.push(ActiveWgbEntry {
        wgb_path: wgb_path.clone(),
        source_path: source_path.to_path_buf(),
        session_pid: meta.session_pid,
    });
    if let Some(dir) = source_path.parent()
        && !dir.as_os_str().is_empty()
    {
        let dir_buf = dir.to_path_buf();
        registry.recent_doc_dirs.retain(|d| d != &dir_buf);
        registry.recent_doc_dirs.insert(0, dir_buf);
        registry.recent_doc_dirs.truncate(MAX_RECENT_DOC_DIRS);
    }
    save_registry(registry_path, &registry)?;

    Ok((WgbSession { wgb_path, meta }, text))
}

/// Parse a `.wgb` archive into its [`WgbMeta`] header and verbatim original byte payload.
///
/// # Returns
///
/// Tuple of `(WgbMeta, original_bytes)`.
///
/// # Errors
///
/// Returns [`WgbError::Io`] or [`WgbError::InvalidHeader`] if the archive is unreadable or corrupt.
pub fn parse_wgb_file(wgb_path: &Path) -> Result<(WgbMeta, Vec<u8>), WgbError> {
    let raw = fs::read(wgb_path).map_err(|source| WgbError::Io {
        context: format!("Failed to read {}", wgb_path.display()),
        source,
    })?;
    let end_marker = format!("{WGB_META_END}\n");
    let header_end = raw
        .windows(end_marker.len())
        .position(|w| w == end_marker.as_bytes())
        .ok_or_else(|| {
            WgbError::InvalidHeader(
                wgb_path.to_path_buf(),
                "Missing ---WGB-META-END--- terminator".to_string(),
            )
        })?;

    let header_str = std::str::from_utf8(&raw[..header_end]).map_err(|_| {
        WgbError::InvalidHeader(
            wgb_path.to_path_buf(),
            "Metadata header is not UTF-8".to_string(),
        )
    })?;
    let body_bytes = raw[header_end + end_marker.len()..].to_vec();
    let meta = parse_wgb_header(wgb_path, header_str)?;
    Ok((meta, body_bytes))
}

fn parse_wgb_header(wgb_path: &Path, header_str: &str) -> Result<WgbMeta, WgbError> {
    let mut lines = header_str.lines();
    if lines.next().map(str::trim) != Some(WGB_META_BEGIN) {
        return Err(WgbError::InvalidHeader(
            wgb_path.to_path_buf(),
            "Missing ---WGB-META-BEGIN--- prefix".to_string(),
        ));
    }

    let mut schema_version: Option<u32> = None;
    let mut source_path: Option<PathBuf> = None;
    let mut created_utc = String::new();
    let mut session_pid: Option<u32> = None;
    let mut sha256_original = String::new();
    let mut encoding = "utf-8".to_string();

    for line in lines {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "schema_version" => schema_version = val.parse().ok(),
            "source_path" => source_path = Some(PathBuf::from(val)),
            "created_utc" => created_utc = val.to_string(),
            "session_pid" => session_pid = val.parse().ok(),
            "sha256_original" => sha256_original = val.to_string(),
            "encoding" => encoding = val.to_string(),
            _ => {}
        }
    }

    let err = |msg: &str| WgbError::InvalidHeader(wgb_path.to_path_buf(), msg.to_string());
    Ok(WgbMeta {
        schema_version: schema_version.ok_or_else(|| err("Missing schema_version"))?,
        source_path: source_path.ok_or_else(|| err("Missing source_path"))?,
        created_utc,
        session_pid: session_pid.ok_or_else(|| err("Missing session_pid"))?,
        sha256_original: if sha256_original.len() == 64 {
            sha256_original
        } else {
            return Err(err("Missing or invalid sha256_original"));
        },
        encoding,
    })
}

/// Apply non-overlapping UTF-8 byte patches to `original` in reverse offset order.
///
/// # Returns
///
/// The patched UTF-8 string.
///
/// # Errors
///
/// Returns [`WgbError::PatchOutOfBounds`] or [`WgbError::PatchOverlap`] on invalid spans.
pub fn apply_byte_patches(original: &str, patches: &[BytePatch]) -> Result<String, WgbError> {
    let doc_len = original.len();
    let mut sorted: Vec<&BytePatch> = patches.iter().collect();
    sorted.sort_by_key(|p| (p.start_byte, p.end_byte));

    for patch in &sorted {
        if patch.start_byte > patch.end_byte
            || patch.end_byte > doc_len
            || !original.is_char_boundary(patch.start_byte)
            || !original.is_char_boundary(patch.end_byte)
        {
            return Err(WgbError::PatchOutOfBounds {
                start_byte: patch.start_byte,
                end_byte: patch.end_byte,
                doc_len,
            });
        }
    }
    for pair in sorted.windows(2) {
        if pair[0].end_byte > pair[1].start_byte {
            return Err(WgbError::PatchOverlap {
                prev_start: pair[0].start_byte,
                prev_end: pair[0].end_byte,
                next_start: pair[1].start_byte,
                next_end: pair[1].end_byte,
            });
        }
    }

    let mut result = original.to_string();
    for patch in sorted.into_iter().rev() {
        result.replace_range(patch.start_byte..patch.end_byte, &patch.replacement);
    }
    Ok(result)
}

/// Verify the live file `SHA-256` against `session`, apply `patches`, and atomically save.
///
/// # Returns
///
/// The patched UTF-8 contents written to `session.meta.source_path`.
///
/// # Errors
///
/// Returns [`WgbError::Sha256Mismatch`] if the live file changed externally and
/// `force_overwrite` is `false`, or any patch / I/O error.
pub fn apply_patches_to_file(
    session: &WgbSession,
    patches: &[BytePatch],
    force_overwrite: bool,
) -> Result<String, WgbError> {
    let live_bytes = fs::read(&session.meta.source_path).map_err(|source| WgbError::Io {
        context: format!("Failed to read {}", session.meta.source_path.display()),
        source,
    })?;
    let actual_hash = sha256_hex(&live_bytes);
    if !force_overwrite && actual_hash != session.meta.sha256_original {
        return Err(WgbError::Sha256Mismatch {
            path: session.meta.source_path.clone(),
            expected: session.meta.sha256_original.clone(),
            actual: actual_hash,
        });
    }

    let live_text = String::from_utf8(live_bytes)
        .map_err(|_| WgbError::InvalidUtf8(session.meta.source_path.clone()))?;
    let patched = apply_byte_patches(&live_text, patches)?;
    atomic_write_bytes(&session.meta.source_path, patched.as_bytes())?;
    Ok(patched)
}

/// Delete a staged `.wgb` backup and remove its entry from the active sessions registry.
///
/// # Errors
///
/// Returns [`WgbError`] if deleting an existing `.wgb` file or updating the registry fails.
pub fn cleanup_wgb_session(wgb_path: &Path, registry_path: &Path) -> Result<(), WgbError> {
    match fs::remove_file(wgb_path) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(WgbError::Io {
                context: format!("Failed to remove {}", wgb_path.display()),
                source,
            });
        }
    }

    if registry_path.is_file() {
        let mut registry = load_registry(registry_path);
        let prev_len = registry.sessions.len();
        registry.sessions.retain(|s| s.wgb_path != wgb_path);
        if registry.sessions.len() != prev_len {
            save_registry(registry_path, &registry)?;
        }
    }
    Ok(())
}

/// Poll the session registry and recent document directories for orphaned `.wgb` backups whose
/// originating process ID is no longer alive.
///
/// # Returns
///
/// Deduplicated list of [`WgbOrphan`] records awaiting user recovery resolution.
///
/// # Errors
///
/// Returns [`WgbError`] only on fatal registry errors; unreadable directories are skipped cleanly.
pub fn poll_orphans_on_startup(
    registry_path: &Path,
    is_pid_alive: &dyn Fn(u32) -> bool,
) -> Result<Vec<WgbOrphan>, WgbError> {
    let registry = load_registry(registry_path);
    let mut candidates: Vec<PathBuf> = registry
        .sessions
        .iter()
        .map(|s| s.wgb_path.clone())
        .collect();

    for dir in &registry.recent_doc_dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_wgb = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| {
                    name.starts_with('.')
                        && Path::new(name)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("wgb"))
                });
            if is_wgb && path.is_file() {
                candidates.push(path);
            }
        }
    }

    let mut seen = HashSet::new();
    let mut orphans = Vec::new();
    for wgb_path in candidates {
        if !seen.insert(wgb_path.clone()) || !wgb_path.is_file() {
            continue;
        }
        let Ok((meta, _body)) = parse_wgb_file(&wgb_path) else {
            continue;
        };
        if is_pid_alive(meta.session_pid) {
            continue;
        }
        let (live_exists, live_matches_original) = match fs::read(&meta.source_path) {
            Ok(live_bytes) => (true, sha256_hex(&live_bytes) == meta.sha256_original),
            Err(_) => (false, false),
        };
        orphans.push(WgbOrphan {
            wgb_path,
            meta,
            live_exists,
            live_matches_original,
        });
    }
    Ok(orphans)
}

/// Execute the user's crash-recovery decision for an orphaned `.wgb` backup.
///
/// # Returns
///
/// `Ok(Some(text))` when restoring or resuming a document, or `Ok(None)` when discarding.
///
/// # Errors
///
/// Returns [`WgbError`] if reading, restoring, or cleaning up the archive fails.
pub fn resolve_orphan(
    orphan: &WgbOrphan,
    action: OrphanResolution,
    registry_path: &Path,
) -> Result<Option<String>, WgbError> {
    match action {
        OrphanResolution::RestoreOriginal => {
            let (meta, original_bytes) = parse_wgb_file(&orphan.wgb_path)?;
            let text = String::from_utf8(original_bytes.clone())
                .map_err(|_| WgbError::InvalidUtf8(meta.source_path.clone()))?;
            atomic_write_bytes(&meta.source_path, &original_bytes)?;
            cleanup_wgb_session(&orphan.wgb_path, registry_path)?;
            Ok(Some(text))
        }
        OrphanResolution::KeepLiveAndResume => {
            let live_text =
                fs::read_to_string(&orphan.meta.source_path).map_err(|source| WgbError::Io {
                    context: format!("Failed to read {}", orphan.meta.source_path.display()),
                    source,
                })?;
            cleanup_wgb_session(&orphan.wgb_path, registry_path)?;
            Ok(Some(live_text))
        }
        OrphanResolution::DiscardBackup => {
            cleanup_wgb_session(&orphan.wgb_path, registry_path)?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn stage_patch_and_guard_cleanup_lifecycle() {
        let dir = TempDir::new().expect("temp dir");
        let doc_path = dir.path().join("notes.md");
        let reg_path = dir.path().join("active_wgb_sessions.json");
        fs::write(&doc_path, "I have enuff nolidge.\n").expect("write doc");

        let (session, text) = stage_wgb_backup(&doc_path, &reg_path).expect("stage wgb");
        assert_eq!(text, "I have enuff nolidge.\n");
        assert!(session.wgb_path.is_file());

        let (meta, body) = parse_wgb_file(&session.wgb_path).expect("parse wgb");
        assert_eq!(meta.sha256_original, session.meta.sha256_original);
        assert_eq!(body, b"I have enuff nolidge.\n");

        let patches = vec![
            BytePatch {
                start_byte: 7,
                end_byte: 12,
                replacement: "enough".to_string(),
            },
            BytePatch {
                start_byte: 13,
                end_byte: 20,
                replacement: "knowledge".to_string(),
            },
        ];
        let patched = apply_patches_to_file(&session, &patches, false).expect("apply patches");
        assert_eq!(patched, "I have enough knowledge.\n");
        assert_eq!(
            fs::read_to_string(&doc_path).expect("read patched"),
            "I have enough knowledge.\n"
        );

        {
            let _guard = WgbSessionGuard::new(session.wgb_path.clone(), reg_path);
        }
        assert!(!session.wgb_path.exists());
    }

    #[test]
    fn rejects_external_edit_sha256_conflict_and_overlaps() {
        let dir = TempDir::new().expect("temp dir");
        let doc_path = dir.path().join("draft.txt");
        let reg_path = dir.path().join("active_wgb_sessions.json");
        fs::write(&doc_path, "Original text.").expect("write doc");

        let (session, _) = stage_wgb_backup(&doc_path, &reg_path).expect("stage wgb");
        fs::write(&doc_path, "Externally edited text.").expect("external edit");

        let err = apply_patches_to_file(&session, &[], false).expect_err("must detect conflict");
        assert!(matches!(err, WgbError::Sha256Mismatch { .. }));

        let overlap = apply_byte_patches(
            "abcdef",
            &[
                BytePatch {
                    start_byte: 1,
                    end_byte: 4,
                    replacement: "X".to_string(),
                },
                BytePatch {
                    start_byte: 3,
                    end_byte: 5,
                    replacement: "Y".to_string(),
                },
            ],
        );
        assert!(matches!(overlap, Err(WgbError::PatchOverlap { .. })));
    }

    #[test]
    fn startup_orphan_poll_and_restore_original() {
        let dir = TempDir::new().expect("temp dir");
        let doc_path = dir.path().join("crash.md");
        let reg_path = dir.path().join("active_wgb_sessions.json");
        fs::write(&doc_path, "Pre-crash original content.").expect("write doc");

        let (session, _) = stage_wgb_backup(&doc_path, &reg_path).expect("stage wgb");
        fs::write(&doc_path, "Half-written corrupt state.").expect("simulate crash write");

        // Pretend originating PID is dead.
        let orphans = poll_orphans_on_startup(&reg_path, &|_pid| false).expect("poll orphans");
        assert_eq!(orphans.len(), 1);
        assert!(!orphans[0].live_matches_original);

        let restored = resolve_orphan(&orphans[0], OrphanResolution::RestoreOriginal, &reg_path)
            .expect("restore original");
        assert_eq!(restored.as_deref(), Some("Pre-crash original content."));
        assert_eq!(
            fs::read_to_string(&doc_path).expect("read restored"),
            "Pre-crash original content."
        );
        assert!(!session.wgb_path.exists());
    }
}
