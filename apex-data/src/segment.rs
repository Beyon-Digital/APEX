//! The segment format: an 8-byte magic, then frames of
//! `marker (2) | kind (1) | index (8) | length (4) | payload | CRC-32 (4)`, little endian.
//!
//! Frame 0 is the header; an instrument is named before its first use; a sealed segment ends with
//! a seal over every byte before it.

use crate::record::{from_ns, to_ns};
use crate::{Bar, BarSize};
use apex_md::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use apex_refdata::{InstrumentId, InstrumentKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;

pub(crate) const MAGIC: &[u8; 8] = b"APXDSEG1";
const MARKER: [u8; 2] = [0xA9, 0x5D];
const HEAD: usize = 15;
const CHECK: usize = 4;
/// Larger than any frame this crate writes.
pub(crate) const MAX_PAYLOAD: usize = 64 * 1024;
const FORMAT: u32 = 1;

pub(crate) mod kind {
    pub const HEADER: u8 = 1;
    pub const INSTRUMENT: u8 = 2;
    pub const EVENT: u8 = 3;
    pub const BAR: u8 = 4;
    pub const SEAL: u8 = 5;
}

const EVENT_BYTES: usize = 63;
const BAR_BYTES: usize = 105;
const SEAL_BYTES: usize = 48;

const END_OF_BATCH: u8 = 1;
const HAS_PRICE: u8 = 2;
const HAS_QTY: u8 = 4;

/// How a source's data came to be there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Capture,
    Import,
}

/// What a source holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Events,
    Bars,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Capture => "captured",
            Self::Import => "imported",
        })
    }
}

impl fmt::Display for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Events => "events",
            Self::Bars => "bars",
        })
    }
}

/// The file an imported segment came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportNote {
    /// The file's name, without its folder.
    pub file: String,
    pub sha256: String,
    /// How it was read.
    pub settings: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Header {
    pub format: u32,
    pub source: String,
    pub segment: u64,
    pub origin: Origin,
    pub content: Content,
    /// The same for every segment one writer wrote.
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportNote>,
}

impl Header {
    pub fn new(
        source: &str,
        segment: u64,
        origin: Origin,
        content: Content,
        session: &str,
        import: Option<ImportNote>,
    ) -> Self {
        Self {
            format: FORMAT,
            source: source.into(),
            segment,
            origin,
            content,
            session: session.into(),
            import,
        }
    }
}

/// Append one frame.
pub(crate) fn push_frame(out: &mut Vec<u8>, kind: u8, index: u64, payload: &[u8]) {
    let start = out.len();
    out.extend_from_slice(&MARKER);
    out.push(kind);
    out.extend_from_slice(&index.to_le_bytes());
    let length = u32::try_from(payload.len()).expect("payloads are small");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(payload);
    let check = crc32fast::hash(&out[start..]);
    out.extend_from_slice(&check.to_le_bytes());
}

struct Frame<'a> {
    kind: u8,
    index: u64,
    payload: &'a [u8],
    len: usize,
}

/// The frame at the start of `bytes`, if a whole one that matches its checksum is there.
fn frame(bytes: &[u8]) -> Result<Frame<'_>, &'static str> {
    if bytes.len() < HEAD + CHECK {
        return Err("a frame is cut short");
    }
    if bytes[..2] != MARKER {
        return Err("no frame starts here");
    }
    let length = u32::from_le_bytes(array(&bytes[11..15])) as usize;
    if length > MAX_PAYLOAD {
        return Err("a frame states an impossible length");
    }
    let body = HEAD + length;
    if bytes.len() < body + CHECK {
        return Err("a frame is cut short");
    }
    if crc32fast::hash(&bytes[..body]) != u32::from_le_bytes(array(&bytes[body..body + CHECK])) {
        return Err("a frame does not match its checksum");
    }
    Ok(Frame {
        kind: bytes[2],
        index: u64::from_le_bytes(array(&bytes[3..11])),
        payload: &bytes[HEAD..body],
        len: body + CHECK,
    })
}

fn array<const N: usize>(bytes: &[u8]) -> [u8; N] {
    bytes.try_into().expect("the caller slices N bytes")
}

/// Whether a good frame that belongs at or after `index` starts anywhere past `from`. Then damage
/// at `from` is not the end of an interrupted write.
fn frame_follows(bytes: &[u8], from: usize, index: u64) -> bool {
    (from + 1..bytes.len())
        .any(|at| frame(&bytes[at..]).is_ok_and(|found| found.index >= index))
}

