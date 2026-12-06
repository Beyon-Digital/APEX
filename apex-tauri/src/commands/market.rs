use crate::adapter_registry::registry;
use crate::dto::{FeedOptionDto, OHLCVDto, QuoteDto, SymbolFeedDto, SymbolSearchResultDto};
use crate::state::AppState;
use crate::validation;
use apex_adapters::market_data::yahoo_finance::parse_search_response;
use apex_core::domain::instrument::InstrumentRef;
use apex_core::domain::models::Symbol;
use chrono::{DateTime, Utc};
use tauri::State;

/// Get a quote for a symbol from the cache.
#[tauri::command]
pub async fn get_quote(symbol: String, state: State<'_, AppState>) -> Result<QuoteDto, String> {
    validation::validate_symbol(&symbol)?;

    state
        .aggregator
        .get_display_quote(&symbol)
        .map(|q| QuoteDto::from(&q))
        .ok_or_else(|| format!("No quote available for {}", symbol))
}

/// Get historical OHLCV data for a symbol.
#[tauri::command]
pub async fn get_ohlcv(
    symbol: String,
    timeframe: String,
    from: i64,
    to: i64,
    state: State<'_, AppState>,
) -> Result<Vec<OHLCVDto>, String> {
    use apex_core::domain::models::Timeframe;

    let tf = match timeframe.to_lowercase().as_str() {
        "1s" | "s1" => Timeframe::S1,
        "5s" | "s5" => Timeframe::S5,
        "15s" | "s15" => Timeframe::S15,
        "1m" | "m1" => Timeframe::M1,
        "3m" | "m3" => Timeframe::M3,
        "5m" | "m5" => Timeframe::M5,
        "15m" | "m15" => Timeframe::M15,
        "30m" | "m30" => Timeframe::M30,
        "1h" | "h1" => Timeframe::H1,
        "4h" | "h4" => Timeframe::H4,
        "1d" | "d1" => Timeframe::D1,
        "1w" | "w1" => Timeframe::W1,
        _ => return Err(format!("Invalid timeframe: {}", timeframe)),
    };

    let from_dt = DateTime::<Utc>::from_timestamp(from, 0)
        .ok_or_else(|| "Invalid from timestamp".to_string())?;
    let to_dt =
        DateTime::<Utc>::from_timestamp(to, 0).ok_or_else(|| "Invalid to timestamp".to_string())?;

    // Query from storage
    let params = apex_core::domain::models::OHLCVQuery {
        symbol: Symbol(symbol.clone()),
        timeframe: tf,
        from: from_dt,
        to: to_dt,
        limit: Some(1000),
    };

    match state.storage.query_ohlcv(params).await {
        Ok(bars) if !bars.is_empty() => Ok(bars.iter().map(OHLCVDto::from).collect()),
        _ => {
            // Fall back to aggregator adapter for historical data
            Err(format!(
                "No historical data available for {} in timeframe {}",
                symbol, timeframe
            ))
        }
    }
}

/// Subscribe to real-time market data for symbols.
#[tauri::command]
pub async fn subscribe_symbols(
    symbols: Vec<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    if symbols.len() > 500 {
        return Err("Too many symbols in one request".into());
    }
    for symbol in &symbols {
        validation::validate_symbol(symbol)?;
    }
    let syms: Vec<Symbol> = symbols.into_iter().map(Symbol).collect();
    state
        .aggregator
        .start(&syms)
        .await
        .map_err(|e| e.to_string())
}

/// Symbols something other than the watchlist still needs live: running strategy
/// sessions, price alerts and automations. Removing a ticker from the watchlist
/// must not cut their data.
async fn symbols_in_use(state: &AppState) -> std::collections::HashSet<String> {
    let mut keep = std::collections::HashSet::new();
    for session in crate::commands::strategy_worker::session_details() {
        if session.state == "running" || session.state == "starting" {
            keep.insert(session.symbol);
        }
    }
    for rule in state.automations.list() {
        if rule.enabled {
            keep.insert(rule.symbol);
        }
    }
    if let Ok(alerts) = state.alert_store.list().await {
        for alert in alerts {
            if let Ok(serde_json::Value::Object(map)) = serde_json::to_value(&alert.rule) {
                // AlertRule serializes as { "Variant": { "symbol": ... } }.
                for inner in map.values() {
                    if let Some(symbol) = inner.get("symbol").and_then(|s| s.as_str()) {
                        keep.insert(symbol.to_string());
                    }
                }
            }
        }
    }
    keep
}

