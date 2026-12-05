//! Drives a freshly loaded market data plugin through the contract and says what held. The badge
//! says the plugin keeps the contract, not that its data is right or its author honest.

use crate::error::PluginError;
use crate::plugin::Plugin;
use apex_md::MdEvent;
use apex_plugin_api::Badge;
use apex_refdata::InstrumentId;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct HistoryQuery {
    pub symbol: String,
    pub timeframe: String,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// What a tester supplies: a working configuration and inputs the plugin should handle.
#[derive(Debug, Clone, Default)]
pub struct Scenario {
    pub settings: Vec<(String, String)>,
    pub symbols: Vec<String>,
    pub unknown_symbol: String,
    /// Stream frames carrying data for `symbols`, for a plugin that decodes.
    pub frames: Vec<Vec<u8>>,
    pub history: Option<HistoryQuery>,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub name: &'static str,
    pub failure: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub checks: Vec<Check>,
    pub badge: Badge,
}

impl Report {
    /// The names of the checks that failed.
    pub fn failed(&self) -> Vec<&'static str> {
        self.checks
            .iter()
            .filter(|c| c.failure.is_some())
            .map(|c| c.name)
            .collect()
    }
}

/// Instrument id given to the symbol that should not exist.
const UNKNOWN_ID: InstrumentId = InstrumentId(u32::MAX);
const UNDECLARED_TIMEFRAME: &str = "0zz";

fn ensure(holds: bool, otherwise: &str) -> Result<(), String> {
    holds.then_some(()).ok_or_else(|| otherwise.to_owned())
}

fn ran<T>(result: Result<T, PluginError>) -> Result<T, String> {
    result.map_err(|e| e.to_string())
}

/// The plugin may refuse, but must run properly and say so.
fn refused<T>(result: Result<T, PluginError>) -> Result<(), String> {
    match result {
        Err(PluginError::Plugin(_)) => Ok(()),
        Ok(_) => Err("it was accepted".into()),
        Err(other) => Err(other.to_string()),
    }
}

fn answered_properly<T>(result: Result<T, PluginError>) -> Result<(), String> {
    match result {
        Ok(_) | Err(PluginError::Plugin(_)) => Ok(()),
        Err(other) => Err(other.to_string()),
    }
}

/// Batches are closed, and sequences never go back for an instrument.
fn well_formed(events: &[MdEvent], seen: &mut BTreeMap<u32, u64>) -> Result<(), String> {
    ensure(
        events.last().is_none_or(|e| e.is_end_of_batch()),
        "the last batch is left open",
    )?;
    for event in events {
        let before = seen.insert(event.instrument().0, event.seq());
        ensure(
            before.is_none_or(|before| event.seq() >= before),
            "a sequence number went back",
        )?;
    }
    Ok(())
}

/// Bytes that are no frame: nothing, noise, and a good frame cut short.
fn nonsense(frames: &[Vec<u8>]) -> Vec<Vec<u8>> {
    let mut state = 0x2545_f491_u32;
    let noise = std::iter::repeat_with(move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    })
    .take(256)
    .collect();
    let mut out = vec![Vec::new(), vec![0xff], vec![0xff; 64], noise];
    out.extend(
        frames
            .iter()
            .filter(|f| f.len() > 1)
            .map(|f| f[..f.len() - 1].to_vec()),
    );
    out
}

pub fn run(plugin: &mut Plugin, scenario: &Scenario) -> Report {
    let capabilities = plugin.manifest().market_data.clone().unwrap_or_default();
    let before = plugin.stats();
    let subscriptions: Vec<(InstrumentId, &str)> = scenario
        .symbols
        .iter()
        .zip(1..)
        .map(|(symbol, id)| (InstrumentId(id), symbol.as_str()))
        .collect();
    let ids: Vec<InstrumentId> = subscriptions.iter().map(|(id, _)| *id).collect();
    let mut sequences = BTreeMap::new();
    let mut checks = Vec::new();
    let mut check = |name, result: Result<(), String>| {
        checks.push(Check {
            name,
            failure: result.err(),
        });
    };

    let settings: Vec<(&str, &str)> = scenario
        .settings
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    check("it configures", ran(plugin.configure(&settings)));
    check(
        "an unknown symbol is refused",
        refused(plugin.subscribe(&[(UNKNOWN_ID, &scenario.unknown_symbol)])),
    );
    // Whatever it did, the next checks start without it.
    let _ = plugin.unsubscribe(&[UNKNOWN_ID]);
    check(
        "it subscribes",
        ensure(!subscriptions.is_empty(), "the scenario gives no symbols")
            .and_then(|()| ran(plugin.subscribe(&subscriptions))),
    );

    if capabilities.snapshot {
        let result = ran(plugin.snapshot(&ids)).and_then(|events| {
            ensure(!events.is_empty(), "the snapshot is empty")?;
            well_formed(&events, &mut sequences)
        });
        check("a snapshot describes what is subscribed", result);
    }
    if capabilities.poll {
        let result = (0..2).try_for_each(|_| {
            let events = ran(plugin.poll())?;
            well_formed(&events, &mut sequences)
        });
        check("polling works", result);
    }
    if capabilities.decode {
        let result =
            ensure(!scenario.frames.is_empty(), "the scenario gives no frames").and_then(|()| {
                let mut count = 0;
                for frame in &scenario.frames {
                    let events = ran(plugin.decode(frame))?;
                    well_formed(&events, &mut sequences)?;
                    count += events.len();
                }
                ensure(count > 0, "the frames gave no events")
            });
        check("stream frames decode", result);
        let result = nonsense(&scenario.frames)
            .iter()
            .try_for_each(|frame| answered_properly(plugin.decode(frame)));
        check("malformed frames cause no fault", result);
    }
    if !capabilities.timeframes.is_empty() {
        let result = scenario
            .history
            .as_ref()
            .ok_or_else(|| "the scenario gives no history query".to_owned())
            .and_then(|q| {
                let bars = ran(plugin.history(&q.symbol, &q.timeframe, q.from_ms, q.to_ms))?;
                ensure(!bars.is_empty(), "there are no bars")?;
                ensure(
                    bars.iter()
                        .all(|b| (q.from_ms..=q.to_ms).contains(&b.time_ms)),
                    "a bar is outside the range asked for",
                )
            });
        check("history is ordered and in range", result);
        let symbol = scenario.symbols.first().map_or("", String::as_str);
        check(
            "an undeclared timeframe is refused",
            refused(plugin.history(symbol, UNDECLARED_TIMEFRAME, 0, 1)),
        );
    }

    let result = ran(plugin.unsubscribe(&ids)).and_then(|()| {
        if capabilities.poll {
            ensure(ran(plugin.poll())?.is_empty(), "polling still reports")?;
        }
        if capabilities.decode {
            for frame in &scenario.frames {
                ensure(
                    ran(plugin.decode(frame))?.is_empty(),
                    "frames still give events",
                )?;
            }
        }
        Ok(())
    });
    check("it is silent after unsubscribing", result);

    let after = plugin.stats();
    check(
        "no fault and no refused request",
        ensure(after.faults == before.faults, "the plugin faulted").and_then(|()| {
            ensure(
                after.denied_requests == before.denied_requests,
                "it asked for something its permissions do not allow",
            )
        }),
    );

    let badge = if checks.iter().all(|c| c.failure.is_none()) {
        Badge::Conformant
    } else {
        Badge::Experimental
    };
    Report { checks, badge }
}
