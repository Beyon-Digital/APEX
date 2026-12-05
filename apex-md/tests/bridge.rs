//! To and from today's `Tick`.

use apex_core::domain::models::{Symbol, Tick};
use apex_md::{
    px_from_f64, px_to_f64, BridgeError, Core, CoreConfig, EventKind, Handler, L2Book, MdEvent,
    Side, TickAssembler, TickEncoder,
};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentId;
use chrono::{DateTime, TimeZone, Utc};

const ID: InstrumentId = InstrumentId(3);

fn px(text: &str) -> Px {
    text.parse().unwrap()
}

fn time() -> DateTime<Utc> {
    Utc.timestamp_nanos(1_764_900_000_123_456_789)
}

fn tick() -> Tick {
    Tick {
        time: time(),
        symbol: Symbol("RELIANCE.NS".into()),
        bid: 2500.05,
        ask: 2500.1,
        last: 2500.05,
        volume: 123_456,
        source: "zerodha".into(),
        open: Some(2481.35),
        change_pct: Some(-1.2345),
    }
}

fn assembler() -> TickAssembler {
    let mut assembler = TickAssembler::new();
    assembler.register(ID, Symbol("RELIANCE.NS".into()), "zerodha");
    assembler
}

fn assemble(assembler: &mut TickAssembler, events: &[MdEvent]) -> Vec<Tick> {
    events
        .iter()
        .filter_map(|event| assembler.apply(event))
        .collect()
}

fn assert_same(a: &Tick, b: &Tick) {
    // `Tick` has no equality; its JSON has every field.
    assert_eq!(
        serde_json::to_value(a).unwrap(),
        serde_json::to_value(b).unwrap()
    );
}

#[test]
fn a_tick_becomes_one_batch_of_exact_events() {
    let mut encoder = TickEncoder::new();
    let events = encoder.encode(&tick(), ID, 99).unwrap();
    let kinds: Vec<EventKind> = events.iter().map(MdEvent::kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::BestBid,
            EventKind::BestAsk,
            EventKind::LastPrice,
            EventKind::DayVolume,
            EventKind::DayOpen,
            EventKind::ChangePct
        ]
    );
    for event in &events {
        assert_eq!(event.instrument(), ID);
        assert_eq!(event.exchange_ts_ns(), Some(1_764_900_000_123_456_789));
        assert_eq!(event.recv_ts_ns(), 99);
    }
    let ends: Vec<bool> = events.iter().map(MdEvent::is_end_of_batch).collect();
    assert_eq!(ends, [false, false, false, false, false, true]);
    assert_eq!(events[0].price(), Some(px("2500.05")));
    assert_eq!(events[0].qty(), None);
    assert_eq!(events[3].qty(), Some(Qty::from_int(123_456)));
    assert_eq!(events[5].price(), Some(px("-1.2345")));
    let next = encoder.encode(&tick(), ID, 100).unwrap();
    assert!(next[0].seq() > events[5].seq());
}

#[test]
fn a_tick_survives_the_round_trip() {
    let mut encoder = TickEncoder::new();
    let mut assembler = assembler();
    let crypto = Tick {
        bid: 65000.12345678,
        ask: 65000.12345679,
        last: 0.00000001,
        volume: 0,
        open: None,
        change_pct: None,
        ..tick()
    };
    for original in [tick(), crypto, tick()] {
        let events = encoder.encode(&original, ID, 1).unwrap();
        let back = assemble(&mut assembler, &events);
        assert_eq!(back.len(), 1);
        assert_same(&back[0], &original);
    }
}

#[test]
fn a_price_the_tick_does_not_have_is_absent_in_the_events() {
    let one_sided = Tick {
        bid: 0.0,
        ask: f64::NAN,
        ..tick()
    };
    let events = TickEncoder::new().encode(&one_sided, ID, 1).unwrap();
    assert_eq!((events[0].price(), events[1].price()), (None, None));
    // `Tick` cannot say "unknown": the way back repeats the last price, as today's adapters do.
    let back = assemble(&mut assembler(), &events).remove(0);
    assert_eq!((back.bid, back.ask), (2500.05, 2500.05));
}

