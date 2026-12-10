//! GGUF v2/v3 header and key-value metadata reader (ADR 0024 §5).
//!
//! Parses only the header and the key-value section (little-endian) and never
//! reads tensor descriptors or tensor data.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

/// GGUF file magic (`"GGUF"`).
pub const GGUF_MAGIC: &[u8; 4] = b"GGUF";

/// Maximum string byte length accepted for a single metadata key or string value (16 MiB).
const MAX_STRING_LEN: u64 = 16 * 1024 * 1024;
/// Maximum array element count accepted in a metadata entry (4 million).
const MAX_ARRAY_LEN: u64 = 4 * 1024 * 1024;
/// Maximum metadata key-value count accepted in a header (65,536).
const MAX_KV_COUNT: u64 = 65_536;

/// Sampling parameters found in a model's `general.sampling.*` GGUF metadata keys.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GgufSampling {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_penalty: Option<f32>,
    /// All numeric `general.sampling.<key>` values found in the file, keyed by suffix.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, f32>,
}

/// Extracted architecture, sizing and sampling metadata from a GGUF v2 or v3 file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GgufMetadata {
    pub version: u32,
    pub tensor_count: u64,
    pub kv_count: u64,
    pub architecture: Option<String>,
    pub name: Option<String>,
    pub block_count: Option<u32>,
    pub context_length: Option<u32>,
    pub embedding_length: Option<u32>,
    pub head_count: Option<u32>,
    pub head_count_kv: Option<u32>,
    /// Number of MoE experts (`0` when missing or dense).
    pub expert_count: u32,
    /// MoE experts active per token (`0` when missing or dense).
    #[serde(default)]
    pub expert_used_count: u32,
    /// True when `tokenizer.chat_template` is present in the header.
    pub has_chat_template: bool,
    pub sampling: GgufSampling,
}

#[derive(Debug, Clone)]
enum Scalar {
    UInt(u64),
    Int(i64),
    Float(f64),
    Bool,
    Str(String),
}

impl Scalar {
    fn as_u32(&self) -> Option<u32> {
        match *self {
            Scalar::UInt(v) => u32::try_from(v).ok(),
            Scalar::Int(v) if v >= 0 => u32::try_from(v as u64).ok(),
            _ => None,
        }
    }

    fn as_i32(&self) -> Option<i32> {
        match *self {
            Scalar::Int(v) => i32::try_from(v).ok(),
            Scalar::UInt(v) => i32::try_from(v).ok(),
            Scalar::Float(v) => Some(v as i32),
            _ => None,
        }
    }

