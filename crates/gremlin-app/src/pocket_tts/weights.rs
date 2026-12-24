/*
######################################################
||                                                  ||
||  File:       weights.rs                          ||
||  Abstract:   Pocket TTS weight loader.           ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Loading pocket-tts safetensors weights into xn-ptts, whose names for them differ, and reading
//! the voice states the Python package writes.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};

const SPEAKER_SINK: &str = "flow_lm.condition_provider.conditioners.speaker_wavs.sink";

#[derive(Debug, Clone)]
enum Backing {
    File(PathBuf),
    Bytes(Arc<[u8]>),
}

/// Where a tensor sits in a safetensors file.
#[derive(Debug, Clone)]
pub struct TensorInfo {
    pub dtype: String,
    pub shape: Vec<usize>,
    start: u64,
    end: u64,
}

/// The header of a safetensors file, read without loading the tensors.
pub struct SafetensorsFile {
    backing: Backing,
    data_start: u64,
    pub tensors: HashMap<String, TensorInfo>,
}

fn parse_safetensors_header(
    header_bytes: &[u8],
    label: &str,
) -> Result<HashMap<String, TensorInfo>> {
    let header: HashMap<String, serde_json::Value> = serde_json::from_slice(header_bytes)
        .with_context(|| format!("{label} is not a safetensors file"))?;
    let mut tensors = HashMap::new();
    for (name, value) in header {
        if name == "__metadata__" {
            continue;
        }
        let info = (|| {
            let dtype = value.get("dtype")?.as_str()?.to_string();
            let shape = value
                .get("shape")?
                .as_array()?
                .iter()
                .map(|d| d.as_u64().map(|d| d as usize))
                .collect::<Option<Vec<_>>>()?;
            let offsets = value.get("data_offsets")?.as_array()?;
            Some(TensorInfo {
                dtype,
                shape,
                start: offsets.first()?.as_u64()?,
                end: offsets.get(1)?.as_u64()?,
            })
        })()
        .with_context(|| format!("bad entry {name} in {label}"))?;
        tensors.insert(name, info);
    }
    Ok(tensors)
}

impl SafetensorsFile {
    pub fn open(path: &Path) -> Result<Self> {
        const MAX_HEADER_BYTES: u64 = 100 * 1024 * 1024;
        let mut file =
            std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let file_len = file.metadata()?.len();
        let mut len = [0u8; 8];
        file.read_exact(&mut len)?;
        let len = u64::from_le_bytes(len);
        if len > MAX_HEADER_BYTES || 8u64.saturating_add(len) > file_len {
            bail!(
                "{} has invalid safetensors header length ({len} bytes for {file_len}-byte file)",
                path.display()
            );
        }
        let mut header = vec![0u8; len as usize];
        file.read_exact(&mut header)?;
        let label = path.display().to_string();
        let tensors = parse_safetensors_header(&header, &label)?;
        Ok(Self {
            backing: Backing::File(path.to_path_buf()),
            data_start: 8 + len,
            tensors,
        })
    }

    pub fn from_bytes(label: &str, data: Arc<[u8]>) -> Result<Self> {
        const MAX_HEADER_BYTES: u64 = 100 * 1024 * 1024;
        let file_len = data.len() as u64;
        if file_len < 8 {
            bail!("{label} is too short ({file_len} bytes) to be a safetensors file");
        }
        let header_len_bytes: [u8; 8] = data[0..8]
            .try_into()
            .context("safetensors header too short")?;
        let len = u64::from_le_bytes(header_len_bytes);
        if len > MAX_HEADER_BYTES || 8u64.saturating_add(len) > file_len {
            bail!(
                "{label} has invalid safetensors header length ({len} bytes for {file_len}-byte buffer)"
            );
        }
        let header_end = 8 + len as usize;
        let tensors = parse_safetensors_header(&data[8..header_end], label)?;
        Ok(Self {
            backing: Backing::Bytes(data),
            data_start: 8 + len,
            tensors,
        })
    }

    fn read_bytes(&self, info: &TensorInfo) -> Result<Vec<u8>> {
        let start = self.data_start + info.start;
        let size = (info.end - info.start) as usize;
        match &self.backing {
            Backing::File(path) => {
                let mut file = std::fs::File::open(path)?;
                file.seek(SeekFrom::Start(start))?;
                let mut bytes = vec![0u8; size];
                file.read_exact(&mut bytes)?;
                Ok(bytes)
            }
            Backing::Bytes(data) => {
                let s = start as usize;
                let e = s
                    .checked_add(size)
                    .context("safetensors tensor offset overflow")?;
                if e > data.len() {
                    bail!(
                        "safetensors tensor slice ({s}..{e}) exceeds buffer length ({})",
                        data.len()
                    );
                }
                Ok(data[s..e].to_vec())
            }
        }
    }

    /// A floating point tensor, converted to f32.
    pub fn read_f32(&self, name: &str) -> Result<(Vec<f32>, Vec<usize>)> {
        let info = self
            .tensors
            .get(name)
            .with_context(|| format!("no tensor {name}"))?;
        let bytes = self.read_bytes(info)?;
        Ok((bytes_to_f32(&info.dtype, &bytes)?, info.shape.clone()))
    }

    /// An integer tensor, converted to i64.
    pub fn read_i64(&self, name: &str) -> Result<Vec<i64>> {
        let info = self
            .tensors
            .get(name)
            .with_context(|| format!("no tensor {name}"))?;
        let bytes = self.read_bytes(info)?;
        Ok(match info.dtype.as_str() {
            "I64" => bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| i64::from_le_bytes(*b))
                .collect(),
            "I32" => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i64::from(i32::from_le_bytes(*b)))
                .collect(),
            other => bail!("tensor {name} has dtype {other}, expected an integer"),
        })
    }
}

pub fn bytes_to_f32(dtype: &str, bytes: &[u8]) -> Result<Vec<f32>> {
    Ok(match dtype {
        "F32" => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect(),
        "BF16" => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from_bits(u32::from(u16::from_le_bytes([b[0], b[1]])) << 16))
            .collect(),
        "F16" => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32())
            .collect(),
        other => bail!("unsupported dtype {other}, expected a float"),
    })
}

/// pocket-tts key names to xn-ptts ones.
fn remap_key(name: &str) -> Option<String> {
    let name = ptts::loader::remap_key(name)?;
    // pocket-tts prepends `bos_before_voice` to the voice prompt, which xn-ptts models as the
    // sink of the `speaker_wavs` conditioning, see `Config::to_ptts`.
    if name == "flow_lm.bos_before_voice" {
        return Some(SPEAKER_SINK.to_string());
    }
    Some(name)
}

/// The name in a `TTSModel` of a tensor of a separate flow LM checkpoint, as
/// `get_flow_lm_state_dict` of `pocket_tts/utils/weights_loading.py` renames it.
fn flow_lm_file_key(key: &str) -> Option<String> {
    if key.starts_with("flow.w_s_t.")
        || key == "condition_provider.conditioners.transcript_in_segment.learnt_padding"
        || key == "condition_provider.conditioners.speaker_wavs.learnt_padding"
        || key == "num_ema_updates"
    {
        return None;
    }
    let key = match key {
        "condition_provider.conditioners.transcript_in_segment.embed.weight" => {
            "conditioner.embed.weight"
        }
        "condition_provider.conditioners.speaker_wavs.output_proj.weight" => "speaker_proj_weight",
        "fuser.padding_value" => "bos_before_voice",
        key => key,
    };
    let key = key.replace(".self_attn.in_proj_weight", ".self_attn.in_proj.weight");
    Some(format!("flow_lm.{key}"))
}

/// The checkpoint files of a config.
#[derive(Debug, Clone, Default)]
pub struct WeightFiles {
    /// The `flow_lm.*` and `mimi.*` tensors of a `TTSModel`: the config's `weights_path`.
    pub bundle: Option<PathBuf>,
    /// The flow LM alone, without the `flow_lm.` prefix: `flow_lm.weights_path`, used without a
    /// bundle only, as the bundle's flow LM would replace it.
    pub flow_lm: Option<PathBuf>,
    /// The `mimi.*` tensors of a `TTSModel`, replacing those of the bundle: `mimi.weights_path`.
    pub mimi: Option<PathBuf>,
}

/// The weights as xn-ptts loads them.
pub struct Weights {
    pub vb: xn::nn::Path<xn::CpuDevice>,
}

/// Returns `true` if `path` has a `.gguf` file extension (case-insensitive).
#[must_use]
pub fn is_gguf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

/// Loads a single Pocket TTS GGUF checkpoint onto CPU with key remapping.
///
/// # Errors
///
/// Returns an error if `path` is not a `.gguf` file or cannot be opened/parsed.
pub fn load_single_vb(path: &Path) -> Result<xn::nn::Path<xn::CpuDevice>> {
    if !is_gguf_path(path) {
        bail!(
            "Only GGUF model checkpoints (.gguf) are supported at runtime; got {}",
            path.display()
        );
    }
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let reader = std::io::BufReader::new(file);
    let vb = xn::nn::VB::load_gguf_with_key_map(reader, xn::CPU, remap_key)
        .with_context(|| format!("cannot load GGUF weights in {}", path.display()))?;
    Ok(vb.root())
}

/// Loads a single bundled Pocket TTS GGUF checkpoint.
///
/// # Errors
///
/// Returns an error if no bundle path is supplied, if separate `mimi`/`flow_lm`
/// overrides are supplied, or if the checkpoint is not a valid `.gguf` file.
pub fn load(files: &WeightFiles) -> Result<Weights> {
    if files.mimi.is_some() || files.flow_lm.is_some() {
        bail!(
            "Separate mimi/flow_lm weight overrides are not supported; provide a single bundled .gguf checkpoint"
        );
    }
    let Some(bundle) = files.bundle.as_deref() else {
        bail!("No weights_path specified for the TTSModel, the model would be uninitialized");
    };
    let vb = load_single_vb(bundle)?;
    Ok(Weights { vb })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use tempfile::TempDir;

    fn build_safetensors_bytes(tensor_name: &str, values: &[f32]) -> Vec<u8> {
        let byte_len = values.len() * 4;
        let header = serde_json::json!({
            tensor_name: {
                "dtype": "F32",
                "shape": [values.len()],
                "data_offsets": [0, byte_len],
            }
        })
        .to_string();
        let header_bytes = header.as_bytes();
        let mut out = Vec::with_capacity(8 + header_bytes.len() + byte_len);
        out.extend_from_slice(&(header_bytes.len() as u64).to_le_bytes());
        out.extend_from_slice(header_bytes);
        for &v in values {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    proptest! {
        #[test]
        fn prop_safetensors_f32_round_trip(
            name in "[a-zA-Z_][a-zA-Z0-9_.]{0,24}",
            values in proptest::collection::vec(proptest::num::f32::NORMAL, 1..=32),
        ) {
            let dir = TempDir::new().expect("tempdir");
            let path = dir.path().join("test.safetensors");
            let bytes = build_safetensors_bytes(&name, &values);
            std::fs::write(&path, bytes).expect("write safetensors");

            let sf = SafetensorsFile::open(&path).expect("open safetensors");
            let (read_back, shape) = sf.read_f32(&name).expect("read_f32");
            prop_assert_eq!(shape, vec![values.len()]);
            prop_assert_eq!(read_back.len(), values.len());
            for (a, b) in read_back.iter().zip(values.iter()) {
                prop_assert_eq!(a.to_bits(), b.to_bits());
            }
        }

        #[test]
        fn prop_safetensors_open_never_panics_on_corrupt_bytes(
            raw in proptest::collection::vec(any::<u8>(), 0..=256),
        ) {
            let dir = TempDir::new().expect("tempdir");
            let path = dir.path().join("fuzz.safetensors");
            std::fs::write(&path, raw).expect("write fuzz bytes");
            let _ = SafetensorsFile::open(&path);
        }
    }

    #[test]
    fn is_gguf_path_matches_case_insensitively() {
        assert!(is_gguf_path(Path::new("model.q8.gguf")));
        assert!(is_gguf_path(Path::new("C:/models/MODEL.GGUF")));
        assert!(!is_gguf_path(Path::new("model.safetensors")));
        assert!(!is_gguf_path(Path::new("tokenizer.model")));
    }

    #[test]
    fn load_single_vb_rejects_corrupt_gguf() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("corrupt.gguf");
        std::fs::write(&path, b"not-a-valid-gguf-file").expect("write corrupt gguf");
        let err = load_single_vb(&path)
            .err()
            .expect("corrupt gguf must return Err");
        assert!(
            err.to_string().contains("cannot load GGUF weights"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn load_single_vb_rejects_model_safetensors() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("model.safetensors");
        std::fs::write(&path, build_safetensors_bytes("flow_lm.weight", &[1.0]))
            .expect("write stub safetensors");
        let err = load_single_vb(&path)
            .err()
            .expect("model.safetensors must be rejected");
        assert!(
            err.to_string().contains("Only GGUF model checkpoints"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn load_rejects_separate_mimi_override() {
        let dir = TempDir::new().expect("tempdir");
        let gguf_path = dir.path().join("model.q8.gguf");
        std::fs::write(&gguf_path, b"GGUF").expect("write stub gguf");
        let mimi_path = dir.path().join("mimi.safetensors");
        let mimi_bytes = build_safetensors_bytes("mimi.decoder.weight", &[1.0, 2.0]);
        std::fs::write(&mimi_path, mimi_bytes).expect("write stub mimi");

        let files = WeightFiles {
            bundle: Some(gguf_path),
            flow_lm: None,
            mimi: Some(mimi_path),
        };
        let err = load(&files)
            .err()
            .expect("separate mimi override must fail");
        assert!(
            err.to_string()
                .contains("Separate mimi/flow_lm weight overrides are not supported"),
            "unexpected error: {err:#}"
        );
    }
}