fn kind_code(kind: EventKind) -> u8 {
    match kind {
        EventKind::Trade => 1,
        EventKind::BestBid => 2,
        EventKind::BestAsk => 3,
        EventKind::LastPrice => 4,
        EventKind::DayVolume => 5,
        EventKind::DayOpen => 6,
        EventKind::ChangePct => 7,
        EventKind::BookDelta => 8,
        EventKind::BookReset => 9,
        EventKind::SnapshotBegin => 10,
        EventKind::SnapshotLevel => 11,
        EventKind::SnapshotEnd => 12,
    }
}

fn kind_from(code: u8) -> Option<EventKind> {
    Some(match code {
        1 => EventKind::Trade,
        2 => EventKind::BestBid,
        3 => EventKind::BestAsk,
        4 => EventKind::LastPrice,
        5 => EventKind::DayVolume,
        6 => EventKind::DayOpen,
        7 => EventKind::ChangePct,
        8 => EventKind::BookDelta,
        9 => EventKind::BookReset,
        10 => EventKind::SnapshotBegin,
        11 => EventKind::SnapshotLevel,
        12 => EventKind::SnapshotEnd,
        _ => return None,
    })
}

fn side_code(side: Side) -> u8 {
    match side {
        Side::Unknown => 0,
        Side::Bid => 1,
        Side::Ask => 2,
    }
}

fn side_from(code: u8) -> Option<Side> {
    Some(match code {
        0 => Side::Unknown,
        1 => Side::Bid,
        2 => Side::Ask,
        _ => return None,
    })
}

pub(crate) fn encode_event(local: u32, event: &MdEvent) -> [u8; EVENT_BYTES] {
    let mut out = [0; EVENT_BYTES];
    out[0..4].copy_from_slice(&local.to_le_bytes());
    out[4] = kind_code(event.kind());
    out[5] = side_code(event.side());
    let flag = |set: bool, bit: u8| if set { bit } else { 0 };
    out[6] = flag(event.is_end_of_batch(), END_OF_BATCH)
        | flag(event.price().is_some(), HAS_PRICE)
        | flag(event.qty().is_some(), HAS_QTY);
    let raw = |value: Option<i128>| value.unwrap_or(0).to_le_bytes();
    out[7..23].copy_from_slice(&raw(event.price().map(Px::raw)));
    out[23..39].copy_from_slice(&raw(event.qty().map(Qty::raw)));
    out[39..47].copy_from_slice(&event.exchange_ts_ns().unwrap_or(0).to_le_bytes());
    out[47..55].copy_from_slice(&event.recv_ts_ns().to_le_bytes());
    out[55..63].copy_from_slice(&event.seq().to_le_bytes());
    out
}

/// An event as read, still without the caller's instrument id.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RawEvent {
    pub kind: EventKind,
    pub side: Side,
    pub end_of_batch: bool,
    pub price: Option<Px>,
    pub qty: Option<Qty>,
    pub exchange_ts_ns: u64,
    pub recv_ts_ns: u64,
    pub seq: u64,
}

impl RawEvent {
    pub fn build(&self, id: InstrumentId) -> MdEvent {
        let mut event = MdEvent::new(self.kind, id, self.seq)
            .with_side(self.side)
            .with_exchange_ts(self.exchange_ts_ns)
            .with_recv_ts(self.recv_ts_ns);
        if let Some(price) = self.price {
            event = event.with_price(price);
        }
        if let Some(qty) = self.qty {
            event = event.with_qty(qty);
        }
        if !self.end_of_batch {
            event = event.more_follows();
        }
        event
    }

    /// The exchange's time, failing that the time of receipt; 0 if it has neither.
    pub fn time_ns(&self) -> u64 {
        match self.exchange_ts_ns {
            0 => self.recv_ts_ns,
            exchange => exchange,
        }
    }
}

