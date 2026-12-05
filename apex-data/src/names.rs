//! The words for event kinds and sides in Parquet files and printed output.

use apex_md::{EventKind, Side};

const KINDS: [(EventKind, &str); 12] = [
    (EventKind::Trade, "trade"),
    (EventKind::BestBid, "best_bid"),
    (EventKind::BestAsk, "best_ask"),
    (EventKind::LastPrice, "last_price"),
    (EventKind::DayVolume, "day_volume"),
    (EventKind::DayOpen, "day_open"),
    (EventKind::ChangePct, "change_pct"),
    (EventKind::BookDelta, "book_delta"),
    (EventKind::BookReset, "book_reset"),
    (EventKind::SnapshotBegin, "snapshot_begin"),
    (EventKind::SnapshotLevel, "snapshot_level"),
    (EventKind::SnapshotEnd, "snapshot_end"),
];

const SIDES: [(Side, &str); 3] = [
    (Side::Unknown, "unknown"),
    (Side::Bid, "bid"),
    (Side::Ask, "ask"),
];

pub fn event_kind_name(kind: EventKind) -> &'static str {
    KINDS
        .iter()
        .find(|(known, _)| *known == kind)
        .map_or("unknown", |(_, name)| name)
}

pub fn side_name(side: Side) -> &'static str {
    SIDES
        .iter()
        .find(|(known, _)| *known == side)
        .map_or("unknown", |(_, name)| name)
}

pub(crate) fn event_kind(name: &str) -> Option<EventKind> {
    KINDS
        .iter()
        .find(|(_, known)| *known == name)
        .map(|(kind, _)| *kind)
}

pub(crate) fn side(name: &str) -> Option<Side> {
    SIDES
        .iter()
        .find(|(_, known)| *known == name)
        .map(|(side, _)| *side)
}
