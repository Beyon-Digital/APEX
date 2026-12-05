//! What it costs to run a market data decoder inside the sandbox, on frames with the KiteTicker
//! packet layout. The frames are synthetic, not recorded traffic.
//!
//! `cargo run --release -p apex-plugin-host --example boundary-cost`

#[path = "../../plugins/example-market-data/tests/frames/mod.rs"]
mod frames;
#[path = "../tests/support/mod.rs"]
mod support;

use apex_md::{Clock, MdEvent, MonotonicClock};
use apex_plugin_api::Grant;
use apex_plugin_example_md::protocol::{self, Failure};
use apex_plugin_example_md::session::{Exchange, Session};
use apex_plugin_host::{EventKind, Host, InstrumentId, Plugin, Side};
use std::hint::black_box;
use std::time::{Duration, Instant};
use support::*;

const INSTRUMENTS: u32 = 200;
const FIRST_TOKEN: u32 = 100_000;

fn listing() -> String {
    let all: Vec<String> = (0..INSTRUMENTS)
        .map(|n| format!(r#"{{"symbol":"S{n}","token":{}}}"#, FIRST_TOKEN + n))
        .collect();
    format!(r#"{{"instruments":[{}]}}"#, all.join(","))
}

fn symbols() -> Vec<String> {
    (0..INSTRUMENTS).map(|n| format!("S{n}")).collect()
}

struct Offline(String);

impl Exchange for Offline {
    fn get(&mut self, _: &str) -> Result<(u16, Vec<u8>), Failure> {
        Ok((200, self.0.clone().into_bytes()))
    }
}

/// The same decoder as ordinary code, up to the engine's events.
fn native(session: &mut Session, clock: &MonotonicClock, frame: &[u8]) -> Vec<MdEvent> {
    let events = session.decode(frame).expect("a good frame");
    let received = clock.now_ns();
    events
        .iter()
        .map(|e| {
            let kind = match e.kind {
                protocol::Kind::BestBid => EventKind::BestBid,
                protocol::Kind::BestAsk => EventKind::BestAsk,
                protocol::Kind::LastPrice => EventKind::LastPrice,
                protocol::Kind::DayVolume => EventKind::DayVolume,
                protocol::Kind::DayOpen => EventKind::DayOpen,
                protocol::Kind::SnapshotBegin => EventKind::SnapshotBegin,
                protocol::Kind::SnapshotLevel => EventKind::SnapshotLevel,
                protocol::Kind::SnapshotEnd => EventKind::SnapshotEnd,
            };
            let side = match e.side {
                protocol::Side::Unknown => Side::Unknown,
                protocol::Side::Bid => Side::Bid,
                protocol::Side::Ask => Side::Ask,
            };
            let raw =
                |d: protocol::Decimal| i128::from(d.mantissa) * 10i128.pow(12 - u32::from(d.scale));
            let mut out = MdEvent::new(kind, InstrumentId(e.instrument), e.sequence)
                .with_side(side)
                .with_recv_ts(received);
            if let Some(price) = e.price {
                out = out.with_price(apex_model::Px::from_raw(raw(price)));
            }
            if let Some(quantity) = e.quantity {
                out = out.with_qty(apex_model::Qty::from_raw(raw(quantity)));
            }
            if let Some(ns) = e.exchange_ts_ns {
                out = out.with_exchange_ts(ns);
            }
            if e.more_follows {
                out = out.more_follows();
            }
            out
        })
        .collect()
}

struct Timing {
    p50: Duration,
    p99: Duration,
}

fn time<T>(iterations: usize, mut run: impl FnMut() -> T) -> Timing {
    for _ in 0..iterations / 10 {
        black_box(run());
    }
    let mut taken: Vec<Duration> = (0..iterations)
        .map(|_| {
            let started = Instant::now();
            black_box(run());
            started.elapsed()
        })
        .collect();
    taken.sort_unstable();
    Timing {
        p50: taken[iterations / 2],
        p99: taken[iterations * 99 / 100],
    }
}

fn sandboxed(host: &Host, server: &Server, code: &[u8]) -> Plugin {
    let manifest = example_manifest(server.port);
    let mut plugin = host
        .load(
            &verified(&manifest, code),
            &Grant::everything(&manifest),
            no_credentials(),
        )
        .expect("the example loads");
    plugin
        .configure(&[("base_url", &server.url(""))])
        .expect("configures");
    let symbols = symbols();
    let all: Vec<(InstrumentId, &str)> = symbols
        .iter()
        .zip(1..)
        .map(|(symbol, id)| (InstrumentId(id), symbol.as_str()))
        .collect();
    plugin.subscribe(&all).expect("subscribes");
    plugin
}

fn main() {
    let server = Server::start(|_| reply(200, listing()));
    let code = component(EXAMPLE);
    let metered = Host::new(local_policy()).expect("a host");
    let mut unmetered_policy = local_policy();
    unmetered_policy.fuel_metering = false;
    let unmetered = Host::new(unmetered_policy).expect("a host");

    let manifest = example_manifest(server.port);
    let package = verified(&manifest, &code);
    let loading = time(20, || {
        metered
            .load(&package, &Grant::everything(&manifest), no_credentials())
            .expect("loads")
    });
    println!("component          {} bytes", code.len());
    println!(
        "load (compile and start)   p50 {:?}   p99 {:?}",
        loading.p50, loading.p99
    );

    // A fault costs the instance: what the next call pays to get another.
    let manifest = hostile_manifest(server.port);
    let mut hostile = metered
        .load(
            &verified(&manifest, &component(HOSTILE)),
            &Grant::everything(&manifest),
            no_credentials(),
        )
        .expect("loads");
    let mut revivals: Vec<Duration> = (0..200)
        .map(|_| {
            hostile.decode(b"panic").expect_err("it panics");
            hostile.reset();
            let started = Instant::now();
            hostile.poll().expect("a new instance");
            started.elapsed()
        })
        .collect();
    revivals.sort_unstable();
    println!(
        "new instance after a fault p50 {:?}   p99 {:?}",
        revivals[100], revivals[198]
    );

    let mut with_fuel = sandboxed(&metered, &server, &code);
    let mut without_fuel = sandboxed(&unmetered, &server, &code);
    println!(
        "memory             {} KiB per instance",
        with_fuel.stats().memory_bytes / 1024
    );

    let mut plain = Session::default();
    let all: Vec<(u32, String)> = (1..).zip(symbols()).collect();
    plain
        .subscribe(&mut Offline(listing()), &all)
        .expect("subscribes");
    let clock = MonotonicClock::new();

    let full = |count: u32| {
        let packets: Vec<Vec<u8>> = (0..count)
            .map(|n| frames::full(FIRST_TOKEN + n, 150_120, 5000, 149_000, 1_796_000_000))
            .collect();
        frames::frame(&packets)
    };
    let ltp = |count: u32| {
        let packets: Vec<Vec<u8>> = (0..count)
            .map(|n| frames::ltp(FIRST_TOKEN + n, 150_120))
            .collect();
        frames::frame(&packets)
    };
    let cases = [
        ("heartbeat", vec![0], 50_000),
        ("1 last-price packet", ltp(1), 50_000),
        ("1 full packet", full(1), 50_000),
        ("50 last-price packets", ltp(50), 20_000),
        ("50 full packets", full(50), 5_000),
        ("200 full packets", full(200), 2_000),
    ];
    println!();
    println!(
        "{:<24}{:>7}{:>7}{:>11}{:>11}{:>11}{:>11}{:>12}{:>10}",
        "frame",
        "bytes",
        "events",
        "native p50",
        "box p50",
        "box p99",
        "no fuel",
        "per event",
        "fuel"
    );
    for (name, frame, iterations) in cases {
        let events = native(&mut plain, &clock, &frame).len();
        let outside = time(iterations, || native(&mut plain, &clock, black_box(&frame)));
        let inside = time(iterations, || {
            with_fuel.decode(black_box(&frame)).expect("decodes")
        });
        let free = time(iterations, || {
            without_fuel.decode(black_box(&frame)).expect("decodes")
        });
        let per_event = if events == 0 {
            "-".to_owned()
        } else {
            format!("{} ns", inside.p50.as_nanos() / events as u128)
        };
        println!(
            "{name:<24}{:>7}{events:>7}{:>11}{:>11}{:>11}{:>11}{per_event:>12}{:>10}",
            frame.len(),
            format!("{:.1?}", outside.p50),
            format!("{:.1?}", inside.p50),
            format!("{:.1?}", inside.p99),
            format!("{:.1?}", free.p50),
            with_fuel.stats().last_fuel,
        );
    }
}