fn decode_event(payload: &[u8]) -> Option<(u32, RawEvent)> {
    if payload.len() != EVENT_BYTES {
        return None;
    }
    let flags = payload[6];
    if flags & !(END_OF_BATCH | HAS_PRICE | HAS_QTY) != 0 {
        return None;
    }
    let number = |at: usize| u64::from_le_bytes(array(&payload[at..at + 8]));
    let wide = |at: usize| i128::from_le_bytes(array(&payload[at..at + 16]));
    let optional = |at: usize, bit: u8| match (flags & bit != 0, wide(at)) {
        (true, value) => Some(Some(value)),
        (false, 0) => Some(None),
        (false, _) => None,
    };
    let event = RawEvent {
        kind: kind_from(payload[4])?,
        side: side_from(payload[5])?,
        end_of_batch: flags & END_OF_BATCH != 0,
        price: optional(7, HAS_PRICE)?.map(Px::from_raw),
        qty: optional(23, HAS_QTY)?.map(Qty::from_raw),
        exchange_ts_ns: number(39),
        recv_ts_ns: number(47),
        seq: number(55),
    };
    Some((u32::from_le_bytes(array(&payload[..4])), event))
}

pub(crate) fn encode_instrument(local: u32, key: &InstrumentKey) -> Vec<u8> {
    [local.to_le_bytes().as_slice(), key.to_string().as_bytes()].concat()
}

fn decode_instrument(payload: &[u8]) -> Option<(u32, InstrumentKey)> {
    let (local, key) = payload.split_at_checked(4)?;
    let key = std::str::from_utf8(key).ok()?.parse().ok()?;
    Some((u32::from_le_bytes(array(local)), key))
}

/// `None` for a bar whose times are before 1970 or past 2262.
pub(crate) fn encode_bar(local: u32, size: BarSize, bar: &Bar) -> Option<[u8; BAR_BYTES]> {
    let mut out = [0; BAR_BYTES];
    out[0..4].copy_from_slice(&local.to_le_bytes());
    let seconds = match size {
        BarSize::Day => 0,
        BarSize::Seconds(seconds) => seconds,
    };
    out[4..8].copy_from_slice(&seconds.to_le_bytes());
    out[8..16].copy_from_slice(&to_ns(bar.open_time)?.to_le_bytes());
    out[16..24].copy_from_slice(&to_ns(bar.close_time)?.to_le_bytes());
    out[24] = u8::from(bar.volume.is_some());
    let values = [
        bar.open.raw(),
        bar.high.raw(),
        bar.low.raw(),
        bar.close.raw(),
        bar.volume.map_or(0, Qty::raw),
    ];
    for (slot, value) in out[25..].chunks_exact_mut(16).zip(values) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    Some(out)
}

fn decode_bar(payload: &[u8]) -> Option<(u32, BarSize, Bar)> {
    if payload.len() != BAR_BYTES || payload[24] > 1 {
        return None;
    }
    let short = |at: usize| u32::from_le_bytes(array(&payload[at..at + 4]));
    let time = |at: usize| from_ns(u64::from_le_bytes(array(&payload[at..at + 8])));
    let wide = |at: usize| i128::from_le_bytes(array(&payload[at..at + 16]));
    let size = match short(4) {
        0 => BarSize::Day,
        seconds => BarSize::Seconds(seconds),
    };
    let bar = Bar {
        open_time: time(8),
        close_time: time(16),
        open: Px::from_raw(wide(25)),
        high: Px::from_raw(wide(41)),
        low: Px::from_raw(wide(57)),
        close: Px::from_raw(wide(73)),
        volume: (payload[24] == 1).then(|| Qty::from_raw(wide(89))),
    };
    Some((short(0), size, bar))
}

/// The seal of a segment: `records` frames lie between the header and it.
pub(crate) fn encode_seal(records: u64, recovered_bytes: u64, sha256: [u8; 32]) -> Vec<u8> {
    [
        records.to_le_bytes().as_slice(),
        &recovered_bytes.to_le_bytes(),
        &sha256,
    ]
    .concat()
}

/// One piece of data, with the position of its instrument in [`Scanned::instruments`].
#[derive(Debug, Clone)]
pub(crate) enum Record {
    Event {
        instrument: usize,
        event: RawEvent,
    },
    Bar {
        instrument: usize,
        size: BarSize,
        bar: Bar,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Sealed {
        sha256: [u8; 32],
        recovered_bytes: u64,
    },
    /// No seal: being written, or the writer stopped. `torn` bytes after the last good frame are
    /// the mark of an interrupted write.
    Unfinished { torn: usize },
}

#[derive(Debug)]
pub(crate) struct Scanned {
    pub header: Header,
    pub instruments: Vec<InstrumentKey>,
    pub records: Vec<Record>,
    pub end: End,
    /// Up to here every frame is good.
    pub good_len: usize,
    /// Frames before `good_len`, the header included.
    pub frames: u64,
}

/// Damage that is not the end of an interrupted write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Damage {
    pub offset: u64,
    pub reason: String,
}

