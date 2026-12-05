//! The record format: `<64 hex hash> <compact JSON body>\n`, where the hash covers the exact body
//! bytes and the body names the previous hash.

use crate::{Actor, JournalError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fmt;
use std::str::FromStr;

const DOMAIN: &[u8] = b"apex-journal-record-v2\n";
const VERSION: u32 = 2;
/// Largest record body.
pub const MAX_BODY_BYTES: usize = 1 << 20;
/// Room kept for the fields the writer adds in front of what the caller supplied.
const HEADER_ROOM: usize = 256;
const MAX_KIND_BYTES: usize = 64;
/// Record kinds only the journal itself writes.
pub(crate) const RESERVED_PREFIX: &str = "journal.";
pub(crate) const GENESIS_KIND: &str = "journal.genesis";
pub(crate) const RECOVERED_KIND: &str = "journal.recovered";

/// A SHA-256 hash, written as 64 lowercase hex characters.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hash(pub [u8; 32]);

impl Hash {
    /// `prev` of the first record.
    pub const ZERO: Hash = Hash([0; 32]);

    pub(crate) fn of(parts: &[&[u8]]) -> Hash {
        let mut hasher = Sha256::new();
        for part in parts {
            hasher.update(part);
        }
        Hash(hasher.finalize().into())
    }
}

/// Exactly `N` bytes of lowercase hex.
pub(crate) fn from_hex<const N: usize>(text: &[u8]) -> Option<[u8; N]> {
    if text.len() != 2 * N || !text.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0; N];
    hex::decode_to_slice(text, &mut out).ok()?;
    Some(out)
}

impl fmt::Display for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl fmt::Debug for Hash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Hash({self})")
    }
}

impl FromStr for Hash {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        from_hex(text.as_bytes())
            .map(Hash)
            .ok_or_else(|| "a hash is 64 lowercase hex characters".into())
    }
}

impl TryFrom<String> for Hash {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Hash> for String {
    fn from(hash: Hash) -> String {
        hash.to_string()
    }
}

/// What a caller asks the journal to record. Sequence and time are the journal's to assign.
#[derive(Debug, Clone, PartialEq)]
pub struct NewEvent {
    pub actor: Actor,
    /// `[a-z0-9._-]`, at most 64 characters, not starting with `journal.`.
    pub kind: String,
    /// Must never contain credentials: the journal is not encrypted and nothing is ever removed.
    pub payload: Value,
}

impl NewEvent {
    pub fn new(actor: Actor, kind: impl Into<String>, payload: Value) -> Self {
        Self {
            actor,
            kind: kind.into(),
            payload,
        }
    }
}

/// One record as read back.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Record {
    pub seq: u64,
    /// `seq` of the first record of the commit batch this one was written in.
    pub batch: u64,
    /// Wall-clock microseconds since the Unix epoch, assigned by the writer. Order is `seq`.
    pub ts_us: i64,
    pub actor: Actor,
    pub kind: String,
    pub payload: Value,
    pub prev: Hash,
    pub hash: Hash,
}

#[derive(Serialize)]
struct Tail<'a> {
    actor: &'a Actor,
    kind: &'a str,
    payload: &'a Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    v: u32,
    seq: u64,
    batch: u64,
    prev: Hash,
    ts_us: i64,
    actor: Actor,
    kind: String,
    payload: Value,
}

fn valid_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind.len() <= MAX_KIND_BYTES
        && kind
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

/// Check a caller's event and encode the part of the body it supplies.
pub(crate) fn prepare(event: &NewEvent) -> Result<String, JournalError> {
    let refuse = JournalError::InvalidEvent;
    if !valid_kind(&event.kind) {
        return Err(refuse(
            "a kind is 1 to 64 characters of a-z, 0-9, '.', '_' and '-'".into(),
        ));
    }
    if event.kind.starts_with(RESERVED_PREFIX) {
        return Err(refuse(format!(
            "kinds starting with '{RESERVED_PREFIX}' are the journal's own"
        )));
    }
    event.actor.validate().map_err(refuse)?;
    encode_tail(event)
}

/// The body from `"actor"` to the closing brace. Everything written must be readable back, or one
/// record would make the whole journal fail verification.
pub(crate) fn encode_tail(event: &NewEvent) -> Result<String, JournalError> {
    let refuse = JournalError::InvalidEvent;
    let text = serde_json::to_string(&Tail {
        actor: &event.actor,
        kind: &event.kind,
        payload: &event.payload,
    })
    .map_err(|e| refuse(e.to_string()))?;
    if text.len() > MAX_BODY_BYTES - HEADER_ROOM {
        return Err(refuse("the event is over the record size limit".into()));
    }
    serde_json::from_str::<Value>(&text)
        .map_err(|e| refuse(format!("the event could not be read back: {e}")))?;
    Ok(text[1..].to_string())
}

/// One line, newline included, and its hash.
pub(crate) fn encode(seq: u64, batch: u64, prev: Hash, ts_us: i64, tail: &str) -> (String, Hash) {
    let body = format!(
        "{{\"v\":{VERSION},\"seq\":{seq},\"batch\":{batch},\"prev\":\"{prev}\",\"ts_us\":{ts_us},{tail}"
    );
    let hash = Hash::of(&[DOMAIN, body.as_bytes()]);
    (format!("{hash} {body}\n"), hash)
}

/// Parse one line (without its newline) and check that the hash matches the body. The chain is
/// the caller's to check.
pub(crate) fn decode(line: &[u8]) -> Result<Record, String> {
    if line.len() < 66 || line[64] != b' ' {
        return Err("not a record line".into());
    }
    let hash = Hash(from_hex(&line[..64]).ok_or("the record hash is not lowercase hex")?);
    let body = &line[65..];
    if Hash::of(&[DOMAIN, body]) != hash {
        return Err("the record does not match its hash".into());
    }
    let body: Body = serde_json::from_slice(body).map_err(|e| format!("unreadable body: {e}"))?;
    if body.v != VERSION {
        return Err(format!("unknown record version {}", body.v));
    }
    Ok(Record {
        seq: body.seq,
        batch: body.batch,
        ts_us: body.ts_us,
        actor: body.actor,
        kind: body.kind,
        payload: body.payload,
        prev: body.prev,
        hash,
    })
}
