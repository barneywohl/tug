//! GGUF tensor-index shape for fit and run planning (no weight reads).

use serde::{Deserialize, Serialize};
use regex::Regex;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::OnceLock;

use super::model_format::INVALID;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelShape {
    pub arch: Option<String>,
    pub layers: u32,
    pub expert_count: u32,
    pub expert_used: u32,
    pub total_bytes: u64,
    pub expert_bytes: u64,
    pub shared_bytes: u64,
    pub active_expert_bytes_per_token: u64,
}

impl ModelShape {
    /// Mixture-of-experts with routed expert tensors. Dense models never stream.
    pub fn is_moe(&self) -> bool {
        self.expert_count > 1 && self.expert_used > 0 && self.expert_bytes > 0
    }
}

struct Header<R> {
    input: R,
    remaining: u64,
}

impl<R: Read> Header<R> {
    fn bytes(&mut self, n: u64) -> Result<Vec<u8>, String> {
        if n > self.remaining || n > 16 * 1024 * 1024 {
            return Err(INVALID.into());
        }
        self.remaining -= n;
        let mut buf = vec![0; n as usize];
        self.input.read_exact(&mut buf).map_err(|_| INVALID)?;
        Ok(buf)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap()))
    }
    fn skip(&mut self, n: u64) -> Result<(), String> {
        if n > self.remaining {
            return Err(INVALID.into());
        }
        let copied = std::io::copy(&mut self.input.by_ref().take(n), &mut std::io::sink())
            .map_err(|_| INVALID)?;
        if copied != n {
            return Err(INVALID.into());
        }
        self.remaining -= n;
        Ok(())
    }
    fn string(&mut self, max: u64) -> Result<Vec<u8>, String> {
        let n = self.u64()?;
        if n > max {
            return Err(INVALID.into());
        }
        self.bytes(n)
    }
    fn value(&mut self, kind: u32, array: bool) -> Result<(), String> {
        if kind == 8 {
            let len = self.u64()?;
            if len > 16 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            return self.skip(len);
        }
        if kind == 9 {
            if array {
                return Err(INVALID.into());
            }
            let element = self.u32()?;
            let count = self.u64()?;
            if count > 8_000_000 || element == 9 {
                return Err(INVALID.into());
            }
            if element == 8 {
                for _ in 0..count {
                    self.value(element, true)?;
                }
                return Ok(());
            }
            return self.skip(count.checked_mul(width(element)?).ok_or(INVALID)?);
        }
        self.skip(width(kind)?)
    }
}

fn width(kind: u32) -> Result<u64, String> {
    match kind {
        0 | 1 | 7 => Ok(1),
        2 | 3 => Ok(2),
        4..=6 => Ok(4),
        10..=12 => Ok(8),
        _ => Err(INVALID.into()),
    }
}

fn expert_tensor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\.ffn_(up|down|gate)_(ch|)exps").expect("expert tensor regex"))
}

pub fn model_shape(path: &Path) -> Result<ModelShape, String> {
    super::model_format::validate_file(path)?;
    let file = File::open(path).map_err(|_| INVALID)?;
    read_shape(&file, file.metadata().map_err(|_| INVALID)?.len())
}

pub fn model_shape_from_file(file: &File) -> Result<ModelShape, String> {
    super::model_format::validate(file)?;
    read_shape(file, file.metadata().map_err(|_| INVALID)?.len())
}

