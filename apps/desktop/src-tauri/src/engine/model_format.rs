//! Bounded structural preflight before handing untrusted GGUF headers to C++.
//! This checks framing/allocation arithmetic; the pinned engine still validates
//! architecture, tensor layout and model semantics. No weights are allocated.
use std::{collections::HashSet, fs::File, io::{self, BufReader, Read}, path::Path};

const HEADER_LIMIT: u64 = 64 * 1024 * 1024;
const ITEMS: u64 = 65536;
pub(crate) const INVALID: &str = "Invalid or unsupported GGUF header.";

struct Header<R> { input: R, remaining: u64 }
impl<R: Read> Header<R> {
    fn bytes(&mut self, n: u64) -> Result<Vec<u8>, String> {
        if n > self.remaining || n > 16 * 1024 * 1024 { return Err(INVALID.into()); }
        self.remaining -= n;
        let mut bytes = vec![0; n as usize];
        self.input.read_exact(&mut bytes).map_err(|_| INVALID)?;
        Ok(bytes)
    }
    fn u32(&mut self) -> Result<u32, String> { Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> Result<u64, String> { Ok(u64::from_le_bytes(self.bytes(8)?.try_into().unwrap())) }
    fn skip(&mut self, n: u64) -> Result<(), String> {
        if n > self.remaining { return Err(INVALID.into()); }
        let copied = io::copy(&mut self.input.by_ref().take(n), &mut io::sink()).map_err(|_| INVALID)?;
        if copied != n { return Err(INVALID.into()); }
        self.remaining -= n;
        Ok(())
    }
    fn string(&mut self, max: u64) -> Result<Vec<u8>, String> {
        let n = self.u64()?;
        if n > max { return Err(INVALID.into()); }
        self.bytes(n)
    }
    fn value(&mut self, kind: u32, array: bool) -> Result<(), String> {
        if kind == 8 {
            let len = self.u64()?;
            if len > 16 * 1024 * 1024 { return Err(INVALID.into()); }
            return self.skip(len);
        }
        if kind == 9 {
            if array { return Err(INVALID.into()); }
            let element = self.u32()?;
            let count = self.u64()?;
            if count > 8_000_000 || element == 9 { return Err(INVALID.into()); }
            if element == 8 {
                for _ in 0..count { self.value(element, true)?; }
                return Ok(());
            }
            return self.skip(count.checked_mul(width(element)?).ok_or(INVALID)?);
        }
        self.skip(width(kind)?)
    }
}
fn width(kind: u32) -> Result<u64, String> {
    match kind { 0 | 1 | 7 => Ok(1), 2 | 3 => Ok(2), 4..=6 => Ok(4), 10..=12 => Ok(8), _ => Err(INVALID.into()) }
}

pub fn validate_file(path: &Path) -> Result<(), String> {
    file_architecture(path).map(|_| ())
}

/// MoE/dense shape from the GGUF tensor index (delegates to `model_shape`).
pub fn model_shape(path: &Path) -> Result<super::model_shape::ModelShape, String> {
    super::model_shape::model_shape(path)
}

fn file_architecture(path: &Path) -> Result<Option<String>, String> {
    if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
        return Err("Only GGUF files can be loaded by this engine.".into());
    }
    let file = File::open(path).map_err(|_| INVALID)?;
    inspect(&file)
}

pub fn validate(file: &File) -> Result<(), String> {
    inspect(file).map(|_| ())
}

/// Read the bounded header before allocating native weights. Encoder-decoder
/// mT5 files are not supported by this app's decoder-only chat generation.
pub fn validate_chat_file(path: &Path) -> Result<(), String> {
    if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
        return Err("Only GGUF files can be loaded by this engine.".into());
    }
    let file = crate::paths::open_owned(path, false, false).map_err(|_| INVALID)?;
    validate_chat_handle(&file)
}

pub fn validate_chat_handle(file: &File) -> Result<(), String> {
    if inspect(file)?.is_some_and(|architecture| non_chat_architecture(&architecture)) {
        return Err("This model cannot chat in this app. Choose the recommended Qwen chat model instead.".into());
    }
    Ok(())
}