/// Stop streaming symbols that were removed from the watchlist.
#[tauri::command]
pub async fn unsubscribe_symbols(
    symbols: Vec<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    for symbol in &symbols {
        validation::validate_symbol(symbol)?;
    }
    let syms: Vec<Symbol> = symbols.into_iter().map(Symbol).collect();
    let keep = symbols_in_use(&state).await;
    state.aggregator.unsubscribe_except(&syms, &keep).await;
    Ok(())
}

/// Symbol picker search: Zerodha instruments when connected, plus Yahoo Finance.
#[tauri::command]
pub async fn search_symbols(
    query: String,
    state: State<'_, AppState>,
) -> Result<Vec<SymbolSearchResultDto>, String> {
    search_symbols_inner(state.inner(), &query).await
}

const YAHOO_SEARCH_URL: &str = "https://query1.finance.yahoo.com/v1/finance/search";
const SYMBOL_PICKER_LIMIT: usize = 12;
const MAX_INSTRUMENT_LIMIT: usize = 50;

/// Shared by the IPC command and the AI copilot.
pub(crate) async fn search_symbols_inner(
    state: &AppState,
    query: &str,
) -> Result<Vec<SymbolSearchResultDto>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    validation::validate_string_length(query, "query")?;
    let catalogue = state
        .search_connected_instruments(query, SYMBOL_PICKER_LIMIT)
        .await;
    let mut yahoo = yahoo_instruments(&state.http, YAHOO_SEARCH_URL, query, 10).await;
    yahoo.retain(has_usable_key);
    Ok(first_by_key(catalogue, yahoo, SYMBOL_PICKER_LIMIT)
        .into_iter()
        .map(symbol_result)
        .collect())
}

/// Instruments matching `query`: connected broker catalogues first, then Yahoo Finance. Each
/// carries only what its source states.
#[tauri::command]
pub async fn search_instruments(
    query: String,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<InstrumentRef>, String> {
    search_instruments_from(state.inner(), &query, limit, YAHOO_SEARCH_URL).await
}

async fn search_instruments_from(
    state: &AppState,
    query: &str,
    limit: Option<usize>,
    yahoo_url: &str,
) -> Result<Vec<InstrumentRef>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    validation::validate_string_length(query, "query")?;
    let limit = limit
        .unwrap_or(SYMBOL_PICKER_LIMIT)
        .clamp(1, MAX_INSTRUMENT_LIMIT);
    let catalogue = state.search_connected_instruments(query, limit).await;
    let yahoo = yahoo_instruments(&state.http, yahoo_url, query, limit).await;
    Ok(merge_instruments(catalogue, yahoo, limit))
}

/// Yahoo's search results; empty when it cannot be reached or read.
async fn yahoo_instruments(
    http: &reqwest::Client,
    url: &str,
    query: &str,
    count: usize,
) -> Vec<InstrumentRef> {
    let count = count.to_string();
    let request = http
        .get(url)
        .query(&[("q", query), ("quotesCount", &count), ("newsCount", "0")])
        .timeout(std::time::Duration::from_secs(4));
    let Ok(response) = request.send().await else {
        return Vec::new();
    };
    match response.json::<serde_json::Value>().await {
        Ok(body) => parse_search_response(&body),
        Err(_) => Vec::new(),
    }
}

/// Whether APEX can subscribe and order this key.
fn has_usable_key(instrument: &InstrumentRef) -> bool {
    validation::validate_symbol(&instrument.key).is_ok()
}

/// `first` then `second`, without repeating a key (case-insensitively), up to `limit`.
fn first_by_key(
    first: Vec<InstrumentRef>,
    second: Vec<InstrumentRef>,
    limit: usize,
) -> Vec<InstrumentRef> {
    let mut seen = std::collections::HashSet::new();
    first
        .into_iter()
        .chain(second)
        .filter(|instrument| seen.insert(instrument.key.to_uppercase()))
        .take(limit)
        .collect()
}

