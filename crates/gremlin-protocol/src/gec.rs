/*
######################################################
||                                                  ||
||  File:       gec.rs                              ||
||  Abstract:   Ettin GEC worker IPC & bundle spec. ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Shared wire protocol, framing helpers, word tokenization, and SHA-256 bundle
//! verification for the out-of-process `wg-gec-worker` Ettin-68M GEC sidecar
//! (`SPEC-WG-GEC-IMPL-001`).

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Maximum serialized IPC JSON frame payload size in bytes (`64 KiB`).
pub const MAX_FRAME_BYTES: usize = 65_536;
/// Maximum accepted UTF-8 paragraph size entering Stage 1/3 (`4096 B`).
pub const MAX_INPUT_BYTES: usize = 4_096;
/// Nominal maximum subword sequence length entering Stage 3 (`128` tokens).
pub const MAX_STAGE3_TOKENS: usize = 128;
/// Hard upper ceiling for subword sequence length (`256` tokens).
pub const MAX_STAGE3_TOKENS_HARD: usize = 256;
/// Maximum number of `<PROTECTED>` technical spans per paragraph (`128`).
pub const MAX_PROTECTED_SPANS: usize = 128;
/// Atomic placeholder token substituting protected spans prior to Stage 3 inference.
pub const PROTECTED_TOKEN: &str = "<PROTECTED>";
/// Fixed token ID of `<PROTECTED>` inside `tokenizer.json`.
pub const PROTECTED_TOKEN_ID: u32 = 50_368;
/// Fixed `GECToR` edit-tag vocabulary size (`0..4999`).
pub const TAG_VOCAB_SIZE: usize = 5_000;
/// Reserved tag ID for `$KEEP`.
pub const TAG_KEEP_ID: usize = 0;
/// Default ONNX Runtime intra-op CPU thread count (`4`).
pub const DEFAULT_INTRA_OP_THREADS: usize = 4;
/// Default per-request Stage 3 inference deadline in milliseconds (`250 ms`).
pub const DEFAULT_INFERENCE_TIMEOUT_MS: u64 = 250;
/// Default idle inactivity timeout in seconds before `wg-gec-worker` exits (`300 s`).
pub const DEFAULT_IDLE_UNLOAD_SEC: u64 = 300;
/// Maximum permitted cumulative character edit ratio (`0.25`).
pub const MAX_EDIT_RATIO: f64 = 0.25;

/// Immutable files required in a valid `ettin-gec-int8` release bundle.
pub const REQUIRED_BUNDLE_FILES: &[&str] = &[
    "ettin_gec_int8.onnx",
    "tokenizer.json",
    "tag_vocab.json",
    "calibration_lock.json",
    "SHA256SUMS.json",
];

/// Errors produced while framing IPC messages or validating an Ettin GEC bundle.
#[derive(Debug, Error)]
pub enum GecProtocolError {
    /// Underlying I/O failure on pipe, file, or stream.
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    /// JSON serialization or deserialization failure.
    #[error("JSON codec error: {0}")]
    Json(#[from] serde_json::Error),
    /// IPC frame length header was zero or exceeded [`MAX_FRAME_BYTES`].
    #[error("invalid IPC frame length: {0} bytes (allowed 1..={MAX_FRAME_BYTES})")]
    InvalidFrameLength(usize),
    /// Required model bundle file is missing.
    #[error("missing required bundle file: {0}")]
    MissingBundleFile(String),
    /// Bundle manifest is malformed or failed SHA-256 verification.
    #[error("bundle integrity check failed: {0}")]
    BundleCorrupt(String),
}

/// Stage 4 calibrated routing tier for a single word-level edit proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GecEditTier {
    /// High-confidence edit (`P_edit >= tau_auto`).
    AutoCorrect,
    /// Moderate-confidence edit (`tau_suggest <= P_edit < tau_auto`).
    Suggest,
}

/// Single calibrated word-level edit proposal returned by `wg-gec-worker`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GecEditProposal {
    /// Zero-based index into the word sequence, or `-1` for synthetic `$START` (`[CLS]`).
    pub word_idx: i32,
    /// Verbatim source word (or `"$START"` when `word_idx == -1`).
    pub word: String,
    /// Predicted `GECToR` edit tag (e.g. `"$SPELL"`, `"$DELETE"`, `"$REPLACE_their"`).
    pub tag: String,
    /// Temperature-calibrated error detection probability in `[0.0, 1.0]`.
    pub p_edit: f32,
    /// Calibrated Stage 4 decision tier (`auto_correct` or `suggest`).
    pub tier: GecEditTier,
}

const fn default_max_passes() -> u8 {
    1
}

/// Request frame sent from the host to `wg-gec-worker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GecWorkerRequest {
    /// Monotonic caller-assigned request ID (`0` is reserved for worker startup readiness).
    pub id: u64,
    /// Normalized, `<PROTECTED>`-masked paragraph text (`<= 4096 B`).
    #[serde(default)]
    pub text: String,
    /// Optional pre-tokenized word sequence overriding internal whitespace/punctuation splitting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<String>>,
    /// Requested pass count (`1` nominal).
    #[serde(default = "default_max_passes")]
    pub max_passes: u8,
    /// Optional subword truncation limit (defaults to [`MAX_STAGE3_TOKENS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    /// When `true`, instructs the worker to exit cleanly with status `0`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shutdown: bool,
    /// Optional live idle-timeout update in seconds (`0` disables idle auto-exit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_idle_timeout_sec: Option<u64>,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if requires a &bool predicate"
)]
fn is_false(val: &bool) -> bool {
    !*val
}

/// Response frame sent from `wg-gec-worker` back to the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GecWorkerResponse {
    /// Matching [`GecWorkerRequest::id`] (`0` for the initial startup readiness frame).
    pub id: u64,
    /// Measured worker inference (or cold-load) elapsed time in milliseconds.
    pub elapsed_ms: f64,
    /// Calibrated edit proposals above `tau_suggest`.
    #[serde(default)]
    pub edits: Vec<GecEditProposal>,
    /// Optional deterministic error code (`ERR_INPUT_EMPTY`, `ERR_INPUT_TOO_LARGE`, etc.).
    #[serde(default)]
    pub error: Option<String>,
}

/// Frozen post-quantization Stage 4 calibration parameters loaded from `calibration_lock.json`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CalibrationLock {
    /// Scalar temperature `T_cal` fitted by minimizing NLL on quantized INT8 logits.
    pub calibration_temp: f64,
    /// Additive logit bias applied to `$KEEP` (`tag_id = 0`).
    pub keep_bias: f64,
    /// Minimum calibrated `P_edit` required to emit any edit proposal.
    pub min_error_probability: f64,
    /// Calibrated probability threshold for `auto_correct`.
    pub tau_auto: f64,
    /// Calibrated probability threshold for `suggest`.
    pub tau_suggest: f64,
}

/// Single file entry inside `SHA256SUMS.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleFileChecksum {
    /// Expected byte length of the file.
    pub bytes: u64,
    /// Expected lowercase hex SHA-256 digest.
    pub sha256: String,
}

/// Parsed `SHA256SUMS.json` bundle integrity manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sha256SumsManifest {
    /// Semantic release version (e.g. `"0.3.0"`).
    pub version: String,
    /// Provenance track label (e.g. `"track_a_commercial"`).
    #[serde(default)]
    pub track: String,
    /// Map of relative filename to expected byte size and SHA-256 digest.
    pub files: BTreeMap<String, BundleFileChecksum>,
}

/// Writes a length-prefixed (`u32 LE` + UTF-8 JSON) IPC frame to `writer` and flushes.
///
/// # Errors
///
/// Returns [`GecProtocolError`] if JSON serialization fails, the payload is empty or
/// exceeds [`MAX_FRAME_BYTES`], or the underlying write/flush fails.
pub fn write_frame<W: Write, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), GecProtocolError> {
    let payload = serde_json::to_vec(value)?;
    if payload.is_empty() || payload.len() > MAX_FRAME_BYTES {
        return Err(GecProtocolError::InvalidFrameLength(payload.len()));
    }
    let len = u32::try_from(payload.len())
        .map_err(|_| GecProtocolError::InvalidFrameLength(payload.len()))?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

/// Reads a single length-prefixed (`u32 LE` + UTF-8 JSON) IPC frame from `reader`.
///
/// Returns `Ok(None)` when `reader` reaches clean EOF before the 4-byte header.
///
/// # Errors
///
/// Returns [`GecProtocolError`] on partial header/payload EOF, invalid frame length,
/// or malformed UTF-8 JSON.
pub fn read_frame<R: Read, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<Option<T>, GecProtocolError> {
    let mut header = [0u8; 4];
    let mut filled = 0usize;
    while filled < 4 {
        let Some(dst) = header.get_mut(filled..) else {
            break;
        };
        let n = reader.read(dst)?;
        if n == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(GecProtocolError::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated IPC frame header",
            )));
        }
        filled += n;
    }

    let len = usize::try_from(u32::from_le_bytes(header))
        .map_err(|_| GecProtocolError::InvalidFrameLength(usize::MAX))?;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(GecProtocolError::InvalidFrameLength(len));
    }

    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let parsed = serde_json::from_slice(&buf)?;
    Ok(Some(parsed))
}

/// Computes the lowercase hex SHA-256 digest of a file on disk using streaming I/O.
///
/// # Errors
///
/// Returns [`GecProtocolError::Io`] if the file cannot be opened or read.
pub fn sha256_file_hex(path: &Path) -> Result<String, GecProtocolError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Verifies that `bundle_dir` contains every required Ettin GEC bundle file and that
/// every entry in `SHA256SUMS.json` matches its on-disk byte length and SHA-256 digest.
///
/// # Errors
///
/// Returns [`GecProtocolError::MissingBundleFile`] or [`GecProtocolError::BundleCorrupt`]
/// if any file is absent, truncated, or fails digest verification.
pub fn verify_bundle_checksums(bundle_dir: &Path) -> Result<Sha256SumsManifest, GecProtocolError> {
    for &required in REQUIRED_BUNDLE_FILES {
        let path = bundle_dir.join(required);
        if !path.is_file() {
            return Err(GecProtocolError::MissingBundleFile(
                path.display().to_string(),
            ));
        }
    }

    let sums_path = bundle_dir.join("SHA256SUMS.json");
    let raw = fs::read_to_string(&sums_path)?;
    let manifest: Sha256SumsManifest = serde_json::from_str(&raw)?;
    if manifest.files.is_empty() {
        return Err(GecProtocolError::BundleCorrupt(format!(
            "empty files map in {}",
            sums_path.display()
        )));
    }

    for &required in REQUIRED_BUNDLE_FILES {
        if required != "SHA256SUMS.json" && !manifest.files.contains_key(required) {
            return Err(GecProtocolError::BundleCorrupt(format!(
                "SHA256SUMS.json omits required file '{required}'"
            )));
        }
    }

    for (filename, expected) in &manifest.files {
        let mut comps = Path::new(filename).components();
        let is_single_normal = matches!(
            (comps.next(), comps.next()),
            (Some(std::path::Component::Normal(_)), None)
        );
        if !is_single_normal {
            return Err(GecProtocolError::BundleCorrupt(format!(
                "unsafe path in SHA256SUMS.json: {filename}"
            )));
        }
        let path = bundle_dir.join(filename);
        if !path.is_file() {
            return Err(GecProtocolError::MissingBundleFile(
                path.display().to_string(),
            ));
        }
        let actual_len = fs::metadata(&path)?.len();
        if actual_len != expected.bytes {
            return Err(GecProtocolError::BundleCorrupt(format!(
                "size mismatch for {filename}: expected {} bytes, got {actual_len}",
                expected.bytes
            )));
        }
        let actual_hex = sha256_file_hex(&path)?;
        let expected_hex = expected.sha256.trim().to_ascii_lowercase();
        if actual_hex != expected_hex {
            return Err(GecProtocolError::BundleCorrupt(format!(
                "SHA-256 mismatch for {filename}: expected {expected_hex}, got {actual_hex}"
            )));
        }
    }

    Ok(manifest)
}

/// Tokenizes normalized, `<PROTECTED>`-masked text into `GECToR` word tokens.
///
/// Preserves `<PROTECTED>` as a single atomic token, keeps internal apostrophes and
/// hyphens inside words (e.g. `don't`, `well-known`), and splits leading/trailing
/// punctuation into standalone tokens matching the Track A training pipeline.
#[must_use]
pub fn tokenize_words(masked_text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for raw in masked_text.split_whitespace() {
        if raw == PROTECTED_TOKEN {
            words.push(raw.to_string());
            continue;
        }
        push_split_token(raw, &mut words);
    }
    words
}

fn char_slice(token: &str, byte_idx: usize, ch: char) -> Option<String> {
    token
        .get(byte_idx..byte_idx + ch.len_utf8())
        .map(str::to_string)
}

fn push_split_token(token: &str, out: &mut Vec<String>) {
    if token.is_empty() {
        return;
    }
    if let Some(pos) = token.find(PROTECTED_TOKEN) {
        if let Some(prefix) = token.get(..pos) {
            push_split_token(prefix, out);
        }
        out.push(PROTECTED_TOKEN.to_string());
        if let Some(suffix) = token.get(pos + PROTECTED_TOKEN.len()..) {
            push_split_token(suffix, out);
        }
        return;
    }

    let chars: Vec<(usize, char)> = token.char_indices().collect();
    let start = chars
        .iter()
        .take_while(|(_, ch)| !ch.is_alphanumeric())
        .count();
    for &(byte_idx, ch) in chars.get(..start).unwrap_or_default() {
        if let Some(piece) = char_slice(token, byte_idx, ch) {
            out.push(piece);
        }
    }

    let trailing_count = chars
        .get(start..)
        .unwrap_or_default()
        .iter()
        .rev()
        .take_while(|(_, ch)| !ch.is_alphanumeric())
        .count();
    let end = chars.len() - trailing_count;

    if let (Some(&(start_byte, _)), Some(&(last_byte, last_ch))) = (
        chars.get(start),
        end.checked_sub(1).and_then(|i| chars.get(i)),
    ) && start < end
        && let Some(core) = token.get(start_byte..last_byte + last_ch.len_utf8())
    {
        out.push(core.to_string());
    }

    for &(byte_idx, ch) in chars.get(end..).unwrap_or_default() {
        if let Some(piece) = char_slice(token, byte_idx, ch) {
            out.push(piece);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_and_eof() {
        let req = GecWorkerRequest {
            id: 7,
            text: "She go to <PROTECTED> yesterday.".to_string(),
            words: None,
            max_passes: 1,
            max_tokens: Some(128),
            shutdown: false,
            set_idle_timeout_sec: None,
        };
        let mut buf = Vec::new();
        assert!(write_frame(&mut buf, &req).is_ok());

        let mut cursor = Cursor::new(buf);
        let decoded: Option<GecWorkerRequest> = read_frame(&mut cursor).ok().flatten();
        assert_eq!(decoded, Some(req));

        let eof: Option<GecWorkerRequest> = read_frame(&mut cursor).ok().flatten();
        assert_eq!(eof, None);
    }

    #[test]
    fn tokenize_words_preserves_protected_and_contractions() {
        let tokens = tokenize_words("Check (<PROTECTED>), they're well-known!");
        assert_eq!(
            tokens,
            vec![
                "Check",
                "(",
                "<PROTECTED>",
                ")",
                ",",
                "they're",
                "well-known",
                "!"
            ]
        );
    }

    #[test]
    fn verify_bundle_checksums_accepts_valid_and_rejects_tampered() {
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(tmp) = dir else {
            return;
        };
        let root = tmp.path();
        let payloads: &[(&str, &[u8])] = &[
            ("ettin_gec_int8.onnx", b"fake-onnx-payload"),
            ("tokenizer.json", b"{}"),
            ("tag_vocab.json", b"{\"$KEEP\":0}"),
            (
                "calibration_lock.json",
                b"{\"calibration_temp\":2.0,\"keep_bias\":0.0,\"min_error_probability\":0.3,\"tau_auto\":0.85,\"tau_suggest\":0.4}",
            ),
        ];
        let mut files = BTreeMap::new();
        for &(name, data) in payloads {
            let p = root.join(name);
            assert!(fs::write(&p, data).is_ok());
            let Ok(digest) = sha256_file_hex(&p) else {
                return;
            };
            files.insert(
                name.to_string(),
                BundleFileChecksum {
                    bytes: data.len() as u64,
                    sha256: digest,
                },
            );
        }
        let manifest = Sha256SumsManifest {
            version: "0.3.0".to_string(),
            track: "track_a_commercial".to_string(),
            files,
        };
        let Ok(raw_manifest) = serde_json::to_string_pretty(&manifest) else {
            return;
        };
        assert!(fs::write(root.join("SHA256SUMS.json"), raw_manifest).is_ok());
        assert!(verify_bundle_checksums(root).is_ok());

        // Tamper with one byte -> must fail checksum check.
        assert!(fs::write(root.join("tag_vocab.json"), b"{\"$KEEP\":1}").is_ok());
        assert!(matches!(
            verify_bundle_checksums(root),
            Err(GecProtocolError::BundleCorrupt(_))
        ));
    }
}
