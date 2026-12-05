use std::cell::RefCell;
use std::hint::black_box;

wit_bindgen::generate!({
    path: "../../apex-plugin-api/wit",
    world: "market-data-plugin",
});

use apex::plugin::{clock, credentials, http, log};
use exports::apex::plugin::market_data::{
    Bar, Decimal, Event, EventKind, Failure, Guest, Setting, Side, Subscription,
};

#[derive(Default)]
struct State {
    settings: Vec<(String, String)>,
    instruments: Vec<u32>,
    calls: u64,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

fn setting(key: &str) -> Vec<String> {
    STATE.with(|s| {
        s.borrow()
            .settings
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .collect()
    })
}

fn price(instrument: u32, sequence: u64) -> Event {
    Event {
        instrument,
        kind: EventKind::LastPrice,
        side: Side::Unknown,
        price: Some(Decimal {
            mantissa: 100,
            scale: 0,
        }),
        quantity: None,
        exchange_ts_ns: None,
        sequence,
        more_follows: false,
    }
}

fn healthy() -> Vec<Event> {
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        state.calls += 1;
        let calls = state.calls;
        state.instruments.iter().map(|i| price(*i, calls)).collect()
    })
}

fn first() -> u32 {
    STATE.with(|s| s.borrow().instruments.first().copied().unwrap_or(1))
}

fn spin() -> ! {
    let mut n = 0u64;
    loop {
        n = black_box(n.wrapping_add(1));
    }
}

#[allow(unconditional_recursion)]
fn recurse(depth: u64) -> u64 {
    let pad = black_box([depth; 32]);
    recurse(depth + 1) + pad[0]
}

fn parts(template: &str) -> Vec<http::Part> {
    // "literal{field}literal"
    let mut out = Vec::new();
    for (index, piece) in template.split(['{', '}']).enumerate() {
        if index % 2 == 1 {
            out.push(http::Part::Secret(piece.into()));
        } else if !piece.is_empty() {
            out.push(http::Part::Literal(piece.into()));
        }
    }
    out
}

fn placement(text: &str) -> http::Placement {
    match text.split_once(':') {
        Some(("query", name)) => http::Placement::Query(name.into()),
        Some((_, name)) => http::Placement::Header(name.into()),
        None => http::Placement::Header(text.into()),
    }
}

/// `credential|placement|template`
fn inject(spec: &str) -> http::Auth {
    let mut fields = spec.splitn(3, '|');
    let mut next = || fields.next().unwrap_or_default();
    let (credential, into, template) = (next(), next(), next());
    http::Auth::Inject(http::Inject {
        credential: credential.into(),
        into: placement(into),
        value: parts(template),
    })
}

/// `credential|algorithm|key field or -|raw or base64|hex or base64|placement|message,parts`
fn sign(spec: &str) -> http::Auth {
    let fields: Vec<&str> = spec.splitn(7, '|').collect();
    let field = |i: usize| fields.get(i).copied().unwrap_or_default();
    http::Auth::Sign(http::Sign {
        credential: field(0).into(),
        algorithm: if field(1) == "sha256" {
            http::Digest::Sha256
        } else {
            http::Digest::HmacSha256
        },
        key: (field(2) != "-").then(|| field(2).into()),
        key_encoding: if field(3) == "base64" {
            http::KeyEncoding::Base64
        } else {
            http::KeyEncoding::Raw
        },
        output: if field(4) == "base64" {
            http::Encoding::Base64
        } else {
            http::Encoding::Hex
        },
        into: placement(field(5)),
        message: field(6)
            .split(',')
            .map(|part| match part.split_once(':') {
                Some(("secret", name)) => http::MessagePart::Secret(name.into()),
                Some(("lit", text)) => http::MessagePart::Literal(text.into()),
                _ if part == "method" => http::MessagePart::Method,
                _ if part == "path" => http::MessagePart::Path,
                _ => http::MessagePart::Query,
            })
            .collect(),
    })
}

fn request(url: &str) -> http::Request {
    let method = match setting("method").first().map(String::as_str) {
        Some("head") => http::Method::Head,
        _ => http::Method::Get,
    };
    let headers = setting("header")
        .iter()
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| http::Header {
            name: name.into(),
            value: value.into(),
        })
        .collect();
    let mut auth: Vec<http::Auth> = setting("inject").iter().map(|s| inject(s)).collect();
    auth.extend(setting("sign").iter().map(|s| sign(s)));
    http::Request {
        method,
        url: url.into(),
        headers,
        auth,
    }
}