#[test]
fn a_tick_with_nothing_usable_is_refused() {
    let mut encoder = TickEncoder::new();
    let empty = Tick {
        bid: 0.0,
        ask: -1.0,
        last: f64::INFINITY,
        ..tick()
    };
    assert_eq!(encoder.encode(&empty, ID, 1), Err(BridgeError::NoPrice));
    let old = Tick {
        time: Utc.with_ymd_and_hms(1960, 1, 1, 0, 0, 0).unwrap(),
        ..tick()
    };
    assert_eq!(encoder.encode(&old, ID, 1), Err(BridgeError::Time));
}

#[test]
fn ticks_come_only_for_known_instruments_with_a_last_price() {
    let events = TickEncoder::new().encode(&tick(), ID, 1).unwrap();
    assert!(assemble(&mut TickAssembler::new(), &events).is_empty());

    let mut assembler = assembler();
    let bid = MdEvent::new(EventKind::BestBid, ID, 1)
        .with_price(px("5"))
        .with_recv_ts(7_000_000_000);
    assert!(assembler.apply(&bid).is_none());
    let trade =
        MdEvent::trade(ID, 2, Side::Bid, px("6"), Qty::from_int(1)).with_recv_ts(8_000_000_000);
    let from_trade = assembler.apply(&trade).unwrap();
    assert_eq!((from_trade.bid, from_trade.last), (5.0, 6.0));
    // Without a venue time, the receive time.
    assert_eq!(from_trade.time.timestamp(), 8);
    // Book events are not quotes.
    assert!(assembler.apply(&MdEvent::book_reset(ID)).is_none());
    let volume = MdEvent::new(EventKind::DayVolume, ID, 3)
        .with_qty("12.75".parse().unwrap())
        .with_recv_ts(1);
    assert_eq!(assembler.apply(&volume).unwrap().volume, 12);
}

#[derive(Default)]
struct Ticks {
    assembler: TickAssembler,
    out: Vec<Tick>,
}

impl Handler for Ticks {
    fn on_event(&mut self, event: &MdEvent, _book: Option<&L2Book>) {
        self.out.extend(self.assembler.apply(event));
    }
}

#[test]
fn a_legacy_consumer_can_sit_behind_the_core() {
    let handler = Ticks {
        assembler: assembler(),
        out: Vec::new(),
    };
    let mut core = Core::new(CoreConfig::default(), handler);
    for event in TickEncoder::new().encode(&tick(), ID, 5).unwrap() {
        core.apply(&event);
    }
    assert_eq!(core.quote(ID).unwrap().bid.unwrap().price, px("2500.05"));
    assert_same(&core.handler().out[0], &tick());
}

#[test]
fn floats_convert_by_the_decimal_they_print_as() {
    for (value, text) in [
        (2500.05, "2500.05"),
        (0.1 + 0.2, "0.3"),
        (65000.12345678, "65000.12345678"),
        (-0.5, "-0.5"),
        (0.0, "0"),
        (-0.0, "0"),
        (1e-13, "0"),
        (6e-13, "0.000000000001"),
        (-6e-13, "-0.000000000001"),
        (0.9999999999999999, "1"),
        (1e15, "1000000000000000"),
    ] {
        assert_eq!(px_from_f64(value), Some(px(text)), "{value}");
    }
    for value in [f64::NAN, f64::INFINITY, 1e30] {
        assert_eq!(px_from_f64(value), None, "{value}");
    }
}

#[test]
fn decimal_prices_round_trip_through_floats() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..20_000 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let places = (state % 9) as usize;
        let whole = (state >> 8) % 10_000_000;
        let fraction = (state >> 32) % 10u64.pow(places as u32);
        let text = if places == 0 {
            whole.to_string()
        } else {
            format!("{whole}.{fraction:0places$}")
        };
        let float: f64 = text.parse().unwrap();
        let fixed = px_from_f64(float).unwrap();
        assert_eq!(fixed, px(&text), "{text}");
        assert_eq!(px_to_f64(fixed), float, "{text}");
    }
}
