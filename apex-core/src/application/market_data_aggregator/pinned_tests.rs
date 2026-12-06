//! A feed that serves a symbol only when the user chose it (`MarketDataPort::pinned_only`).

use super::*;
use crate::ports::market_data::TickStream;
use chrono::Utc;
use std::sync::Mutex as StdMutex;
use tokio::sync::mpsc;

const PLUGIN: &str = "plugin:acme.feed";

/// A feed the test sends ticks through by hand.
#[derive(Default)]
struct Hand {
    id: &'static str,
    pinned_only: bool,
    subscribed: StdMutex<Vec<String>>,
    unsubscribed: StdMutex<Vec<String>>,
    senders: StdMutex<Vec<mpsc::Sender<Tick>>>,
}

impl Hand {
    fn plugin() -> Arc<Self> {
        Arc::new(Self {
            id: PLUGIN,
            pinned_only: true,
            ..Self::default()
        })
    }

    fn built_in(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            ..Self::default()
        })
    }

    fn subscribed(&self) -> Vec<String> {
        self.subscribed.lock().unwrap().clone()
    }

    async fn send(&self, symbol: &str, last: f64, open: Option<f64>) {
        let senders = self.senders.lock().unwrap().clone();
        for sender in senders {
            let _ = sender
                .send(Tick {
                    time: Utc::now(),
                    symbol: Symbol(symbol.into()),
                    bid: last,
                    ask: last,
                    last,
                    volume: 1,
                    source: self.id.into(),
                    open,
                    change_pct: None,
                })
                .await;
        }
        settle().await;
    }
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(20)).await;
}

#[async_trait::async_trait]
impl MarketDataPort for Hand {
    fn pinned_only(&self) -> bool {
        self.pinned_only
    }
    fn priority(&self) -> u8 {
        0
    }
    fn releases_on_unsubscribe(&self) -> bool {
        true
    }
    async fn subscribe(&self, symbols: &[Symbol]) -> Result<TickStream> {
        self.subscribed
            .lock()
            .unwrap()
            .extend(symbols.iter().map(|s| s.0.clone()));
        let (tx, rx) = mpsc::channel(32);
        self.senders.lock().unwrap().push(tx);
        Ok(rx)
    }
    async fn unsubscribe(&self, symbols: &[Symbol]) -> Result<()> {
        self.unsubscribed
            .lock()
            .unwrap()
            .extend(symbols.iter().map(|s| s.0.clone()));
        Ok(())
    }
    async fn get_snapshot(&self, _: &Symbol) -> Result<Quote> {
        anyhow::bail!("unused")
    }
    async fn get_historical_ohlcv(
        &self,
        _: &Symbol,
        _: Timeframe,
        _: chrono::DateTime<Utc>,
        _: chrono::DateTime<Utc>,
    ) -> Result<Vec<OHLCV>> {
        Ok(vec![])
    }
    fn adapter_id(&self) -> &'static str {
        self.id
    }
    fn health(&self) -> AdapterHealth {
        AdapterHealth::Healthy
    }
}

fn aaa() -> Symbol {
    Symbol("AAA".into())
}

async fn pinned(agg: &MarketDataAggregator) {
    agg.set_provider_override("AAA", Some(PLUGIN));
    agg.start(&[aaa()]).await.unwrap();
}

fn withdrawn(events: &mut tokio::sync::broadcast::Receiver<BusMessage>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(message) = events.try_recv() {
        if let BusMessage::QuoteWithdrawn(symbol) = message {
            out.push(symbol.0);
        }
    }
    out
}

#[tokio::test]
async fn it_is_not_subscribed_unless_chosen() {
    let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
    let plugin = Hand::plugin();
    agg.add_adapter(plugin.clone());
    agg.start(&[aaa()]).await.unwrap();
    agg.sync_subscriptions().await.unwrap();
    assert!(plugin.subscribed().is_empty());

    pinned(&agg).await;
    assert_eq!(plugin.subscribed(), ["AAA"]);
    plugin.send("AAA", 100.0, None).await;
    assert_eq!(agg.get_cached_quote("AAA").unwrap().last, 100.0);
    assert_eq!(agg.quote_source("AAA").as_deref(), Some(PLUGIN));
    assert_eq!(agg.pinned_only_choice("AAA").as_deref(), Some(PLUGIN));
}