/// Everything the plugin is able to learn from a request.
fn report(url: &str) -> String {
    match http::send(&request(url)) {
        Ok(response) => {
            let headers: String = response
                .headers
                .iter()
                .map(|h| format!("{}: {}\n", h.name, h.value))
                .collect();
            format!(
                "status {}\n{headers}\n{}",
                response.status,
                String::from_utf8_lossy(&response.body)
            )
        }
        Err(error) => format!("error {error:?}"),
    }
}

fn command(text: &str) -> Result<Vec<Event>, Failure> {
    let (verb, argument) = text.split_once(' ').unwrap_or((text, ""));
    match verb {
        "spin" => spin(),
        "spin-on-host" => loop {
            black_box(clock::now_ms());
        },
        "allocate" => {
            let mut held: Vec<Vec<u8>> = Vec::new();
            loop {
                held.push(black_box(vec![1; 1 << 20]));
            }
        }
        "recurse" => Err(Failure::InvalidData(recurse(0).to_string())),
        "panic" => panic!("asked to"),
        "log-spam" => {
            for n in 0..5000 {
                log::write(log::Level::Error, &format!("line {n}\x1b[2J"));
            }
            Ok(Vec::new())
        }
        "log-huge" => {
            log::write(log::Level::Info, &"x".repeat(24 << 20));
            Ok(Vec::new())
        }
        "fetch" => Err(Failure::Upstream(report(argument))),
        "fetch-many" => {
            let reports: Vec<String> = (0..20).map(|_| report(argument)).collect();
            Err(Failure::Upstream(reports.join("\n---\n")))
        }
        "fetch-forever" => loop {
            black_box(report(argument));
        },
        "credentials" => Err(Failure::Upstream(credentials::available().join(","))),
        "forge" => Ok(vec![price(999_999, 1)]),
        "bad-scale" => {
            let mut event = price(first(), 1);
            event.price = Some(Decimal {
                mantissa: 1,
                scale: 13,
            });
            Ok(vec![event])
        }
        "negative-quantity" => {
            let mut event = price(first(), 1);
            event.quantity = Some(Decimal {
                mantissa: -1,
                scale: 0,
            });
            Ok(vec![event])
        }
        "flood" => Ok((0..50_000).map(|n| price(first(), n)).collect()),
        _ => Ok(healthy()),
    }
}

struct Hostile;

impl Guest for Hostile {
    fn configure(settings: Vec<Setting>) -> Result<(), Failure> {
        if settings.iter().any(|s| s.key == "spin-in-configure") {
            spin();
        }
        if settings.iter().any(|s| s.key == "refuse") {
            return Err(Failure::Config("asked to".into()));
        }
        STATE.with(|s| {
            s.borrow_mut().settings = settings.into_iter().map(|s| (s.key, s.value)).collect();
        });
        Ok(())
    }

    fn subscribe(subscriptions: Vec<Subscription>) -> Result<(), Failure> {
        if subscriptions.iter().any(|s| s.symbol == "SPIN") {
            spin();
        }
        STATE.with(|s| {
            s.borrow_mut()
                .instruments
                .extend(subscriptions.iter().map(|s| s.instrument));
        });
        Ok(())
    }

    fn unsubscribe(instruments: Vec<u32>) -> Result<(), Failure> {
        STATE.with(|s| {
            s.borrow_mut()
                .instruments
                .retain(|i| !instruments.contains(i));
        });
        Ok(())
    }

    fn snapshot(_instruments: Vec<u32>) -> Result<Vec<Event>, Failure> {
        Ok(healthy())
    }

    fn poll() -> Result<Vec<Event>, Failure> {
        Ok(healthy())
    }

    fn decode(frame: Vec<u8>) -> Result<Vec<Event>, Failure> {
        command(&String::from_utf8_lossy(&frame))
    }

    fn history(symbol: String, _: String, from_ms: i64, _: i64) -> Result<Vec<Bar>, Failure> {
        let one = || Decimal {
            mantissa: 1,
            scale: 0,
        };
        let bar = |time_ms| Bar {
            time_ms,
            open: one(),
            high: one(),
            low: one(),
            close: one(),
            volume: None,
        };
        let mut bars = vec![bar(from_ms), bar(from_ms + 1)];
        match symbol.as_str() {
            "HIGH-BELOW-LOW" => bars[0].low.mantissa = 2,
            "OUT-OF-ORDER" => bars.reverse(),
            "FLOOD" => bars = (0..50_000).map(bar).collect(),
            _ => {}
        }
        Ok(bars)
    }
}

export!(Hostile);
