//! Runtime broker/adapter state.
//!
//! Each broker's adapters are built from [`BrokerCredentials`] (loaded from the
//! encrypted vault) so they can be added, replaced, or removed while the app is
//! running, instead of being read once from environment variables at startup.
//! What each adapter is and how to build it lives in [`crate::adapter_registry`].

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{anyhow, Result};
use apex_core::ports::execution::ExecutionPort;
use apex_core::ports::market_data::MarketDataPort;

use crate::adapter_registry::{registry, MarketDataHandle, SessionControl};

/// Why live orders may not be placed through a broker. Only paper and Zerodha may take orders;
/// every other adapter keeps its data and cancel paths.
pub(crate) fn live_block_reason(broker_id: &str) -> Option<&'static str> {
    registry().order_block_reason(broker_id)
}

/// Vault field holding a broker's session token, for brokers that use one.
pub(crate) fn session_token_field(broker_id: &str) -> Option<&'static str> {
    registry()
        .credential_form(broker_id)
        .and_then(|(_, form)| form.session_token_field)
}

/// Kite access tokens expire at 06:00 IST (00:30 UTC) the next morning.
pub(crate) fn kite_token_expiry(
    now: chrono::DateTime<chrono::Utc>,
) -> chrono::DateTime<chrono::Utc> {
    let today = now
        .date_naive()
        .and_hms_opt(0, 30, 0)
        .expect("valid time")
        .and_utc();
    if now < today {
        today
    } else {
        today + chrono::Duration::days(1)
    }
}

/// Decrypted credentials and plain settings for one adapter.
#[derive(Debug, Default, Clone)]
pub(crate) struct BrokerCredentials {
    pub secrets: HashMap<String, String>,
    pub settings: HashMap<String, String>,
}

impl BrokerCredentials {
    pub(crate) fn secret(&self, key: &str) -> Option<String> {
        non_empty(self.secrets.get(key))
    }

    pub(crate) fn setting(&self, key: &str) -> Option<String> {
        non_empty(self.settings.get(key))
    }

    pub(crate) fn flag(&self, key: &str) -> bool {
        self.setting(key)
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on"))
            .unwrap_or(false)
    }

    /// A stored session token, unless its recorded expiry has passed.
    pub(crate) fn live_token(&self, token_key: &str) -> Option<String> {
        let token = self.secret(token_key)?;
        if let Some(expiry) = self.setting(&format!("{token_key}_expires_at")) {
            if let Ok(expiry) = chrono::DateTime::parse_from_rfc3339(&expiry) {
                if expiry < chrono::Utc::now() {
                    return None;
                }
            }
        }
        Some(token)
    }
}

