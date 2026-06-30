//! Safe conversion helpers between ABI types and Rust types.
//!
//! These are shared utilities used by both the host (ksbh-core) and the
//! SDK (ksbh-modules-sdk) to marshal data across the FFI boundary.

use crate::prelude::{KSBHBytes, KSBHKVString, KSBHString};
use ::std::collections::HashMap;

impl KSBHBytes {
    /// Decode ABI bytes into a Rust byte slice.
    ///
    /// Returns `&[]` for null pointers or zero-length data.
    /// The caller must ensure `ptr` is valid for the returned lifetime.
    pub fn as_slice(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            return &[];
        }
        unsafe { ::std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Create `KSBHBytes` from a Rust byte slice.
    ///
    /// The returned value borrows from `slice` — the caller must ensure
    /// `slice` outlives usage across the FFI boundary.
    pub fn from_slice(slice: &[u8]) -> Self {
        Self {
            ptr: slice.as_ptr(),
            len: slice.len(),
        }
    }
}

impl KSBHString {
    /// Decode an ABI string into a Rust `&str`.
    ///
    /// Returns `""` for null pointers or zero-length data.
    /// Returns an empty string on invalid UTF-8.
    pub fn as_str(&self) -> &str {
        let bytes = self.inner.as_slice();
        ::std::str::from_utf8(bytes).unwrap_or("")
    }

    /// Create a `KSBHString` from a Rust `&str`.
    ///
    /// The returned value borrows from `s`.
    pub fn from_str(s: &str) -> Self {
        Self {
            inner: KSBHBytes::from_slice(s.as_bytes()),
        }
    }
}

/// Build a `Vec<KSBHKVString>` from string key-value pairs.
///
/// This is used by the host to construct the config and query-param
/// slices passed to modules.
pub fn build_kv_entries<'a, I>(pairs: I) -> Vec<KSBHKVString>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    pairs
        .into_iter()
        .map(|(key, value)| KSBHKVString {
            key: KSBHString::from_str(key),
            value: KSBHString::from_str(value),
        })
        .collect()
}

/// Encode a slice of `(&str, &str)` pairs into a compact blob.
///
/// Format (little-endian):
/// ```text
/// [u16] entry_count
/// For each entry:
///   [u16] key_len
///   [u8 × key_len] key bytes (UTF-8)
///   [u16] val_len
///   [u8 × val_len] value bytes (UTF-8)
/// ```
pub fn encode_config_blob(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (k, v) in entries {
        buf.extend_from_slice(&(k.len() as u16).to_le_bytes());
        buf.extend_from_slice(k.as_bytes());
        buf.extend_from_slice(&(v.len() as u16).to_le_bytes());
        buf.extend_from_slice(v.as_bytes());
    }
    buf
}

/// Decode a blob produced by [`encode_config_blob`] into a `HashMap<&str,
/// &str>` that borrows from the blob data.
pub fn decode_config_blob(data: &[u8]) -> Result<HashMap<&str, &str>, ConfigBlobError> {
    if data.len() < 2 {
        return Err(ConfigBlobError::TooShort);
    }
    let count = u16::from_le_bytes([data[0], data[1]]) as usize;
    let mut map = HashMap::with_capacity(count);
    let mut pos = 2;
    for _ in 0..count {
        if pos + 2 > data.len() {
            return Err(ConfigBlobError::Truncated);
        }
        let key_len = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2;
        if pos + key_len > data.len() {
            return Err(ConfigBlobError::Truncated);
        }
        let key = ::std::str::from_utf8(&data[pos..pos + key_len])
            .map_err(|_| ConfigBlobError::InvalidUtf8)?;
        pos += key_len;
        if pos + 2 > data.len() {
            return Err(ConfigBlobError::Truncated);
        }
        let val_len = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2;
        if pos + val_len > data.len() {
            return Err(ConfigBlobError::Truncated);
        }
        let val = ::std::str::from_utf8(&data[pos..pos + val_len])
            .map_err(|_| ConfigBlobError::InvalidUtf8)?;
        pos += val_len;
        map.insert(key, val);
    }
    Ok(map)
}

/// Returns the number of entries encoded in a config blob without a full
/// parse. Reads just the first 2 bytes.
pub fn config_blob_entry_count(data: &[u8]) -> usize {
    if data.len() < 2 {
        0
    } else {
        u16::from_le_bytes([data[0], data[1]]) as usize
    }
}

#[derive(Debug)]
pub enum ConfigBlobError {
    TooShort,
    Truncated,
    InvalidUtf8,
}