fn read_shape(file: &File, file_len: u64) -> Result<ModelShape, String> {
    use std::io::{Seek, SeekFrom};
    let mut handle = file.try_clone().map_err(|_| INVALID)?;
    handle.seek(SeekFrom::Start(0)).map_err(|_| INVALID)?;
    const HEADER_LIMIT: u64 = 64 * 1024 * 1024;
    const ITEMS: u64 = 65536;
    if file_len < 24 || file_len > crate::download::MAX_DOWNLOAD_BYTES {
        return Err(INVALID.into());
    }
    let budget = file_len.min(HEADER_LIMIT);
    let mut h = Header {
        input: BufReader::new(handle),
        remaining: budget,
    };
    if h.bytes(4)? != b"GGUF" || !matches!(h.u32()?, 2 | 3) {
        return Err(INVALID.into());
    }
    let tensors = h.u64()?;
    let metadata = h.u64()?;
    if tensors == 0 || tensors > ITEMS || metadata > ITEMS {
        return Err(INVALID.into());
    }
    let mut keys = HashSet::new();
    let mut arch = None;
    let mut layers = 0u32;
    let mut expert_count = 0u32;
    let mut expert_used = 0u32;
    let mut alignment = 32u32;
    for _ in 0..metadata {
        let key = h.string(4096)?;
        if key.is_empty() || key.contains(&0) || !keys.insert(key.clone()) {
            return Err(INVALID.into());
        }
        let kind = h.u32()?;
        let key_str = String::from_utf8_lossy(&key);
        if key_str == "general.architecture" {
            if kind != 8 {
                return Err(INVALID.into());
            }
            let value = h.string(128)?;
            arch = Some(String::from_utf8(value).map_err(|_| INVALID)?.to_ascii_lowercase());
        } else if key_str == "general.alignment" {
            if kind == 4 {
                alignment = h.u32()?;
                if alignment == 0 || !alignment.is_power_of_two() || alignment > 1 << 20 {
                    return Err(INVALID.into());
                }
            } else {
                h.value(kind, false)?;
            }
        } else if key_str.ends_with(".block_count") {
            if kind == 4 {
                layers = h.u32()?;
            } else {
                h.value(kind, false)?;
            }
        } else if key_str.ends_with(".expert_count") {
            if kind == 4 {
                expert_count = h.u32()?;
            } else {
                h.value(kind, false)?;
            }
        } else if key_str.ends_with(".expert_used_count") {
            if kind == 4 {
                expert_used = h.u32()?;
            } else {
                h.value(kind, false)?;
            }
        } else {
            h.value(kind, false)?;
        }
    }
    let re = expert_tensor_re();
    // Exact bytes from the tensor index: each tensor's payload runs from its
    // offset to the next tensor's offset (the last one to the end of file).
    // No per-type size guesses; the native loader re-validates everything.
    let mut index: Vec<(u64, bool)> = Vec::with_capacity(tensors as usize);
    for _ in 0..tensors {
        let name = h.string(256)?;
        let name_str = String::from_utf8_lossy(&name);
        let dims = h.u32()?;
        if !(1..=4).contains(&dims) {
            return Err(INVALID.into());
        }
        for _ in 0..dims {
            if h.u64()? == 0 {
                return Err(INVALID.into());
            }
        }
        let _kind = h.u32()?;
        let offset = h.u64()?;
        index.push((offset, re.is_match(&name_str)));
    }
    let header_end = budget - h.remaining;
    let align = alignment as u64;
    let data_start = header_end.div_ceil(align).checked_mul(align).ok_or(INVALID)?;
    let data_len = file_len.checked_sub(data_start).ok_or(INVALID)?;
    index.sort_unstable_by_key(|(offset, _)| *offset);
    let mut expert_bytes = 0u64;
    let mut shared_bytes = 0u64;
    for (n, (offset, expert)) in index.iter().enumerate() {
        let end = index.get(n + 1).map(|(next, _)| *next).unwrap_or(data_len);
        if *offset % align != 0 || end <= *offset || end > data_len {
            return Err(INVALID.into());
        }
        let size = end - offset;
        if *expert {
            expert_bytes += size;
        } else {
            shared_bytes += size;
        }
    }
    // Metadata, tokenizer and padding are resident too: count them as shared.
    shared_bytes += file_len - expert_bytes - shared_bytes;
    // Bytes of routed experts touched per token across all layers:
    // expert_used of expert_count experts in every MoE layer.
    let active_expert_bytes_per_token = if expert_count > 1 && expert_used > 0 && expert_bytes > 0 {
        ((expert_bytes as u128 * expert_used.min(expert_count) as u128) / expert_count as u128) as u64
    } else {
        0
    };
    Ok(ModelShape {
        arch,
        layers,
        expert_count,
        expert_used,
        total_bytes: file_len,
        expert_bytes,
        shared_bytes,
        active_expert_bytes_per_token,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gguf(tensors: &[(&str, u64)], expert_count: u32, expert_used: u32) -> tempfile::NamedTempFile {
        let mut b = Vec::new();
        b.extend_from_slice(b"GGUF");
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&(tensors.len() as u64).to_le_bytes());
        let kv: Vec<(&str, u32)> = vec![("arch.block_count", 2), ("arch.expert_count", expert_count), ("arch.expert_used_count", expert_used)];
        b.extend_from_slice(&((kv.len() + 1) as u64).to_le_bytes());
        b.extend_from_slice(&(20u64).to_le_bytes()); b.extend_from_slice(b"general.architecture");
        b.extend_from_slice(&8u32.to_le_bytes()); b.extend_from_slice(&4u64.to_le_bytes()); b.extend_from_slice(b"arch");
        for (k, v) in &kv {
            b.extend_from_slice(&(k.len() as u64).to_le_bytes()); b.extend_from_slice(k.as_bytes());
            b.extend_from_slice(&4u32.to_le_bytes()); b.extend_from_slice(&v.to_le_bytes());
        }
        let mut offset = 0u64;
        for (name, size) in tensors {
            b.extend_from_slice(&(name.len() as u64).to_le_bytes()); b.extend_from_slice(name.as_bytes());
            b.extend_from_slice(&1u32.to_le_bytes()); b.extend_from_slice(&size.to_le_bytes());
            b.extend_from_slice(&1u32.to_le_bytes()); // F16: payload size comes from offsets, not type
            b.extend_from_slice(&offset.to_le_bytes());
            offset += size.div_ceil(32) * 32;
        }
        while b.len() % 32 != 0 { b.push(0); }
        b.resize(b.len() + offset as usize, 0);
        let mut f = tempfile::Builder::new().suffix(".gguf").tempfile().unwrap();
        f.write_all(&b).unwrap();
        f
    }

    #[test]
    fn dense_shape_has_no_experts() {
        let f = gguf(&[("blk.0.attn_q.weight", 4096), ("blk.0.ffn_up.weight", 8192)], 0, 0);
        let s = read_shape(f.as_file(), f.as_file().metadata().unwrap().len()).unwrap();
        assert_eq!(s.expert_bytes, 0);
        assert!(!s.is_moe());
        assert_eq!(s.active_expert_bytes_per_token, 0);
        assert_eq!(s.shared_bytes, s.total_bytes);
    }

    #[test]
    fn moe_expert_bytes_come_from_tensor_offsets() {
        let f = gguf(&[
            ("blk.0.attn_q.weight", 1024),
            ("blk.0.ffn_up_exps.weight", 64 * 1024),
            ("blk.0.ffn_down_exps.weight", 64 * 1024),
            ("blk.1.ffn_gate_exps.weight", 64 * 1024),
        ], 8, 2);
        let s = read_shape(f.as_file(), f.as_file().metadata().unwrap().len()).unwrap();
        assert!(s.is_moe());
        assert_eq!(s.expert_bytes, 3 * 64 * 1024);
        assert_eq!(s.active_expert_bytes_per_token, 3 * 64 * 1024 * 2 / 8);
        assert_eq!(s.expert_bytes + s.shared_bytes, s.total_bytes);
    }

    #[test]
    fn truncated_data_is_rejected() {
        let f = gguf(&[("blk.0.ffn_up_exps.weight", 4096), ("blk.1.ffn_up_exps.weight", 4096)], 8, 2);
        let len = f.as_file().metadata().unwrap().len();
        assert!(read_shape(f.as_file(), len - 5000).is_err());
    }
}
