//! Pure domain types and chunking helpers for cross-host `ralph serve` frames.

use crate::sanitize::strip_controls;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::path::Path;

/// Maximum raw payload bytes per `BlobChunk` so JSON frames stay well under `MAX_FRAME_BYTES`.
pub const BLOB_CHUNK_BYTES: usize = 256 * 1024;

/// Opaque display-only path on the `ralph serve` host.
///
/// Intentionally does not implement `AsRef<Path>` or `Deref<Target = Path>` so client code
/// cannot pass server paths to local filesystem APIs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RemotePath(String);

impl RemotePath {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.trim().is_empty() {
            return Err("remote path must not be empty".to_string());
        }
        if strip_controls(raw) != raw {
            return Err("remote path must not contain control characters".to_string());
        }
        Ok(Self(raw.to_string()))
    }

    pub fn from_path(path: &Path) -> Result<Self, String> {
        let cleaned = strip_controls(&path.to_string_lossy()).into_owned();
        Self::parse(&cleaned)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RemotePath {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<RemotePath> for String {
    fn from(value: RemotePath) -> Self {
        value.0
    }
}

impl fmt::Display for RemotePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated 64-character lowercase ASCII hexadecimal SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Hex(String);

impl Sha256Hex {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let valid = raw.len() == 64
            && raw
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if valid {
            Ok(Self(raw.to_string()))
        } else {
            Err("expected a 64-character lowercase hex SHA-256 digest".to_string())
        }
    }

    pub fn of_bytes(bytes: &[u8]) -> Self {
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Self(hex)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Sha256Hex {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Sha256Hex> for String {
    fn from(value: Sha256Hex) -> Self {
        value.0
    }
}

impl fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed protocol frame decode failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    TooLarge { bytes: usize, limit: usize },
    Malformed(String),
    VersionMismatch { got: u32, expected: u32 },
    BadBody(String),
}

pub fn version_mismatch_client(server: u32, client: u32) -> String {
    format!(
        "Protocol version mismatch: ralph serve speaks v{server}, this ralph chat speaks v{client}. Update or restart ralph so both hosts run the same version."
    )
}

pub fn version_mismatch_server(client: u32, server: u32) -> String {
    format!(
        "Protocol version mismatch: client speaks v{client}, ralph serve speaks v{server}. Update or restart ralph so both hosts run the same version."
    )
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { bytes, limit } => {
                write!(f, "Frame is {bytes} bytes, over the {limit} byte limit")
            }
            Self::Malformed(reason) => write!(f, "{reason}"),
            Self::VersionMismatch { got, expected } => write!(
                f,
                "Protocol version mismatch: peer speaks v{got}, expected v{expected}. Update or restart ralph so both hosts run the same version."
            ),
            Self::BadBody(reason) => write!(f, "Malformed frame body: {reason}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Data-carrying streamed payload chunk so encoding and payload cannot diverge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "encoding", content = "data", rename_all = "snake_case")]
pub enum BlobChunk {
    Utf8(String),
    Base64(String),
}

impl BlobChunk {
    pub fn decode_bytes(&self) -> Result<Vec<u8>, String> {
        match self {
            Self::Utf8(text) => Ok(text.as_bytes().to_vec()),
            Self::Base64(encoded) => STANDARD
                .decode(encoded)
                .map_err(|error| format!("invalid base64 blob chunk: {error}")),
        }
    }
}

pub fn chunk_utf8(text: &str) -> Vec<BlobChunk> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let cut = rest.floor_char_boundary(BLOB_CHUNK_BYTES.min(rest.len()));
        let (head, tail) = rest.split_at(cut);
        chunks.push(BlobChunk::Utf8(head.to_string()));
        rest = tail;
    }
    chunks
}

pub fn chunk_bytes(bytes: &[u8]) -> Vec<BlobChunk> {
    bytes
        .chunks(BLOB_CHUNK_BYTES)
        .map(|slice| BlobChunk::Base64(STANDARD.encode(slice)))
        .collect()
}

pub fn reassemble_utf8(chunks: &[BlobChunk]) -> Result<String, String> {
    let mut out = String::new();
    for chunk in chunks {
        match chunk {
            BlobChunk::Utf8(text) => out.push_str(text),
            BlobChunk::Base64(_) => return Err("expected UTF-8 blob chunk".to_string()),
        }
    }
    Ok(out)
}

pub fn reassemble_bytes(chunks: &[BlobChunk]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend_from_slice(&chunk.decode_bytes()?);
    }
    Ok(out)
}