fn non_empty(value: Option<&String>) -> Option<String> {
    let trimmed = value?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Result of building one broker: its UI entry plus the adapters to register.
pub(crate) struct BuiltBroker {
    pub entry: BrokerRuntimeEntry,
    pub execution: Option<Arc<dyn ExecutionPort>>,
    pub market_data: Option<Arc<dyn MarketDataPort>>,
}

pub(crate) fn paper_entry() -> BrokerRuntimeEntry {
    BrokerRuntimeEntry {
        display_name: registry()
            .get("paper")
            .map_or("Paper Trading", |paper| paper.display_name),
        mode: "paper",
        token_label: None,
        execution_available: true,
        market_data_available: false,
        execution: None,
        market_data: None,
    }
}

/// Build the adapters for `broker_id` from `creds`. Missing credentials yield
/// an unconfigured entry with no adapters rather than an error.
/// `global_feed` is the `[market_data] adapter` config value, which keeps the
/// opt-in public feeds (Binance, Coinbase, Polymarket) working as before.
pub(crate) fn build_broker(
    broker_id: &str,
    creds: &BrokerCredentials,
    global_feed: &str,
) -> Result<BuiltBroker> {
    let (adapter, form) = registry()
        .credential_form(broker_id)
        .ok_or_else(|| anyhow!("Unknown broker: {broker_id}"))?;
    let feed_enabled = creds.flag("market_data_feed") || global_feed == broker_id;
    let built = (form.build)(creds, feed_enabled);
    let (execution, execution_session) = built
        .execution
        .map(|handle| (handle.port, handle.session))
        .unzip();
    let entry = BrokerRuntimeEntry {
        display_name: adapter.display_name,
        mode: "live",
        token_label: form.token_label,
        execution_available: execution.is_some(),
        market_data_available: built.market_data.is_some(),
        execution: execution_session,
        market_data: built.market_data.clone(),
    };
    Ok(BuiltBroker {
        entry,
        execution,
        market_data: built.market_data.map(|handle| handle.port),
    })
}

impl MarketDataHandle {
    /// Start any background feed (KiteTicker) once credentials are present.
    pub(crate) fn start_background(&self) {
        self.session.start_background();
    }

    pub(crate) fn adapter_id(&self) -> String {
        self.port.adapter_id().to_string()
    }
}

pub(crate) struct BrokerRuntimeEntry {
    pub(crate) display_name: &'static str,
    pub(crate) mode: &'static str,
    pub(crate) token_label: Option<&'static str>,
    pub(crate) execution_available: bool,
    pub(crate) market_data_available: bool,
    pub(crate) execution: Option<Arc<dyn SessionControl>>,
    pub(crate) market_data: Option<MarketDataHandle>,
}

impl BrokerRuntimeEntry {
    pub(crate) fn configured(&self) -> bool {
        self.mode == "paper" || self.execution_available || self.market_data_available
    }

    pub(crate) fn authenticated(&self) -> bool {
        if self.mode == "paper" {
            return true;
        }

        self.sessions().any(|session| session.is_authenticated())
    }

    fn sessions(&self) -> impl Iterator<Item = &Arc<dyn SessionControl>> {
        let market_data = self.market_data.as_ref().map(|handle| &handle.session);
        self.execution.iter().chain(market_data)
    }

    fn capability_summary(&self) -> &'static str {
        match (self.execution_available, self.market_data_available) {
            (true, true) => "live orders, account access, and market data",
            (true, false) => "live orders and account access",
            (false, true) => "live market data",
            (false, false) => "live connectivity",
        }
    }

    pub(crate) fn status_and_message(&self) -> (String, String) {
        if self.mode == "paper" {
            return (
                "ready".to_string(),
                "Paper trading is active for safe simulated execution.".to_string(),
            );
        }

        if !self.configured() {
            return (
                "not_configured".to_string(),
                format!(
                    "To enable {}, add its credentials under Settings > Adapters.",
                    self.display_name
                ),
            );
        }

        if !self.authenticated() {
            let token_label = self.token_label.unwrap_or("session token");
            return (
                "auth_required".to_string(),
                format!(
                    "{} is configured for {}. Paste a {} to enable live connectivity.",
                    self.display_name,
                    self.capability_summary(),
                    token_label
                ),
            );
        }

        if !self.execution_available
            && self.market_data_available
            && self.token_label == Some("API Key")
        {
            return (
                "ready".to_string(),
                format!(
                    "{} public market data is enabled. Check Health for connection status.",
                    self.display_name
                ),
            );
        }

        (
            "connected".to_string(),
            format!(
                "{} is authenticated and ready for safe live data and account checks.",
                self.display_name
            ),
        )
    }

    pub(crate) fn set_session_token(&self, token: &str) -> Result<()> {
        if self.mode == "paper" {
            return Err(anyhow!("Paper trading does not use a live session token"));
        }

        if !self.configured() {
            return Err(anyhow!(
                "{} is not configured. Add its credentials under Settings > Adapters.",
                self.display_name
            ));
        }

        let mut applied = false;

        for session in self.sessions() {
            session.set_session_token(token);
            applied = true;
        }

        if !applied {
            return Err(anyhow!(
                "{} does not expose a live session surface",
                self.display_name
            ));
        }

        Ok(())
    }

    pub(crate) fn clear_session_token(&self) -> Result<()> {
        if self.mode == "paper" {
            return Ok(());
        }

        let mut cleared = false;

        for session in self.sessions() {
            session.clear_session_token();
            cleared = true;
        }

        if !cleared {
            return Err(anyhow!(
                "{} is not configured. Add its credentials under Settings > Adapters.",
                self.display_name
            ));
        }

        Ok(())
    }

    pub(crate) fn to_dto(
        &self,
        broker_id: &str,
        allow_live_shorting: bool,
    ) -> crate::dto::BrokerConnectionDto {
        let (status, message) = self.status_and_message();

        crate::dto::BrokerConnectionDto {
            broker_id: broker_id.to_string(),
            display_name: self.display_name.to_string(),
            mode: self.mode.to_string(),
            status,
            configured: self.configured(),
            authenticated: self.authenticated(),
            execution_available: self.execution_available,
            market_data_available: self.market_data_available,
            token_field_label: self.token_label.unwrap_or("").to_string(),
            message,
            can_short: crate::commands::signal_policy::broker_can_short(
                broker_id,
                allow_live_shorting,
            ),
            live_blocked_reason: live_block_reason(broker_id).map(String::from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn kite_expiry_is_next_0600_ist() {
        let before = chrono::Utc
            .with_ymd_and_hms(2026, 10, 30, 0, 10, 0)
            .unwrap();
        assert_eq!(
            kite_token_expiry(before),
            chrono::Utc
                .with_ymd_and_hms(2026, 10, 30, 0, 30, 0)
                .unwrap()
        );
        let after = chrono::Utc.with_ymd_and_hms(2026, 10, 30, 5, 0, 0).unwrap();
        assert_eq!(
            kite_token_expiry(after),
            chrono::Utc
                .with_ymd_and_hms(2026, 10, 31, 0, 30, 0)
                .unwrap()
        );
    }

    #[test]
    fn expired_token_is_ignored() {
        let mut creds = BrokerCredentials::default();
        creds.secrets.insert("access_token".into(), "tok".into());
        creds.settings.insert(
            "access_token_expires_at".into(),
            (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339(),
        );
        assert!(creds.live_token("access_token").is_none());
        creds.settings.insert(
            "access_token_expires_at".into(),
            (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        );
        assert_eq!(creds.live_token("access_token").as_deref(), Some("tok"));
    }

    #[test]
    fn unconfigured_brokers_build_without_adapters() {
        let creds = BrokerCredentials::default();
        for id in registry().configurable().map(|adapter| adapter.id) {
            let built = build_broker(id, &creds, "yahoo_finance").unwrap();
            assert!(built.execution.is_none(), "{id}");
            assert_eq!(built.entry.execution_available, false, "{id}");
        }
    }

    #[test]
    fn zerodha_builds_both_adapters_from_api_key() {
        let mut creds = BrokerCredentials::default();
        creds.secrets.insert("api_key".into(), "key".into());
        let built = build_broker("zerodha", &creds, "yahoo_finance").unwrap();
        assert!(built.execution.is_some() && built.market_data.is_some());
    }

    #[test]
    fn only_paper_and_zerodha_may_take_orders() {
        for id in ["paper", "zerodha"] {
            assert!(live_block_reason(id).is_none(), "{id}");
        }
        // Everything else is refused with a reason, including ids nobody has registered.
        for id in [
            "angel_one",
            "groww",
            "robinhood",
            "binance",
            "coinbase",
            "polymarket",
            "yahoo_finance",
            "yahoo",
            "zerodha_kite",
            "Zerodha",
            "some_new_broker",
            "",
        ] {
            let reason = live_block_reason(id).unwrap_or_default();
            assert!(reason.contains("disabled"), "{id}: {reason:?}");
        }
    }

    /// Every experimental feed, with credentials and its feed switched on, against symbols that
    /// belong to somebody else.
    #[test]
    fn experimental_feeds_claim_only_their_own_symbols() {
        use apex_core::domain::adapter::Maturity;
        use apex_core::domain::models::Symbol;
        const US: &[&str] = &["AAPL", "ABNB", "GBTC", "BRK-B", "^GSPC", "GC=F", "EURUSD=X"];
        const INDIAN: &[&str] = &["RELIANCE.NS", "TCS.BO", "NSE:INFY", "NFO:NIFTY24DECFUT"];
        const CRYPTO: &[&str] = &["BTC-USD", "BTC/USDT", "ETHUSDT"];
        let foreign: [(&str, Vec<&str>); 6] = [
            ("angel_one", [US, CRYPTO].concat()),
            ("groww", [US, CRYPTO].concat()),
            // Robinhood's own namespace is plain US tickers.
            (
                "robinhood",
                [INDIAN, CRYPTO, &["^GSPC", "GC=F", "EURUSD=X", "500325"]].concat(),
            ),
            ("binance", [US, INDIAN].concat()),
            ("coinbase", [US, INDIAN, &["ETHUSDT"]].concat()),
            ("polymarket", [US, INDIAN, CRYPTO].concat()),
        ];
        let mut creds = BrokerCredentials::default();
        for key in ["api_key", "api_secret", "passphrase", "client_id"] {
            creds.secrets.insert(key.into(), "x".into());
        }
        creds.secrets.insert("access_token".into(), "t".into());
        creds.secrets.insert("jwt_token".into(), "t".into());
        creds.settings.insert("client_code".into(), "x".into());
        creds
            .settings
            .insert("market_data_feed".into(), "true".into());
        // A new experimental feed has to add its row.
        let experimental: Vec<_> = registry()
            .configurable()
            .filter(|a| a.maturity == Maturity::Experimental && a.market_data.is_some())
            .map(|a| a.id)
            .collect();
        assert_eq!(foreign.each_ref().map(|(id, _)| *id).to_vec(), experimental);
        for (id, symbols) in foreign {
            let built = build_broker(id, &creds, "yahoo_finance").unwrap();
            let feed = built.market_data.expect(id);
            for symbol in symbols {
                assert!(
                    !feed.supports_symbol(&Symbol(symbol.into())),
                    "{id} claims {symbol}"
                );
            }
        }
    }
}
