//! The values of the contract and the exchange's binary frames.
//!
//! A frame is `[u16 packet_count]` then, per packet, `[u16 length][packet bytes]`, all big-endian.
//! The length selects the mode: 8 is last price, 44 a quote, 184 a quote with five levels of depth
//! a side. Prices are integers in hundredths.

const PRICE_SCALE: u8 = 2;
const LTP: usize = 8;
const QUOTE: usize = 44;
const FULL: usize = 184;
/// Where the depth of a full packet starts, five buys then five sells of 12 bytes each.
const DEPTH: usize = 64;
const LEVELS: usize = 10;

/// value = mantissa / 10^scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decimal {
    pub mantissa: i64,
    pub scale: u8,
}

impl Decimal {
    pub const fn new(mantissa: i64, scale: u8) -> Self {
        Self { mantissa, scale }
    }

    /// A plain decimal number with at most 12 places.
    pub fn parse(text: &str) -> Option<Self> {
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let (whole, fraction) = match unsigned.split_once('.') {
            Some((_, "")) => return None,
            Some(parts) => parts,
            None => (unsigned, ""),
        };
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || fraction.len() > 12 || !digits(whole) || !digits(fraction) {
            return None;
        }
        // Counted down, so that the most negative value fits.
        let below = whole
            .bytes()
            .chain(fraction.bytes())
            .try_fold(0i64, |total, digit| {
                total.checked_mul(10)?.checked_sub(i64::from(digit - b'0'))
            })?;
        let mantissa = if text.starts_with('-') {
            below
        } else {
            below.checked_neg()?
        };
        Some(Self::new(mantissa, fraction.len() as u8))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    BestBid,
    BestAsk,
    LastPrice,
    DayVolume,
    DayOpen,
    SnapshotBegin,
    SnapshotLevel,
    SnapshotEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Unknown,
    Bid,
    Ask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub instrument: u32,
    pub kind: Kind,
    pub side: Side,
    pub price: Option<Decimal>,
    pub quantity: Option<Decimal>,
    pub exchange_ts_ns: Option<u64>,
    pub sequence: u64,
    pub more_follows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub time_ms: i64,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Config(String),
    UnknownSymbol(String),
    Unsupported(String),
    Upstream(String),
    InvalidData(String),
}

fn big_endian(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_be_bytes)
}

/// The packets of a frame. A one byte frame is a heartbeat.
pub fn packets(frame: &[u8]) -> Result<Vec<&[u8]>, Failure> {
    let short = || Failure::InvalidData("the frame ends inside a packet".into());
    let Some((count, mut rest)) = frame.split_first_chunk::<2>() else {
        return Ok(Vec::new());
    };
    let count = usize::from(u16::from_be_bytes(*count));
    // Every packet takes at least its length, which bounds what is worth reserving.
    if count > rest.len() / 2 {
        return Err(short());
    }
    let mut packets = Vec::with_capacity(count);
    for _ in 0..count {
        let (length, body) = rest.split_first_chunk::<2>().ok_or_else(short)?;
        let length = usize::from(u16::from_be_bytes(*length));
        if length > body.len() {
            return Err(short());
        }
        let (packet, after) = body.split_at(length);
        packets.push(packet);
        rest = after;
    }
    Ok(packets)
}

/// The instrument token a packet starts with.
pub fn token(packet: &[u8]) -> Option<u32> {
    big_endian(packet, 0)
}

/// Appends the events of one packet, as one batch. A packet of an unknown length adds nothing.
pub fn events(packet: &[u8], instrument: u32, sequence: u64, out: &mut Vec<Event>) {
    if !matches!(packet.len(), LTP | QUOTE | FULL) {
        return;
    }
    let number = |at| big_endian(packet, at).unwrap_or(0);
    let price = |at| Decimal::new(i64::from(number(at) as i32), PRICE_SCALE);
    let count = |value: u32| Decimal::new(i64::from(value), 0);
    let exchange_ts_ns =
        (packet.len() == FULL && number(60) != 0).then(|| u64::from(number(60)) * 1_000_000_000);
    let event = |kind, side, price, quantity| Event {
        instrument,
        kind,
        side,
        price,
        quantity,
        exchange_ts_ns,
        sequence,
        more_follows: true,
    };

    if packet.len() == FULL {
        out.push(event(Kind::SnapshotBegin, Side::Unknown, None, None));
        // The price and quantity of one level, if it has both.
        let level = |index: usize| {
            let at = DEPTH + index * 12;
            let (quantity, at_price) = (number(at), price(at + 4));
            (quantity > 0 && at_price.mantissa > 0).then(|| (at_price, count(quantity)))
        };
        let mut levels = 0;
        for index in 0..LEVELS {
            let side = if index < LEVELS / 2 {
                Side::Bid
            } else {
                Side::Ask
            };
            if let Some((at_price, quantity)) = level(index) {
                levels += 1;
                out.push(event(
                    Kind::SnapshotLevel,
                    side,
                    Some(at_price),
                    Some(quantity),
                ));
            }
        }
        out.push(event(
            Kind::SnapshotEnd,
            Side::Unknown,
            None,
            Some(count(levels)),
        ));
        for (kind, side, index) in [
            (Kind::BestBid, Side::Bid, 0),
            (Kind::BestAsk, Side::Ask, LEVELS / 2),
        ] {
            let best = level(index);
            out.push(event(kind, side, best.map(|b| b.0), best.map(|b| b.1)));
        }
    }
    out.push(event(Kind::LastPrice, Side::Unknown, Some(price(4)), None));
    if packet.len() >= QUOTE {
        out.push(event(
            Kind::DayVolume,
            Side::Unknown,
            None,
            Some(count(number(16))),
        ));
        out.push(event(Kind::DayOpen, Side::Unknown, Some(price(28)), None));
    }
    if let Some(last) = out.last_mut() {
        last.more_follows = false;
    }
}