    fn as_f32(&self) -> Option<f32> {
        match *self {
            Scalar::Float(v) => Some(v as f32),
            Scalar::Int(v) => Some(v as f32),
            Scalar::UInt(v) => Some(v as f32),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Scalar::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Read GGUF v2 or v3 metadata from `path` without reading tensor data.
pub fn read_metadata(path: &Path) -> Result<GgufMetadata, String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_metadata(BufReader::new(file)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse GGUF v2 or v3 metadata from any byte stream.
pub fn parse_metadata<R: Read>(mut r: R) -> Result<GgufMetadata, String> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).map_err(|e| format!("cannot read GGUF magic: {e}"))?;
    if &magic != GGUF_MAGIC {
        return Err(format!("not a GGUF file (bad magic {:?})", magic));
    }

    let version = read_u32(&mut r)?;
    if version != 2 && version != 3 {
        return Err(format!("unsupported GGUF version {version} (expected 2 or 3)"));
    }

    let tensor_count = read_u64(&mut r)?;
    let kv_count = read_u64(&mut r)?;
    if kv_count > MAX_KV_COUNT {
        return Err(format!("GGUF kv_count {kv_count} exceeds limit {MAX_KV_COUNT}"));
    }

    let mut scalars: BTreeMap<String, Scalar> = BTreeMap::new();
    let mut has_chat_template = false;

    for _ in 0..kv_count {
        let key = read_string(&mut r)?;
        let vtype = read_u32(&mut r)?;
        if key == "tokenizer.chat_template" {
            has_chat_template = true;
            skip_value(&mut r, vtype, 0)?;
            continue;
        }
        if is_relevant_key(&key) {
            if let Some(val) = read_Relevant(&mut r, vtype)? {
                scalars.insert(key, val);
            }
        } else {
            skip_value(&mut r, vtype, 0)?;
        }
    }

    let architecture = scalars.get("general.architecture").and_then(Scalar::as_str).map(str::to_string);
    let name = scalars.get("general.name").and_then(Scalar::as_str).map(str::to_string);

    let lookup_arch_u32 = |suffix: &str| -> Option<u32> {
        if let Some(arch) = &architecture {
            if let Some(v) = scalars.get(&format!("{arch}.{suffix}")).and_then(Scalar::as_u32) {
                return Some(v);
            }
        }
        let dot_suffix = format!(".{suffix}");
        scalars
            .iter()
            .find(|(k, _)| k.ends_with(&dot_suffix))
            .and_then(|(_, v)| v.as_u32())
    };

    let block_count = lookup_arch_u32("block_count");
    let context_length = lookup_arch_u32("context_length");
    let embedding_length = lookup_arch_u32("embedding_length");
    let head_count = lookup_arch_u32("attention.head_count");
    let head_count_kv = lookup_arch_u32("attention.head_count_kv");
    let expert_count = lookup_arch_u32("expert_count").unwrap_or(0);
    let expert_used_count = lookup_arch_u32("expert_used_count").unwrap_or(0);

    let mut sampling = GgufSampling::default();
    for (k, v) in &scalars {
        if let Some(sub) = k.strip_prefix("general.sampling.") {
            if let Some(f) = v.as_f32() {
                sampling.extra.insert(sub.to_string(), f);
            }
            match sub {
                "temp" => sampling.temp = v.as_f32(),
                "top_p" => sampling.top_p = v.as_f32(),
                "top_k" => sampling.top_k = v.as_i32(),
                "min_p" => sampling.min_p = v.as_f32(),
                "presence_penalty" | "penalty_present" => sampling.presence_penalty = v.as_f32(),
                "repeat_penalty" | "penalty_repeat" => sampling.repeat_penalty = v.as_f32(),
                _ => {}
            }
        }
    }

    Ok(GgufMetadata {
        version,
        tensor_count,
        kv_count,
        architecture,
        name,
        block_count,
        context_length,
        embedding_length,
        head_count,
        head_count_kv,
        expert_count,
        expert_used_count,
        has_chat_template,
        sampling,
    })
}

fn is_relevant_key(key: &str) -> bool {
    key == "general.architecture"
        || key == "general.name"
        || key.starts_with("general.sampling.")
        || key.ends_with(".block_count")
        || key.ends_with(".context_length")
        || key.ends_with(".embedding_length")
        || key.ends_with(".attention.head_count")
        || key.ends_with(".attention.head_count_kv")
        || key.ends_with(".expert_count")
        || key.ends_with(".expert_used_count")
}

/// Read a scalar (or first element of an integer array for head counts) for a relevant key.
#[allow(non_snake_case)]
fn read_Relevant<R: Read>(r: &mut R, vtype: u32) -> Result<Option<Scalar>, String> {
    if vtype == 9 {
        // Array: some models store per-layer head_count or head_count_kv as an integer array.
        let elem_type = read_u32(r)?;
        let count = read_u64(r)?;
        if count > MAX_ARRAY_LEN {
            return Err(format!("GGUF array count {count} exceeds limit"));
        }
        if count == 0 {
            return Ok(None);
        }
        let first = if elem_type != 9 {
            read_scalar(r, elem_type)?
        } else {
            skip_value(r, elem_type, 1)?;
            None
        };
        for _ in 1..count {
            skip_value(r, elem_type, 1)?;
        }
        return Ok(first);
    }
    read_scalar(r, vtype)
}

fn read_scalar<R: Read>(r: &mut R, vtype: u32) -> Result<Option<Scalar>, String> {
    match vtype {
        0 => Ok(Some(Scalar::UInt(read_u8(r)? as u64))),
        1 => Ok(Some(Scalar::Int(read_u8(r)? as i8 as i64))),
        2 => Ok(Some(Scalar::UInt(read_u16(r)? as u64))),
        3 => Ok(Some(Scalar::Int(read_u16(r)? as i16 as i64))),
        4 => Ok(Some(Scalar::UInt(read_u32(r)? as u64))),
        5 => Ok(Some(Scalar::Int(read_u32(r)? as i32 as i64))),
        6 => Ok(Some(Scalar::Float(f32::from_bits(read_u32(r)?) as f64))),
        7 => {
            let _ = read_u8(r)?;
            Ok(Some(Scalar::Bool))
        }
        8 => Ok(Some(Scalar::Str(read_string(r)?))),
        10 => Ok(Some(Scalar::UInt(read_u64(r)?))),
        11 => Ok(Some(Scalar::Int(read_u64(r)? as i64))),
        12 => Ok(Some(Scalar::Float(f64::from_bits(read_u64(r)?)))),
        other => Err(format!("unknown GGUF value type {other}")),
    }
}

fn skip_value<R: Read>(r: &mut R, vtype: u32, depth: u32) -> Result<(), String> {
    if depth > 4 {
        return Err("nested GGUF array depth exceeded".into());
    }
    match vtype {
        0 | 1 | 7 => skip_bytes(r, 1),
        2 | 3 => skip_bytes(r, 2),
        4..=6 => skip_bytes(r, 4),
        10..=12 => skip_bytes(r, 8),
        8 => {
            let len = read_u64(r)?;
            if len > MAX_STRING_LEN {
                return Err(format!("GGUF string length {len} exceeds limit"));
            }
            skip_bytes(r, len)
        }
        9 => {
            let elem_type = read_u32(r)?;
            let count = read_u64(r)?;
            if count > MAX_ARRAY_LEN {
                return Err(format!("GGUF array count {count} exceeds limit"));
            }
            let fixed = match elem_type {
                0 | 1 | 7 => Some(1u64),
                2 | 3 => Some(2),
                4..=6 => Some(4),
                10..=12 => Some(8),
                _ => None,
            };
            if let Some(sz) = fixed {
                skip_bytes(r, count.saturating_mul(sz))
            } else {
                for _ in 0..count {
                    skip_value(r, elem_type, depth + 1)?;
                }
                Ok(())
            }
        }
        other => Err(format!("unknown GGUF value type {other}")),
    }
}

fn skip_bytes<R: Read>(r: &mut R, n: u64) -> Result<(), String> {
    let copied = io::copy(&mut r.take(n), &mut io::sink()).map_err(|e| format!("unexpected EOF in GGUF header: {e}"))?;
    if copied < n {
        return Err("unexpected EOF while skipping GGUF value".into());
    }
    Ok(())
}

fn read_u8<R: Read>(r: &mut R) -> Result<u8, String> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b).map_err(|e| format!("unexpected EOF in GGUF header: {e}"))?;
    Ok(b[0])
}