/// [`first_by_key`] over usable keys only.
fn merge_instruments(
    mut catalogue: Vec<InstrumentRef>,
    mut yahoo: Vec<InstrumentRef>,
    limit: usize,
) -> Vec<InstrumentRef> {
    catalogue.retain(has_usable_key);
    yahoo.retain(has_usable_key);
    first_by_key(catalogue, yahoo, limit)
}

/// The symbol picker's older shape, which names Yahoo `yahoo`.
fn symbol_result(instrument: InstrumentRef) -> SymbolSearchResultDto {
    let source = match instrument.source.as_str() {
        "yahoo_finance" => "yahoo".to_string(),
        _ => instrument.source,
    };
    SymbolSearchResultDto {
        symbol: instrument.key,
        name: instrument.name.unwrap_or_default(),
        exchange: instrument.venue.unwrap_or_default(),
        source,
    }
}

/// Friendly name and data quality for a feed's adapter id.
pub(crate) fn describe_feed(adapter_id: &str) -> (String, &'static str) {
    let known = registry()
        .by_feed(adapter_id)
        .and_then(|adapter| adapter.market_data.as_ref());
    match known {
        Some(feed) => (feed.feed_name.into(), feed.quality.as_str()),
        None => (adapter_id.replace('_', " "), "live"),
    }
}

/// For each symbol: the feed serving it now, the user's pinned choice, and every
/// feed that could serve it (with the reason when one can't).
#[tauri::command]
pub async fn get_symbol_feeds(
    symbols: Vec<String>,
    state: State<'_, AppState>,
) -> Result<Vec<SymbolFeedDto>, String> {
    symbol_feeds_inner(&state, symbols)
}

pub(crate) fn symbol_feeds_inner(
    state: &AppState,
    symbols: Vec<String>,
) -> Result<Vec<SymbolFeedDto>, String> {
    if symbols.len() > 200 {
        return Err("Too many symbols".into());
    }
    let mut out = Vec::with_capacity(symbols.len());
    for symbol in symbols {
        validation::validate_symbol(&symbol)?;
        let options = state
            .aggregator
            .feed_options(&Symbol(symbol.clone()))
            .into_iter()
            .map(|o| {
                let plugin = state.plugins.feed_label(&o.adapter_id);
                let plugin_reason = state.plugins.unavailable_reason(&o.adapter_id, &symbol);
                let (name, quality) = match plugin {
                    Some(name) => (name, "plugin"),
                    None => describe_feed(&o.adapter_id),
                };
                let unavailable_reason = if plugin_reason.is_some() {
                    plugin_reason
                } else if !o.ready {
                    Some("Not connected. Add or unlock it under Settings > Accounts.".to_string())
                } else if !o.supports {
                    Some("Doesn't cover this symbol.".to_string())
                } else {
                    None
                };
                FeedOptionDto {
                    adapter_id: o.adapter_id,
                    name,
                    quality: quality.to_string(),
                    supports: o.supports,
                    ready: o.ready,
                    unavailable_reason,
                }
            })
            .collect();
        out.push(SymbolFeedDto {
            active: state.aggregator.quote_source(&symbol),
            preferred: state.aggregator.provider_override(&symbol),
            symbol,
            options,
        });
    }
    Ok(out)
}

/// Pin a symbol to one feed, or pass `None` to return to automatic selection.
#[tauri::command]
pub async fn set_symbol_provider(
    symbol: String,
    adapter_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    set_symbol_provider_inner(&state, symbol, adapter_id).await
}