/// Its prices are shown and fill paper orders, but never value a live order.
#[tokio::test]
async fn its_quote_is_not_a_verified_one() {
    let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
    let (plugin, yahoo) = (Hand::plugin(), Hand::built_in("yahoo"));
    agg.add_adapter(yahoo.clone());
    agg.add_adapter(plugin.clone());
    agg.start(&[aaa()]).await.unwrap();
    yahoo.send("AAA", 90.0, None).await;
    assert_eq!(agg.verified_quote("AAA").unwrap().last, 90.0);

    pinned(&agg).await;
    assert!(agg.verified_quote("AAA").is_none(), "chosen is enough");
    plugin.send("AAA", 100.0, None).await;
    assert!(agg.verified_quote("AAA").is_none());
    assert_eq!(agg.get_cached_quote("AAA").unwrap().last, 100.0);
}

#[tokio::test]
async fn ticks_after_the_choice_is_undone_are_dropped_and_its_quote_is_withdrawn() {
    let bus = Arc::new(MessageBus::new());
    let mut events = bus.subscribe(Topic::Quote("*".into()));
    let agg = MarketDataAggregator::new(bus);
    let plugin = Hand::plugin();
    agg.add_adapter(plugin.clone());
    pinned(&agg).await;
    plugin.send("AAA", 100.0, None).await;

    agg.set_provider_override("AAA", None);
    assert!(agg.get_cached_quote("AAA").is_none());
    assert!(agg.get_display_quote("AAA").is_none());
    assert_eq!(agg.quote_source("AAA"), None);
    assert_eq!(withdrawn(&mut events), ["AAA"]);

    // The stream has not heard yet.
    plugin.send("AAA", 101.0, None).await;
    assert!(agg.get_cached_quote("AAA").is_none());

    // The next start takes the symbol back from it.
    agg.start(&[aaa()]).await.unwrap();
    assert_eq!(*plugin.unsubscribed.lock().unwrap(), ["AAA"]);
}

#[tokio::test]
async fn removing_it_withdraws_what_it_sent() {
    let bus = Arc::new(MessageBus::new());
    let mut events = bus.subscribe(Topic::Quote("*".into()));
    let agg = MarketDataAggregator::new(bus);
    let plugin = Hand::plugin();
    agg.add_adapter(plugin.clone());
    pinned(&agg).await;
    plugin.send("AAA", 100.0, None).await;

    agg.remove_adapter(PLUGIN);
    assert!(agg.get_cached_quote("AAA").is_none());
    assert_eq!(withdrawn(&mut events), ["AAA"]);
    plugin.send("AAA", 101.0, None).await;
    assert!(agg.get_cached_quote("AAA").is_none(), "its stream is dead");
    // The choice is kept, so that enabling it again resumes.
    assert_eq!(agg.provider_override("AAA").as_deref(), Some(PLUGIN));
    // With the feed gone the choice restricts nothing.
    assert_eq!(agg.pinned_only_choice("AAA"), None);
}

#[tokio::test]
async fn nothing_is_carried_across_a_change_to_or_from_it() {
    let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
    let (plugin, yahoo) = (Hand::plugin(), Hand::built_in("yahoo"));
    agg.add_adapter(yahoo.clone());
    agg.add_adapter(plugin.clone());
    agg.start(&[aaa()]).await.unwrap();
    yahoo.send("AAA", 500.0, Some(480.0)).await;

    pinned(&agg).await;
    plugin.send("AAA", 100.0, None).await;
    let quote = agg.get_cached_quote("AAA").unwrap();
    assert_eq!((quote.open, quote.high, quote.low), (100.0, 100.0, 100.0));
}

#[tokio::test]
async fn its_ticks_are_never_stored() {
    let storage = Arc::new(super::tests::TickCounter::default());
    let mut agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
    agg.set_storage(storage.clone());
    agg.set_persist_ticks(true);
    let plugin = Hand::plugin();
    agg.add_adapter(plugin.clone());
    pinned(&agg).await;
    plugin.send("AAA", 100.0, None).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(storage.0.load(Ordering::SeqCst), 0);
}