fn read_u16<R: Read>(r: &mut R) -> Result<u16, String> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b).map_err(|e| format!("unexpected EOF in GGUF header: {e}"))?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| format!("unexpected EOF in GGUF header: {e}"))?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64<R: Read>(r: &mut R) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| format!("unexpected EOF in GGUF header: {e}"))?;
    Ok(u64::from_le_bytes(b))
}

fn read_string<R: Read>(r: &mut R) -> Result<String, String> {
    let len = read_u64(r)?;
    if len > MAX_STRING_LEN {
        return Err(format!("GGUF string length {len} exceeds limit"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf).map_err(|e| format!("unexpected EOF in GGUF string: {e}"))?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct GgufWriter {
        buf: Vec<u8>,
        kvs: Vec<Vec<u8>>,
        version: u32,
        tensors: u64,
    }

    impl GgufWriter {
        fn new(version: u32, tensors: u64) -> Self {
            Self { buf: Vec::new(), kvs: Vec::new(), version, tensors }
        }

        fn push_key(entry: &mut Vec<u8>, k: &str) {
            entry.extend_from_slice(&(k.len() as u64).to_le_bytes());
            entry.extend_from_slice(k.as_bytes());
        }

        fn add_str(&mut self, k: &str, v: &str) {
            let mut e = Vec::new();
            Self::push_key(&mut e, k);
            e.extend_from_slice(&8u32.to_le_bytes());
            e.extend_from_slice(&(v.len() as u64).to_le_bytes());
            e.extend_from_slice(v.as_bytes());
            self.kvs.push(e);
        }

        fn add_u32(&mut self, k: &str, v: u32) {
            let mut e = Vec::new();
            Self::push_key(&mut e, k);
            e.extend_from_slice(&4u32.to_le_bytes());
            e.extend_from_slice(&v.to_le_bytes());
            self.kvs.push(e);
        }

        fn add_i32(&mut self, k: &str, v: i32) {
            let mut e = Vec::new();
            Self::push_key(&mut e, k);
            e.extend_from_slice(&5u32.to_le_bytes());
            e.extend_from_slice(&v.to_le_bytes());
            self.kvs.push(e);
        }

        fn add_f32(&mut self, k: &str, v: f32) {
            let mut e = Vec::new();
            Self::push_key(&mut e, k);
            e.extend_from_slice(&6u32.to_le_bytes());
            e.extend_from_slice(&v.to_bits().to_le_bytes());
            self.kvs.push(e);
        }

        fn add_u32_array(&mut self, k: &str, vals: &[u32]) {
            let mut e = Vec::new();
            Self::push_key(&mut e, k);
            e.extend_from_slice(&9u32.to_le_bytes());
            e.extend_from_slice(&4u32.to_le_bytes());
            e.extend_from_slice(&(vals.len() as u64).to_le_bytes());
            for v in vals {
                e.extend_from_slice(&v.to_le_bytes());
            }
            self.kvs.push(e);
        }

        fn finish(mut self) -> Vec<u8> {
            self.buf.extend_from_slice(GGUF_MAGIC);
            self.buf.extend_from_slice(&self.version.to_le_bytes());
            self.buf.extend_from_slice(&self.tensors.to_le_bytes());
            self.buf.extend_from_slice(&(self.kvs.len() as u64).to_le_bytes());
            for kv in self.kvs {
                self.buf.extend_from_slice(&kv);
            }
            // Append trailing tensor garbage that must never be parsed.
            self.buf.extend_from_slice(&[0xff; 64]);
            self.buf
        }
    }

    #[test]
    fn parses_synthetic_v3_gguf_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-v3.gguf");

        let mut w = GgufWriter::new(3, 290);
        w.add_str("general.architecture", "qwen3moe");
        w.add_str("general.name", "Qwen3-Coder-30B-A3B");
        w.add_u32("qwen3moe.block_count", 48);
        w.add_u32("qwen3moe.context_length", 32768);
        w.add_u32("qwen3moe.embedding_length", 2048);
        w.add_u32("qwen3moe.attention.head_count", 32);
        w.add_u32("qwen3moe.attention.head_count_kv", 4);
        w.add_u32("qwen3moe.expert_count", 128);
        w.add_u32("qwen3moe.expert_used_count", 8);
        w.add_u32_array("tokenizer.ggml.token_type", &[1, 2, 3, 4]);
        w.add_str("tokenizer.chat_template", "{% for message in messages %}{{ message.content }}{% endfor %}");
        w.add_f32("general.sampling.temp", 0.65);
        w.add_f32("general.sampling.top_p", 0.85);
        w.add_i32("general.sampling.top_k", 40);
        w.add_f32("general.sampling.min_p", 0.05);
        w.add_f32("general.sampling.repeat_penalty", 1.05);

        std::fs::write(&path, w.finish()).unwrap();

        let meta = read_metadata(&path).unwrap();
        assert_eq!(meta.version, 3);
        assert_eq!(meta.tensor_count, 290);
        assert_eq!(meta.architecture.as_deref(), Some("qwen3moe"));
        assert_eq!(meta.name.as_deref(), Some("Qwen3-Coder-30B-A3B"));
        assert_eq!(meta.block_count, Some(48));
        assert_eq!(meta.context_length, Some(32768));
        assert_eq!(meta.embedding_length, Some(2048));
        assert_eq!(meta.head_count, Some(32));
        assert_eq!(meta.head_count_kv, Some(4));
        assert_eq!(meta.expert_count, 128);
        assert_eq!(meta.expert_used_count, 8);
        assert!(meta.has_chat_template);
        assert_eq!(meta.sampling.temp, Some(0.65));
        assert_eq!(meta.sampling.top_p, Some(0.85));
        assert_eq!(meta.sampling.top_k, Some(40));
        assert_eq!(meta.sampling.min_p, Some(0.05));
        assert_eq!(meta.sampling.repeat_penalty, Some(1.05));
    }

    #[test]
    fn parses_v2_and_rejects_invalid_headers() {
        let mut w = GgufWriter::new(2, 10);
        w.add_str("general.architecture", "llama");
        w.add_u32("llama.block_count", 32);
        let bytes = w.finish();
        let meta = parse_metadata(&bytes[..]).unwrap();
        assert_eq!(meta.version, 2);
        assert_eq!(meta.block_count, Some(32));
        assert_eq!(meta.expert_count, 0);
        assert!(!meta.has_chat_template);

        assert!(parse_metadata(&b"NOTG"[..]).is_err());
        let mut bad_ver = Vec::from(&b"GGUF"[..]);
        bad_ver.extend_from_slice(&1u32.to_le_bytes());
        assert!(parse_metadata(&bad_ver[..]).is_err());
    }
}