fn damage<T>(offset: usize, reason: impl Into<String>) -> Result<T, Damage> {
    Err(Damage {
        offset: offset as u64,
        reason: reason.into(),
    })
}

fn header_of(bytes: &[u8]) -> Result<(Header, usize), Damage> {
    if !bytes.starts_with(MAGIC) {
        return damage(0, "it does not begin as a segment");
    }
    let at = MAGIC.len();
    let first = match frame(&bytes[at..]) {
        Ok(first) if first.kind == kind::HEADER && first.index == 0 => first,
        Ok(_) => return damage(at, "the first frame is not the header"),
        // A segment is put in place with its header whole, so this was not an interrupted write.
        Err(reason) => return damage(at, format!("the header: {reason}")),
    };
    let header: Header = match serde_json::from_slice(first.payload) {
        Ok(header) => header,
        Err(error) => return damage(at, format!("unreadable header: {error}")),
    };
    if header.format != FORMAT {
        return damage(at, format!("unknown segment format {}", header.format));
    }
    Ok((header, at + first.len))
}

/// Read a whole segment and check every part of it.
pub(crate) fn scan(bytes: &[u8]) -> Result<Scanned, Damage> {
    let (header, mut at) = header_of(bytes)?;
    let mut scanned = Scanned {
        header,
        instruments: Vec::new(),
        records: Vec::new(),
        end: End::Unfinished { torn: 0 },
        good_len: at,
        frames: 1,
    };
    let mut locals = HashMap::new();
    while at < bytes.len() {
        let found = match frame(&bytes[at..]) {
            Ok(found) => found,
            Err(reason) if frame_follows(bytes, at, scanned.frames) => {
                return damage(at, format!("{reason}, and good frames follow it"))
            }
            Err(_) => {
                scanned.end = End::Unfinished {
                    torn: bytes.len() - at,
                };
                return Ok(scanned);
            }
        };
        if found.index != scanned.frames {
            return damage(
                at,
                format!("frame {} is where {} belongs", found.index, scanned.frames),
            );
        }
        match found.kind {
            kind::INSTRUMENT => {
                let Some((local, key)) = decode_instrument(found.payload) else {
                    return damage(at, "an unreadable instrument");
                };
                if locals.insert(local, scanned.instruments.len()).is_some()
                    || scanned.instruments.contains(&key)
                {
                    return damage(at, "an instrument is named twice");
                }
                scanned.instruments.push(key);
            }
            kind::EVENT if scanned.header.content == Content::Events => {
                let known = decode_event(found.payload)
                    .and_then(|(local, event)| Some((*locals.get(&local)?, event)));
                let Some((instrument, event)) = known else {
                    return damage(at, "an unreadable event, or one of no named instrument");
                };
                scanned.records.push(Record::Event { instrument, event });
            }
            kind::BAR if scanned.header.content == Content::Bars => {
                let known = decode_bar(found.payload)
                    .and_then(|(local, size, bar)| Some((*locals.get(&local)?, size, bar)));
                let Some((instrument, size, bar)) = known else {
                    return damage(at, "an unreadable bar, or one of no named instrument");
                };
                scanned.records.push(Record::Bar {
                    instrument,
                    size,
                    bar,
                });
            }
            kind::SEAL => {
                scanned.end = check_seal(bytes, at, &found, scanned.frames)?;
                scanned.good_len = bytes.len();
                scanned.frames += 1;
                return Ok(scanned);
            }
            other => return damage(at, format!("a frame of kind {other} does not belong here")),
        }
        at += found.len;
        scanned.good_len = at;
        scanned.frames += 1;
    }
    Ok(scanned)
}

fn check_seal(bytes: &[u8], at: usize, seal: &Frame<'_>, frames: u64) -> Result<End, Damage> {
    if seal.payload.len() != SEAL_BYTES {
        return damage(at, "an unreadable seal");
    }
    if at + seal.len != bytes.len() {
        return damage(at + seal.len, "there are bytes after the seal");
    }
    let records = u64::from_le_bytes(array(&seal.payload[..8]));
    let sha256: [u8; 32] = array(&seal.payload[16..]);
    if records != frames - 1 || <[u8; 32]>::from(Sha256::digest(&bytes[..at])) != sha256 {
        return damage(at, "the seal does not match what is before it");
    }
    Ok(End::Sealed {
        sha256,
        recovered_bytes: u64::from_le_bytes(array(&seal.payload[8..16])),
    })
}
