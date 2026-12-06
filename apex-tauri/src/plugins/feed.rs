//! An enabled plugin as the aggregator sees it. It serves a symbol only when the user chose it
//! for that symbol, and it has no execution side of any kind.

use super::running::Running;
use apex_core::domain::models::{Quote, Symbol, Timeframe, OHLCV};
use apex_core::ports::market_data::{AdapterHealth, MarketDataPort, TickStream};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Ticks waiting for the aggregator; beyond this they are dropped.
const QUEUE: usize = 256;

pub(crate) struct PluginFeed(pub(crate) Arc<Running>);

#[async_trait]
impl MarketDataPort for PluginFeed {
    fn pinned_only(&self) -> bool {
        true
    }

    fn priority(&self) -> u8 {
        0
    }

    fn releases_on_unsubscribe(&self) -> bool {
        true
    }

    fn subscription_ready(&self) -> bool {
        self.0.can_serve()
    }

    fn supports_symbol(&self, symbol: &Symbol) -> bool {
        self.0.rejection(&symbol.0).is_none()
    }

    fn shutdown(&self) {
        self.0.stop();
    }

    /// Returns at once: the plugin's own thread does the asking.
    async fn subscribe(&self, symbols: &[Symbol]) -> anyhow::Result<TickStream> {
        let (ticks, stream) = tokio::sync::mpsc::channel(QUEUE);
        self.0
            .watch(symbols.iter().map(|s| s.0.clone()).collect(), ticks)?;
        Ok(stream)
    }

    async fn unsubscribe(&self, symbols: &[Symbol]) -> anyhow::Result<()> {
        self.0
            .unwatch(symbols.iter().map(|s| s.0.clone()).collect());
        Ok(())
    }

    async fn get_snapshot(&self, symbol: &Symbol) -> anyhow::Result<Quote> {
        self.0.snapshot(&symbol.0).await.map_err(anyhow::Error::msg)
    }

    async fn get_historical_ohlcv(
        &self,
        symbol: &Symbol,
        timeframe: Timeframe,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> anyhow::Result<Vec<OHLCV>> {
        self.0
            .history(&symbol.0, timeframe, from, to)
            .await
            .map_err(anyhow::Error::msg)
    }

    fn adapter_id(&self) -> &'static str {
        self.0.feed_id
    }

    fn health(&self) -> AdapterHealth {
        self.0.health()
    }
}
