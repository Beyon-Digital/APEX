//! Quotes for the webview: at most one batch per interval, holding only the newest quote of each
//! symbol that changed. A busy feed costs the interface a bounded amount of work, and a slow window
//! never shows anything older than the interval.

use std::collections::HashMap;
use std::time::Duration;

use apex_core::bus::message_bus::BusMessage;
use apex_core::domain::models::Quote;
use tokio::sync::broadcast::{self, error::RecvError};

/// How often changed quotes are sent to the interface.
pub const QUOTE_BATCH_INTERVAL: Duration = Duration::from_millis(50);

/// Read quotes from the bus until it closes, handing `emit` the newest per symbol every `every`.
pub async fn forward_quote_batches(
    mut quotes: broadcast::Receiver<BusMessage>,
    every: Duration,
    mut emit: impl FnMut(Vec<Quote>),
) {
    let mut waiting: HashMap<String, Quote> = HashMap::new();
    let mut flush = |waiting: &mut HashMap<String, Quote>| {
        if !waiting.is_empty() {
            emit(waiting.drain().map(|(_, quote)| quote).collect());
        }
    };
    let mut ticks = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            // Take everything already queued before looking at the clock.
            biased;
            message = quotes.recv() => match message {
                Ok(BusMessage::QuoteData(quote)) => {
                    waiting.insert(quote.symbol.0.clone(), quote);
                }
                Ok(_) => {}
                // Only superseded quotes are lost: the newest of each symbol still arrives.
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!(skipped, "quote batching fell behind");
                }
                Err(RecvError::Closed) => break,
            },
            _ = ticks.tick() => flush(&mut waiting),
        }
    }
    flush(&mut waiting);
}

#[cfg(test)]
mod tests {
    use super::*;
    use apex_core::bus::message_bus::{MessageBus, Topic};
    use apex_core::domain::models::Symbol;
    use std::sync::{Arc, Mutex};

    fn quote(symbol: &str, last: f64) -> Quote {
        Quote {
            symbol: Symbol(symbol.into()),
            bid: last,
            ask: last,
            last,
            open: last,
            high: last,
            low: last,
            volume: 1,
            change_pct: 0.0,
            vwap: last,
            updated_at: chrono::Utc::now(),
        }
    }

    #[tokio::test]
    async fn a_burst_becomes_one_batch_with_the_newest_quote_of_each_symbol() {
        let bus = MessageBus::new();
        let rx = bus.subscribe(Topic::Quote("*".into()));
        let batches = Arc::new(Mutex::new(Vec::new()));
        let seen = batches.clone();
        let task = tokio::spawn(forward_quote_batches(
            rx,
            Duration::from_millis(20),
            move |batch| seen.lock().unwrap().push(batch),
        ));
        for n in 1..=100 {
            for symbol in ["AAPL", "INFY.NS"] {
                bus.publish(
                    Topic::Quote(symbol.into()),
                    BusMessage::QuoteData(quote(symbol, n as f64)),
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(bus);
        task.await.unwrap();

        let batches = batches.lock().unwrap();
        assert_eq!(batches.len(), 1, "one interval's worth");
        let mut prices: Vec<(String, f64)> = batches[0]
            .iter()
            .map(|q| (q.symbol.0.clone(), q.last))
            .collect();
        prices.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            prices,
            [("AAPL".to_string(), 100.0), ("INFY.NS".to_string(), 100.0)]
        );
    }

    #[tokio::test]
    async fn what_is_waiting_when_the_bus_closes_is_still_sent() {
        let bus = MessageBus::new();
        let rx = bus.subscribe(Topic::Quote("*".into()));
        bus.publish(
            Topic::Quote("AAPL".into()),
            BusMessage::QuoteData(quote("AAPL", 5.0)),
        );
        drop(bus);
        let mut sent = Vec::new();
        forward_quote_batches(rx, Duration::from_secs(60), |batch| sent.extend(batch)).await;
        assert_eq!(sent.len(), 1);
    }
}