/// Navigation evidence only. Missing/invalid files still fail the structural
/// check on load; do not invent an architecture from a filename or repo label.
pub fn unavailable_for_chat(path: &Path) -> bool {
    file_architecture(path).ok().flatten()
        .is_some_and(|architecture| non_chat_architecture(&architecture))
}

fn non_chat_architecture(architecture: &str) -> bool { matches!(architecture, "t5" | "t5encoder" | "mt5") }

fn inspect(file: &File) -> Result<Option<String>, String> {
    use std::io::{Seek, SeekFrom};
    let mut handle = file.try_clone().map_err(|_| INVALID)?;
    handle.seek(SeekFrom::Start(0)).map_err(|_| INVALID)?;
    let md = handle.metadata().map_err(|_| INVALID)?;
    if !md.is_file() || md.len() < 24 || md.len() > crate::download::MAX_DOWNLOAD_BYTES { return Err(INVALID.into()); }
    let budget = md.len().min(HEADER_LIMIT);
    let mut h = Header { input: BufReader::new(handle), remaining: budget };
    if h.bytes(4)? != b"GGUF" || !matches!(h.u32()?, 2 | 3) { return Err(INVALID.into()); }
    let tensors = h.u64()?;
    let metadata = h.u64()?;
    if tensors == 0 || tensors > ITEMS || metadata > ITEMS { return Err(INVALID.into()); }
    let mut keys = HashSet::new();
    let mut alignment = 32u64;
    let mut architecture = None;
    for _ in 0..metadata {
        let key = h.string(4096)?;
        if key.is_empty() || key.contains(&0) || !keys.insert(key.clone()) { return Err(INVALID.into()); }
        let kind = h.u32()?;
        if key == b"general.alignment" {
            if kind != 4 { return Err(INVALID.into()); }
            alignment = u64::from(h.u32()?);
            if !alignment.is_power_of_two() || alignment > 4096 { return Err(INVALID.into()); }
        } else if key == b"general.architecture" {
            if kind != 8 { return Err(INVALID.into()); }
            let value = h.string(128)?;
            if value.is_empty() || value.contains(&0) { return Err(INVALID.into()); }
            architecture = Some(String::from_utf8(value).map_err(|_| INVALID)?.to_ascii_lowercase());
        } else { h.value(kind, false)?; }
    }
    let mut names = HashSet::new();
    let mut ranges = Vec::new();
    for _ in 0..tensors {
        let name = h.string(63)?; // Pinned ggml tensor name is a 64-byte C string.
        if name.is_empty() || name.contains(&0) || !names.insert(name) { return Err(INVALID.into()); }
        let dims = h.u32()?;
        if !(1..=4).contains(&dims) { return Err(INVALID.into()); }
        let mut elements = 1u64;
        for _ in 0..dims {
            let n = h.u64()?;
            if n == 0 { return Err(INVALID.into()); }
            elements = elements.checked_mul(n).filter(|n| *n <= i64::MAX as u64).ok_or(INVALID)?;
        }
        let kind = h.u32()?;
        if !matches!(kind, 0..=3 | 6..=30 | 34 | 35 | 39..=42) { return Err(INVALID.into()); }
        let offset = h.u64()?;
        if offset % alignment != 0 { return Err(INVALID.into()); }
        // Even the smallest supported quantization needs at least one bit per
        // element. The native reader checks the exact type's block size next.
        ranges.push((offset, elements.div_ceil(8)));
    }
    let used = budget - h.remaining;
    let base = used.checked_add(alignment - 1).ok_or(INVALID)? / alignment * alignment;
    for (offset, minimum) in ranges {
        if base.checked_add(offset).and_then(|n| n.checked_add(minimum)).map_or(true, |end| end > md.len()) { return Err(INVALID.into()); }
    }
    Ok(architecture)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn fixture() -> Vec<u8> {
        let mut b = b"GGUF".to_vec(); b.extend(3u32.to_le_bytes());
        b.extend(1u64.to_le_bytes()); b.extend(0u64.to_le_bytes());
        b.extend(1u64.to_le_bytes()); b.push(b'w'); b.extend(1u32.to_le_bytes());
        b.extend(8u64.to_le_bytes()); b.extend(0u32.to_le_bytes()); b.extend(0u64.to_le_bytes());
        b.resize(96, 0); b
    }
    fn check(bytes: &[u8]) -> Result<(), String> {
        let mut f = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut f, bytes).unwrap(); validate(&f)
    }
    #[test]
    fn accepts_a_structural_gguf_without_loading_weights() { assert!(check(&fixture()).is_ok()); }
    #[test]
    fn malformed_headers_reject_without_panics_or_unbounded_allocation() {
        let good = fixture();
        for len in 0..64 { assert!(check(&good[..len]).is_err(), "accepted truncation {len}"); }
        for (at, data) in [(0, b"PK00".to_vec()), (4, 99u32.to_le_bytes().to_vec()),
            (8, u64::MAX.to_le_bytes().to_vec()), (16, u64::MAX.to_le_bytes().to_vec()),
            (24, u64::MAX.to_le_bytes().to_vec()), (33, 5u32.to_le_bytes().to_vec()),
            (37, u64::MAX.to_le_bytes().to_vec()), (45, 4u32.to_le_bytes().to_vec()),
            (49, u64::MAX.to_le_bytes().to_vec())] {
            let mut bad = good.clone(); bad[at..at+data.len()].copy_from_slice(&data);
            assert!(check(&bad).is_err(), "accepted mutation at {at}");
        }
    }
    #[test]
    fn expected_format_is_required_even_with_gguf_magic() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["weights.bin", "weights.safetensors", "weights.npz", "weights.py"] {
            let path = dir.path().join(name); std::fs::write(&path, fixture()).unwrap();
            assert!(validate_file(&path).is_err());
        }
    }

    pub(crate) fn architecture_fixture(architecture: &str) -> Vec<u8> {
        let mut b = fixture();
        b[16..24].copy_from_slice(&1u64.to_le_bytes());
        let mut kv = (20u64).to_le_bytes().to_vec();
        kv.extend(b"general.architecture"); kv.extend(8u32.to_le_bytes());
        kv.extend((architecture.len() as u64).to_le_bytes()); kv.extend(architecture.as_bytes());
        b.splice(24..24, kv);
        let padded = b.len().div_ceil(32) * 32;
        b.resize(padded + 32, 0);
        b
    }

    #[test]
    fn encoder_decoder_files_are_unavailable_for_chat_even_when_renamed() {
        let dir = tempfile::tempdir().unwrap();
        for architecture in ["t5", "mt5", "t5encoder", "T5"] {
            let path = dir.path().join("renamed-friendly-chat.gguf");
            std::fs::write(&path, architecture_fixture(architecture)).unwrap();
            assert!(validate_file(&path).is_ok(), "a valid file is distinct from chat support");
            assert!(unavailable_for_chat(&path));
            let reason = validate_chat_file(&path).unwrap_err();
            assert!(reason.contains("cannot chat") && reason.contains("Qwen"));
            assert!(!super::super::selection::chat_candidate(dir.path(), "m", &path));
        }
        let path = dir.path().join("cendol-mt5-in-name-only.gguf");
        std::fs::write(&path, architecture_fixture("qwen2")).unwrap();
        assert!(validate_chat_file(&path).is_ok());
        assert!(!unavailable_for_chat(&path));
        assert!(super::super::selection::chat_candidate(dir.path(), "m", &path));
    }

    #[test]
    fn architecture_metadata_is_bounded_and_duplicate_keys_reject() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        for architecture in ["".to_string(), "x".repeat(129), "t5\0".to_string()] {
            std::fs::write(&path, architecture_fixture(&architecture)).unwrap();
            assert!(validate_chat_file(&path).is_err());
        }
        let good = architecture_fixture("qwen2");
        let mut duplicate = good.clone();
        duplicate[16..24].copy_from_slice(&2u64.to_le_bytes());
        duplicate.splice(24..24, good[24..69].iter().copied());
        assert!(check(&duplicate).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn chat_preflight_uses_the_verified_handle_after_path_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.gguf");
        std::fs::write(&path, architecture_fixture("qwen2")).unwrap();
        let file = crate::paths::open_owned(&path, false, false).unwrap();
        std::fs::rename(&path, dir.path().join("verified.gguf")).unwrap();
        std::fs::write(&path, architecture_fixture("t5")).unwrap();
        assert!(validate_chat_handle(&file).is_ok());
        assert!(validate_chat_file(&path).is_err());
    }
}