pub(crate) async fn set_symbol_provider_inner(
    state: &AppState,
    symbol: String,
    adapter_id: Option<String>,
) -> Result<(), String> {
    validation::validate_symbol(&symbol)?;
    if let Some(id) = &adapter_id {
        validation::validate_string_length(id, "adapter_id")?;
        let known = state
            .aggregator
            .feed_options(&Symbol(symbol.clone()))
            .iter()
            .any(|o| &o.adapter_id == id);
        if !known {
            return Err(format!("Unknown data feed: {id}"));
        }
    }
    state
        .aggregator
        .set_provider_override(&symbol, adapter_id.as_deref());
    // Make sure the chosen feed is actually streaming this symbol.
    state
        .aggregator
        .start(&[Symbol(symbol)])
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod feed_tests {
    use super::describe_feed;

    #[test]
    fn feeds_have_friendly_names_and_quality() {
        assert_eq!(
            describe_feed("yahoo"),
            ("Yahoo Finance".to_string(), "delayed")
        );
        assert_eq!(describe_feed("zerodha_kite").1, "live");
        assert_eq!(describe_feed("binance").1, "exchange");
        assert_eq!(describe_feed("some_custom").0, "some custom");
    }
}

#[cfg(test)]
mod instrument_search_tests {
    use super::*;
    use crate::commands::copilot_tools::test_support::state;
    use apex_core::domain::instrument::AssetClass;
    use serde_json::json;
    use wiremock::matchers::{method, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// A local stand-in for Yahoo's search endpoint; nothing leaves the machine.
    async fn yahoo(response: ResponseTemplate) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    fn quotes() -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({"quotes": [
            {"symbol": "AAPL", "longname": "Apple Inc.", "exchDisp": "NASDAQ",
             "quoteType": "EQUITY"},
            {"symbol": "NOT A SYMBOL"},
            {"symbol": "APLE"}
        ]}))
    }

    #[tokio::test]
    async fn yahoo_results_keep_only_usable_keys_and_stated_fields() {
        let (state, _) = state("instruments-yahoo").await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("q", "app"))
            .and(query_param("quotesCount", "12"))
            .respond_with(quotes())
            .expect(1)
            .mount(&server)
            .await;
        let found = search_instruments_from(&state, "  app ", None, &server.uri())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            json!([
                {"key": "AAPL", "name": "Apple Inc.", "venue": "NASDAQ",
                 "asset_class": "equity", "source": "yahoo_finance"},
                {"key": "APLE", "source": "yahoo_finance"}
            ])
        );
    }

    #[tokio::test]
    async fn the_limit_is_clamped() {
        let (state, _) = state("instruments-limit").await;
        let server = yahoo(quotes()).await;
        for (asked, returned) in [(Some(0), 1), (Some(1), 1), (Some(10_000), 2)] {
            let found = search_instruments_from(&state, "a", asked, &server.uri())
                .await
                .unwrap();
            assert_eq!(found.len(), returned, "{asked:?}");
        }
    }

    #[tokio::test]
    async fn a_blank_or_oversized_query_asks_nobody() {
        let (state, _) = state("instruments-blank").await;
        let server = yahoo(quotes()).await;
        let blank = search_instruments_from(&state, "   ", None, &server.uri()).await;
        assert!(blank.unwrap().is_empty());
        let long = "a".repeat(300);
        let error = search_instruments_from(&state, &long, None, &server.uri()).await;
        assert!(error.unwrap_err().contains("too long"));
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_yahoo_failure_is_not_an_error() {
        let (state, _) = state("instruments-down").await;
        let server = yahoo(ResponseTemplate::new(500)).await;
        let found = search_instruments_from(&state, "a", None, &server.uri()).await;
        assert!(found.unwrap().is_empty());
    }

    #[test]
    fn broker_results_come_first_and_keys_are_not_repeated() {
        let from = |key: &str, source: &str| InstrumentRef::new(key, source);
        let merged = merge_instruments(
            vec![from("INFY.NS", "zerodha"), from("TCS.NS", "zerodha")],
            vec![
                from("infy.ns", "yahoo_finance"),
                from("WIT", "yahoo_finance"),
                from("HCL", "yahoo_finance"),
            ],
            3,
        );
        let seen: Vec<_> = merged
            .iter()
            .map(|i| (i.key.as_str(), i.source.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("INFY.NS", "zerodha"),
                ("TCS.NS", "zerodha"),
                ("WIT", "yahoo_finance")
            ]
        );
    }

    #[test]
    fn the_symbol_picker_keeps_its_shape() {
        let mut instrument = InstrumentRef::new("AAPL", "yahoo_finance");
        instrument.asset_class = Some(AssetClass::Equity);
        let result = symbol_result(instrument);
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({"symbol": "AAPL", "name": "", "exchange": "", "source": "yahoo"})
        );
        assert_eq!(
            symbol_result(InstrumentRef::new("TCS.NS", "zerodha")).source,
            "zerodha"
        );
    }
}
