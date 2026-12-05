//! The one in-process list of adapters: what each can do, which may take orders, the form that
//! configures it and how it is built from those credentials. Anything that used to keep its own
//! list of broker ids asks this instead. Adding an adapter means adding it here.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use apex_adapters::execution::angel_one_execution::AngelOneExecutionAdapter;
use apex_adapters::execution::binance::BinanceExecutionAdapter;
use apex_adapters::execution::coinbase::CoinbaseExecutionAdapter;
use apex_adapters::execution::groww_execution::GrowwExecutionAdapter;
use apex_adapters::execution::robinhood_execution::RobinhoodExecutionAdapter;
use apex_adapters::execution::zerodha_execution::ZerodhaExecutionAdapter;
use apex_adapters::kite::instruments::InstrumentMaster;
use apex_adapters::kite::KiteSession;
use apex_adapters::market_data::angel_one_market_data::AngelOneMarketDataAdapter;
use apex_adapters::market_data::binance::BinanceAdapter;
use apex_adapters::market_data::coinbase::CoinbaseAdapter;
use apex_adapters::market_data::groww_market_data::GrowwMarketDataAdapter;
use apex_adapters::market_data::polymarket::PolymarketAdapter;
use apex_adapters::market_data::robinhood_market_data::RobinhoodMarketDataAdapter;
use apex_adapters::market_data::zerodha_kite::ZerodhaKiteAdapter;
use apex_core::domain::adapter::{
    order_type_id, AdapterCapabilities, ExecutionCapability, FeedQuality, LiveOrderEntry,
    MarketDataCapability, Maturity, OrderField, OrderFieldOption, ShortingCapability, TimeInForce,
};
use apex_core::domain::instrument::{AssetClass, InstrumentRef};
use apex_core::domain::models::OrderType;
use apex_core::ports::execution::ExecutionPort;
use apex_core::ports::market_data::MarketDataPort;

use crate::broker_runtime::BrokerCredentials;

// ── Built adapters ───────────────────────────────────────────────────

pub(crate) type InstrumentSearch = Pin<Box<dyn Future<Output = Vec<InstrumentRef>> + Send>>;

/// What the app needs from a built adapter that the core ports do not offer.
pub(crate) trait SessionControl: Send + Sync {
    fn is_authenticated(&self) -> bool;
    /// Install a daily session token, for adapters that use one.
    fn set_session_token(&self, _token: &str) {}
    fn clear_session_token(&self) {}
    /// Start any background feed once the adapter is installed.
    fn start_background(&self) {}
    /// Search the adapter's own instrument catalogue; `None` when it has none.
    fn search_instruments(&self, _query: String, _limit: usize) -> Option<InstrumentSearch> {
        None
    }
}

pub(crate) struct ExecutionHandle {
    pub port: Arc<dyn ExecutionPort>,
    pub session: Arc<dyn SessionControl>,
}

#[derive(Clone)]
pub(crate) struct MarketDataHandle {
    pub port: Arc<dyn MarketDataPort>,
    pub session: Arc<dyn SessionControl>,
}

pub(crate) fn execution<A: ExecutionPort + SessionControl + 'static>(
    adapter: A,
) -> ExecutionHandle {
    let adapter = Arc::new(adapter);
    ExecutionHandle {
        port: adapter.clone(),
        session: adapter,
    }
}

pub(crate) fn market_data<A: MarketDataPort + SessionControl + 'static>(
    adapter: A,
) -> MarketDataHandle {
    let adapter = Arc::new(adapter);
    MarketDataHandle {
        port: adapter.clone(),
        session: adapter,
    }
}

/// What one adapter's credentials produced.
#[derive(Default)]
pub(crate) struct Adapters {
    pub execution: Option<ExecutionHandle>,
    pub market_data: Option<MarketDataHandle>,
}

/// An adapter signed in with a daily token, using its own setter and clearer.
macro_rules! token_session {
    ($adapter:ty, $set:ident, $clear:ident) => {
        impl SessionControl for $adapter {
            fn is_authenticated(&self) -> bool {
                <$adapter>::is_authenticated(self)
            }
            fn set_session_token(&self, token: &str) {
                self.$set(token.to_string());
            }
            fn clear_session_token(&self) {
                self.$clear();
            }
        }
    };
}

token_session!(
    ZerodhaExecutionAdapter,
    set_access_token,
    clear_access_token
);
token_session!(AngelOneExecutionAdapter, set_jwt_token, clear_jwt_token);
token_session!(AngelOneMarketDataAdapter, set_jwt_token, clear_jwt_token);
token_session!(GrowwExecutionAdapter, set_access_token, clear_access_token);
token_session!(GrowwMarketDataAdapter, set_access_token, clear_access_token);
token_session!(
    RobinhoodExecutionAdapter,
    set_access_token,
    clear_access_token
);
token_session!(
    RobinhoodMarketDataAdapter,
    set_access_token,
    clear_access_token
);

/// Exchanges signed with an API key and secret have no session token.
macro_rules! keyed_execution {
    ($adapter:ty) => {
        impl SessionControl for $adapter {
            fn is_authenticated(&self) -> bool {
                ExecutionPort::is_authenticated(self)
            }
        }
    };
}

keyed_execution!(BinanceExecutionAdapter);
keyed_execution!(CoinbaseExecutionAdapter);

/// Public market data needs no sign-in.
macro_rules! public_feed {
    ($adapter:ty) => {
        impl SessionControl for $adapter {
            fn is_authenticated(&self) -> bool {
                true
            }
        }
    };
}

public_feed!(BinanceAdapter);
public_feed!(CoinbaseAdapter);
public_feed!(PolymarketAdapter);

impl SessionControl for ZerodhaKiteAdapter {
    fn is_authenticated(&self) -> bool {
        ZerodhaKiteAdapter::is_authenticated(self)
    }
    fn set_session_token(&self, token: &str) {
        self.set_access_token(token.to_string());
    }
    fn clear_session_token(&self) {
        self.clear_access_token();
    }
    fn start_background(&self) {
        ZerodhaKiteAdapter::start_background(self);
    }
    fn search_instruments(&self, query: String, limit: usize) -> Option<InstrumentSearch> {
        let instruments = self.instruments().clone();
        let session = self.session().clone();
        Some(Box::pin(async move {
            if session.is_authenticated() {
                if let Err(error) = instruments.ensure_loaded(&session).await {
                    tracing::debug!(%error, "Could not load Kite instruments for search");
                }
            }
            instruments
                .search(&query, limit)
                .iter()
                .map(|instrument| instrument.to_ref())
                .collect()
        }))
    }
}

// ── Descriptors ──────────────────────────────────────────────────────

/// Whether orders may go through an adapter.
pub(crate) enum Orders {
    Simulated,
    Live,
    /// With the reason.
    Blocked(&'static str),
}

pub(crate) enum Shorting {
    Never,
    Always,
    /// Live short selling, behind `[automations] allow_live_shorting`.
    WithLiveSwitch,
}

pub(crate) struct FeedSupport {
    pub feed_id: &'static str,
    pub feed_name: &'static str,
    pub quality: FeedQuality,
    pub depth: bool,
}

pub(crate) struct ChoiceField {
    pub key: &'static str,
    pub label: &'static str,
    /// (value, label)
    pub options: &'static [(&'static str, &'static str)],
}

pub(crate) struct ExecutionSupport {
    pub order_types: &'static [OrderType],
    pub time_in_force: &'static [TimeInForce],
    pub order_fields: &'static [ChoiceField],
    /// Margin product that a short and its cover must use, where the default cannot short.
    pub short_order_product: Option<&'static str>,
}

pub(crate) struct Field {
    pub key: &'static str,
    pub label: &'static str,
    /// "secret" | "text" | "toggle"
    pub kind: &'static str,
    pub required: bool,
    pub help: &'static str,
}

/// How an adapter is configured from the vault and built.
pub(crate) struct CredentialForm {
    /// "broker" | "data"
    pub category: &'static str,
    pub description: &'static str,
    pub fields: &'static [Field],
    pub token_label: Option<&'static str>,
    /// Vault field holding the session token, for adapters that use one.
    pub session_token_field: Option<&'static str>,
    /// Missing credentials build nothing rather than failing. The flag says the public feed
    /// was asked for.
    pub build: fn(&BrokerCredentials, bool) -> Adapters,
}

pub(crate) struct AdapterDescriptor {
    pub id: &'static str,
    pub display_name: &'static str,
    pub short_name: &'static str,
    pub maturity: Maturity,
    pub asset_classes: &'static [AssetClass],
    pub market_data: Option<FeedSupport>,
    pub execution: Option<ExecutionSupport>,
    pub orders: Orders,
    pub shorting: Shorting,
    pub form: Option<CredentialForm>,
}

impl AdapterDescriptor {
    fn order_block_reason(&self) -> Option<&'static str> {
        match self.orders {
            Orders::Simulated | Orders::Live => None,
            Orders::Blocked(reason) => Some(reason),
        }
    }

    fn can_short(&self, allow_live_shorting: bool) -> bool {
        match self.shorting {
            Shorting::Never => false,
            Shorting::Always => true,
            Shorting::WithLiveSwitch => allow_live_shorting,
        }
    }

    fn capabilities(&self, allow_live_shorting: bool) -> AdapterCapabilities {
        let blocked_reason = match self.orders {
            Orders::Live => None,
            Orders::Simulated => Some("Paper orders are simulated and never reach a market."),
            Orders::Blocked(reason) => Some(reason),
        };
        AdapterCapabilities {
            id: self.id.into(),
            display_name: self.display_name.into(),
            short_name: self.short_name.into(),
            maturity: self.maturity,
            asset_classes: self.asset_classes.to_vec(),
            configurable: self.form.is_some(),
            market_data: self.market_data.as_ref().map(|feed| MarketDataCapability {
                feed_id: feed.feed_id.into(),
                feed_name: feed.feed_name.into(),
                quality: feed.quality,
                depth: feed.depth,
            }),
            execution: self
                .execution
                .as_ref()
                .map(|execution| ExecutionCapability {
                    simulated: matches!(self.orders, Orders::Simulated),
                    order_types: execution
                        .order_types
                        .iter()
                        .map(|t| order_type_id(t).to_string())
                        .collect(),
                    time_in_force: execution.time_in_force.to_vec(),
                    order_fields: execution
                        .order_fields
                        .iter()
                        .map(|field| OrderField {
                            key: field.key.into(),
                            label: field.label.into(),
                            options: field
                                .options
                                .iter()
                                .map(|(value, label)| OrderFieldOption {
                                    value: (*value).into(),
                                    label: (*label).into(),
                                })
                                .collect(),
                        })
                        .collect(),
                }),
            shorting: ShortingCapability {
                supported: !matches!(self.shorting, Shorting::Never),
                enabled: self.can_short(allow_live_shorting),
            },
            live_order_entry: LiveOrderEntry {
                allowed: blocked_reason.is_none(),
                blocked_reason: blocked_reason.map(String::from),
            },
        }
    }
}

// ── The registry ─────────────────────────────────────────────────────

pub(crate) struct AdapterRegistry {
    adapters: &'static [AdapterDescriptor],
}

/// The adapters compiled into this app.
pub(crate) fn registry() -> &'static AdapterRegistry {
    static REGISTRY: AdapterRegistry = AdapterRegistry { adapters: ADAPTERS };
    &REGISTRY
}

impl AdapterRegistry {
    pub(crate) fn get(&self, id: &str) -> Option<&'static AdapterDescriptor> {
        self.adapters.iter().find(|a| a.id == id)
    }

    /// Adapters configured through the vault, with their forms.
    pub(crate) fn configurable(&self) -> impl Iterator<Item = &'static AdapterDescriptor> {
        self.adapters.iter().filter(|a| a.form.is_some())
    }

    pub(crate) fn credential_form(
        &self,
        id: &str,
    ) -> Option<(&'static AdapterDescriptor, &'static CredentialForm)> {
        let adapter = self.get(id)?;
        Some((adapter, adapter.form.as_ref()?))
    }

    /// Ids that name a broker in an order: those with execution support.
    pub(crate) fn execution_ids(&self) -> Vec<&'static str> {
        let adapters = self.adapters.iter();
        adapters
            .filter(|a| a.execution.is_some())
            .map(|a| a.id)
            .collect()
    }

    pub(crate) fn market_data_ids(&self) -> Vec<&'static str> {
        let adapters = self.adapters.iter();
        adapters
            .filter(|a| a.market_data.is_some())
            .map(|a| a.id)
            .collect()
    }

    /// Why orders may not be placed or changed through `id`; `None` when they may. Deny by
    /// default: an id that is not registered is refused too.
    pub(crate) fn order_block_reason(&self, id: &str) -> Option<&'static str> {
        match self.get(id) {
            Some(adapter) => adapter.order_block_reason(),
            None => Some("Live orders are disabled: this adapter is not registered."),
        }
    }

    pub(crate) fn can_short(&self, id: &str, allow_live_shorting: bool) -> bool {
        self.get(id)
            .is_some_and(|a| a.can_short(allow_live_shorting))
    }

    /// The market data adapter known by this feed id or adapter id.
    pub(crate) fn by_feed(&self, id: &str) -> Option<&'static AdapterDescriptor> {
        self.adapters.iter().find(|a| {
            a.market_data
                .as_ref()
                .is_some_and(|feed| a.id == id || feed.feed_id == id)
        })
    }

    pub(crate) fn capabilities(&self, allow_live_shorting: bool) -> Vec<AdapterCapabilities> {
        let adapters = self.adapters.iter();
        adapters
            .map(|a| a.capabilities(allow_live_shorting))
            .collect()
    }
}

// ── The adapters ─────────────────────────────────────────────────────

const fn field(
    key: &'static str,
    label: &'static str,
    kind: &'static str,
    required: bool,
    help: &'static str,
) -> Field {
    Field {
        key,
        label,
        kind,
        required,
        help,
    }
}

const fn feed_toggle(help: &'static str) -> Field {
    field(
        "market_data_feed",
        "Stream public market data",
        "toggle",
        false,
        help,
    )
}

const fn feed(
    feed_id: &'static str,
    feed_name: &'static str,
    quality: FeedQuality,
) -> Option<FeedSupport> {
    Some(FeedSupport {
        feed_id,
        feed_name,
        quality,
        depth: false,
    })
}

const fn orders_of(
    order_types: &'static [OrderType],
    time_in_force: &'static [TimeInForce],
) -> Option<ExecutionSupport> {
    Some(ExecutionSupport {
        order_types,
        time_in_force,
        order_fields: &[],
        short_order_product: None,
    })
}

const BASIC_ORDERS: &[OrderType] = &[
    OrderType::Market,
    OrderType::Limit,
    OrderType::Stop,
    OrderType::StopLimit,
];
const DAY: &[TimeInForce] = &[TimeInForce::Day];

static ADAPTERS: &[AdapterDescriptor] = &[
    AdapterDescriptor {
        id: "yahoo_finance",
        display_name: "Yahoo Finance",
        short_name: "YF",
        maturity: Maturity::Stable,
        asset_classes: &[
            AssetClass::Equity,
            AssetClass::Etf,
            AssetClass::Fund,
            AssetClass::Index,
            AssetClass::Future,
            AssetClass::Currency,
            AssetClass::Crypto,
        ],
        market_data: feed("yahoo", "Yahoo Finance", FeedQuality::Delayed),
        execution: None,
        orders: Orders::Blocked(
            "Live orders are disabled for Yahoo Finance: it is a data feed and takes no orders.",
        ),
        shorting: Shorting::Never,
        form: None,
    },
    AdapterDescriptor {
        id: "paper",
        display_name: "Paper Trading",
        short_name: "PT",
        maturity: Maturity::Stable,
        // Whatever has a quote.
        asset_classes: &[
            AssetClass::Equity,
            AssetClass::Etf,
            AssetClass::Fund,
            AssetClass::Index,
            AssetClass::Future,
            AssetClass::Option,
            AssetClass::Currency,
            AssetClass::Commodity,
            AssetClass::Crypto,
        ],
        market_data: None,
        execution: orders_of(BASIC_ORDERS, &[]),
        orders: Orders::Simulated,
        shorting: Shorting::Always,
        form: None,
    },
    AdapterDescriptor {
        id: "zerodha",
        display_name: "Zerodha Kite",
        short_name: "ZK",
        maturity: Maturity::Stable,
        asset_classes: &[
            AssetClass::Equity,
            AssetClass::Etf,
            AssetClass::Index,
            AssetClass::Future,
            AssetClass::Option,
        ],
        market_data: feed("zerodha_kite", "Zerodha Kite", FeedQuality::Live),
        execution: Some(ExecutionSupport {
            order_types: BASIC_ORDERS,
            time_in_force: DAY,
            order_fields: &[ChoiceField {
                key: "product",
                label: "Product",
                options: &[
                    ("CNC", "CNC (delivery)"),
                    ("MIS", "MIS (intraday)"),
                    ("NRML", "NRML (F&O carry)"),
                ],
            }],
            // Delivery (CNC) cannot be sold short.
            short_order_product: Some("MIS"),
        }),
        orders: Orders::Live,
        shorting: Shorting::WithLiveSwitch,
        form: Some(CredentialForm {
            category: "broker",
            description: "Indian equities and derivatives. Create a Kite Connect app, then log in daily to get an access token.",
            fields: &[
                field("api_key", "API key", "secret", true, "From the Kite Connect developer console."),
                field("api_secret", "API secret", "secret", true, "Used once per login to exchange the request token. Never shown again."),
                field("redirect_url", "Redirect URL", "text", false, "Must match the redirect URL registered on your Kite Connect app."),
            ],
            token_label: Some("Access Token"),
            session_token_field: Some("access_token"),
            build: build_zerodha,
        }),
    },
    AdapterDescriptor {
        id: "angel_one",
        display_name: "Angel One",
        short_name: "AO",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Equity],
        market_data: feed("angel_one", "Angel One", FeedQuality::Live),
        execution: orders_of(BASIC_ORDERS, DAY),
        orders: Orders::Blocked(
            "Live orders are disabled for Angel One: instruments are not mapped and refusals read as success.",
        ),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "broker",
            description: "SmartAPI access to Indian markets.",
            fields: &[
                field("api_key", "API key", "secret", true, ""),
                field("client_code", "Client code", "text", true, "Your Angel One login id."),
            ],
            token_label: Some("JWT Token"),
            session_token_field: Some("jwt_token"),
            build: build_angel_one,
        }),
    },
    AdapterDescriptor {
        id: "groww",
        display_name: "Groww",
        short_name: "GW",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Equity],
        market_data: feed("groww", "Groww", FeedQuality::Live),
        execution: orders_of(BASIC_ORDERS, DAY),
        orders: Orders::Blocked(
            "Live orders are disabled for Groww: the order endpoints are unverified.",
        ),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "broker",
            description: "Groww trading API.",
            fields: &[field("api_key", "API key", "secret", true, "")],
            token_label: Some("Access Token"),
            session_token_field: Some("access_token"),
            build: build_groww,
        }),
    },
    AdapterDescriptor {
        id: "robinhood",
        display_name: "Robinhood",
        short_name: "RH",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Equity],
        market_data: feed("robinhood", "Robinhood", FeedQuality::Live),
        execution: orders_of(BASIC_ORDERS, DAY),
        orders: Orders::Blocked(
            "Live orders are disabled for Robinhood: the adapter cannot place orders correctly.",
        ),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "broker",
            description: "US equities and crypto.",
            fields: &[field("client_id", "Client id", "secret", false, "Required for order execution; market data only needs an access token.")],
            token_label: Some("Access Token"),
            session_token_field: Some("access_token"),
            build: build_robinhood,
        }),
    },
    AdapterDescriptor {
        id: "binance",
        display_name: "Binance",
        short_name: "BN",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Crypto],
        market_data: Some(FeedSupport {
            feed_id: "binance",
            feed_name: "Binance",
            quality: FeedQuality::Exchange,
            // `get_order_book` reads Binance's public depth for crypto pairs.
            depth: true,
        }),
        execution: orders_of(
            &[
                OrderType::Market,
                OrderType::Limit,
                OrderType::Stop,
                OrderType::StopLimit,
                OrderType::TrailingStop,
            ],
            &[],
        ),
        orders: Orders::Blocked(
            "Live orders are disabled for Binance: changing an order cancels it, and fills are not detected.",
        ),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "broker",
            description: "Crypto spot trading and market data.",
            fields: &[
                field("api_key", "API key", "secret", false, "Required for order execution."),
                field("api_secret", "API secret", "secret", false, ""),
                field("testnet", "Use testnet", "toggle", false, "Route orders to the Binance testnet."),
                feed_toggle("Opens a live Binance price feed for matching watchlist symbols."),
            ],
            token_label: Some("API Key"),
            session_token_field: None,
            build: build_binance,
        }),
    },
    AdapterDescriptor {
        id: "coinbase",
        display_name: "Coinbase Pro",
        short_name: "CB",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Crypto],
        market_data: feed("coinbase", "Coinbase", FeedQuality::Exchange),
        execution: orders_of(
            &[OrderType::Market, OrderType::Limit, OrderType::Stop],
            &[],
        ),
        orders: Orders::Blocked(
            "Live orders are disabled for Coinbase: request signing and order changes are broken.",
        ),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "broker",
            description: "Crypto trading and market data.",
            fields: &[
                field("api_key", "API key", "secret", false, "Required for order execution."),
                field("api_secret", "API secret", "secret", false, ""),
                field("passphrase", "Passphrase", "secret", false, ""),
                feed_toggle("Opens a live Coinbase price feed for matching watchlist symbols."),
            ],
            token_label: Some("API Key"),
            session_token_field: None,
            build: build_coinbase,
        }),
    },
    AdapterDescriptor {
        id: "polymarket",
        display_name: "Polymarket",
        short_name: "PM",
        maturity: Maturity::Experimental,
        asset_classes: &[AssetClass::Prediction],
        market_data: feed("polymarket", "Polymarket", FeedQuality::Exchange),
        execution: None,
        orders: Orders::Blocked("Live orders are disabled for Polymarket: the adapter is a stub."),
        shorting: Shorting::Never,
        form: Some(CredentialForm {
            category: "data",
            description: "Prediction-market data (experimental).",
            fields: &[feed_toggle(
                "Opens a live Polymarket price feed for matching watchlist symbols.",
            )],
            token_label: None,
            session_token_field: None,
            build: build_polymarket,
        }),
    },
];

// ── Constructors ─────────────────────────────────────────────────────

fn build_zerodha(creds: &BrokerCredentials, _feed_enabled: bool) -> Adapters {
    let mut built = Adapters::default();
    if let Some(api_key) = creds.secret("api_key") {
        let token = creds.live_token("access_token");
        // One session and instruments master shared by orders, quotes and the ticker.
        match KiteSession::new(api_key, token) {
            Ok(session) => {
                let instruments = Arc::new(InstrumentMaster::new());
                built.execution = Some(execution(ZerodhaExecutionAdapter::from_shared(
                    session.clone(),
                    instruments.clone(),
                )));
                built.market_data = Some(market_data(ZerodhaKiteAdapter::from_shared(
                    session,
                    instruments,
                )));
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Zerodha session")
            }
        }
    }
    built
}

fn build_angel_one(creds: &BrokerCredentials, _feed_enabled: bool) -> Adapters {
    let mut built = Adapters::default();
    if let (Some(api_key), Some(client_code)) =
        (creds.secret("api_key"), creds.setting("client_code"))
    {
        let token = creds.live_token("jwt_token");
        match AngelOneExecutionAdapter::new(api_key.clone(), client_code, token.clone()) {
            Ok(adapter) => built.execution = Some(execution(adapter)),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Angel One execution adapter")
            }
        }
        match AngelOneMarketDataAdapter::new(api_key, token) {
            Ok(adapter) => built.market_data = Some(market_data(adapter)),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Angel One market data adapter")
            }
        }
    }
    built
}

fn build_groww(creds: &BrokerCredentials, _feed_enabled: bool) -> Adapters {
    let mut built = Adapters::default();
    if let Some(api_key) = creds.secret("api_key") {
        let token = creds.live_token("access_token");
        match GrowwExecutionAdapter::new(api_key.clone(), token.clone()) {
            Ok(adapter) => built.execution = Some(execution(adapter)),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Groww execution adapter")
            }
        }
        match GrowwMarketDataAdapter::new(api_key, token) {
            Ok(adapter) => built.market_data = Some(market_data(adapter)),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Groww market data adapter")
            }
        }
    }
    built
}

fn build_robinhood(creds: &BrokerCredentials, _feed_enabled: bool) -> Adapters {
    let mut built = Adapters::default();
    let token = creds.live_token("access_token");
    if let Some(client_id) = creds.secret("client_id") {
        match RobinhoodExecutionAdapter::new(client_id, token.clone()) {
            Ok(adapter) => built.execution = Some(execution(adapter)),
            Err(err) => {
                tracing::warn!(error = %err, "Failed to initialize Robinhood execution adapter")
            }
        }
    }
    // Market data only needs the (optional) access token.
    match RobinhoodMarketDataAdapter::new(token) {
        Ok(adapter) => built.market_data = Some(market_data(adapter)),
        Err(err) => {
            tracing::warn!(error = %err, "Failed to initialize Robinhood market data adapter")
        }
    }
    built
}

// Public feeds are opt-in: unrelated watchlist symbols must not start exchange sockets merely
// because the app launched.

fn build_binance(creds: &BrokerCredentials, feed_enabled: bool) -> Adapters {
    let keys = creds.secret("api_key").zip(creds.secret("api_secret"));
    Adapters {
        execution: keys.map(|(api_key, api_secret)| {
            execution(BinanceExecutionAdapter::new(
                api_key,
                api_secret,
                creds.flag("testnet"),
            ))
        }),
        market_data: feed_enabled.then(|| market_data(BinanceAdapter::new())),
    }
}

fn build_coinbase(creds: &BrokerCredentials, feed_enabled: bool) -> Adapters {
    let keys = creds.secret("api_key").zip(creds.secret("api_secret"));
    Adapters {
        execution: keys.zip(creds.secret("passphrase")).map(
            |((api_key, api_secret), passphrase)| {
                execution(CoinbaseExecutionAdapter::new(
                    api_key, api_secret, passphrase,
                ))
            },
        ),
        market_data: feed_enabled.then(|| market_data(CoinbaseAdapter::new())),
    }
}

fn build_polymarket(_creds: &BrokerCredentials, feed_enabled: bool) -> Adapters {
    Adapters {
        execution: None,
        market_data: feed_enabled.then(|| market_data(PolymarketAdapter::new())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker_runtime::{build_broker, BrokerCredentials};
    use apex_adapters::execution::paper_trading::PaperTradingAdapter;
    use apex_adapters::market_data::yahoo_finance::YahooFinanceAdapter;
    use apex_core::domain::adapter::{order_type_id, Maturity};
    use apex_core::ports::execution::ExecutionPort;
    use apex_core::ports::market_data::MarketDataPort;
    use serde_json::json;

    const ORDER: [&str; 9] = [
        "yahoo_finance",
        "paper",
        "zerodha",
        "angel_one",
        "groww",
        "robinhood",
        "binance",
        "coinbase",
        "polymarket",
    ];

    fn capabilities() -> Vec<AdapterCapabilities> {
        registry().capabilities(false)
    }

    fn ids(keep: impl Fn(&AdapterCapabilities) -> bool) -> Vec<String> {
        capabilities()
            .into_iter()
            .filter(|c| keep(c))
            .map(|c| c.id)
            .collect()
    }

    /// Credentials that make every constructor build everything it can. Nothing connects.
    fn full_credentials() -> BrokerCredentials {
        let mut creds = BrokerCredentials::default();
        for key in ["api_key", "api_secret", "passphrase", "client_id"] {
            creds.secrets.insert(key.into(), "x".into());
        }
        creds.settings.insert("client_code".into(), "x".into());
        creds
            .settings
            .insert("market_data_feed".into(), "true".into());
        creds
    }

    #[test]
    fn every_adapter_is_listed_once_in_a_stable_order() {
        assert_eq!(ids(|_| true), ORDER);
        assert_eq!(
            registry().configurable().map(|a| a.id).collect::<Vec<_>>(),
            &ORDER[2..]
        );
        assert_eq!(
            registry().execution_ids(),
            [
                "paper",
                "zerodha",
                "angel_one",
                "groww",
                "robinhood",
                "binance",
                "coinbase"
            ]
        );
        assert_eq!(
            registry().market_data_ids(),
            [
                "yahoo_finance",
                "zerodha",
                "angel_one",
                "groww",
                "robinhood",
                "binance",
                "coinbase",
                "polymarket"
            ]
        );
    }

    #[test]
    fn only_zerodha_takes_live_orders_and_only_paper_is_simulated() {
        assert_eq!(ids(|c| c.live_order_entry.allowed), ["zerodha"]);
        assert_eq!(
            ids(|c| c.execution.as_ref().is_some_and(|e| e.simulated)),
            ["paper"]
        );
        for adapter in capabilities() {
            let entry = &adapter.live_order_entry;
            let reason = entry.blocked_reason.as_deref().unwrap_or("");
            assert_eq!(entry.allowed, reason.is_empty(), "{}", adapter.id);
        }
        // The gate the order commands use agrees.
        for id in ORDER {
            assert_eq!(
                registry().order_block_reason(id).is_none(),
                matches!(id, "paper" | "zerodha"),
                "{id}"
            );
        }
    }

    #[test]
    fn experimental_adapters_say_why_live_orders_are_disabled() {
        let experimental = ids(|c| c.maturity == Maturity::Experimental);
        assert_eq!(experimental, &ORDER[3..]);
        for adapter in capabilities() {
            if adapter.maturity != Maturity::Experimental {
                continue;
            }
            assert!(!adapter.live_order_entry.allowed, "{}", adapter.id);
            let reason = adapter.live_order_entry.blocked_reason.unwrap();
            assert!(
                reason.starts_with(&format!(
                    "Live orders are disabled for {}:",
                    adapter.display_name.trim_end_matches(" Pro")
                )),
                "{reason}"
            );
        }
    }

    /// What the registry declares must be what the adapters actually are.
    #[test]
    fn declared_support_matches_the_built_adapters() {
        for declared in capabilities() {
            let id = declared.id.as_str();
            // Paper and Yahoo are built into the app; the rest come from their constructors.
            let mut execution: Option<Arc<dyn ExecutionPort>> = None;
            let mut market_data: Option<Arc<dyn MarketDataPort>> = None;
            match id {
                "paper" => execution = Some(Arc::new(PaperTradingAdapter::new())),
                "yahoo_finance" => market_data = Some(Arc::new(YahooFinanceAdapter::new())),
                _ => {
                    let built = build_broker(id, &full_credentials(), "yahoo_finance").unwrap();
                    (execution, market_data) = (built.execution, built.market_data);
                }
            }
            assert_eq!(declared.execution.is_some(), execution.is_some(), "{id}");
            assert_eq!(
                declared.market_data.is_some(),
                market_data.is_some(),
                "{id}"
            );
            if let (Some(declared), Some(built)) = (&declared.execution, &execution) {
                assert_eq!(built.broker_id(), id);
                let built: Vec<_> = built
                    .supported_order_types()
                    .iter()
                    .map(order_type_id)
                    .collect();
                assert_eq!(declared.order_types, built, "{id}");
            }
            if let (Some(declared), Some(built)) = (&declared.market_data, &market_data) {
                assert_eq!(declared.feed_id, built.adapter_id(), "{id}");
            }
        }
    }

    #[test]
    fn zerodha_serialises_to_the_documented_shape() {
        let zerodha = capabilities().into_iter().find(|c| c.id == "zerodha");
        assert_eq!(
            serde_json::to_value(zerodha.unwrap()).unwrap(),
            json!({
                "id": "zerodha",
                "display_name": "Zerodha Kite",
                "short_name": "ZK",
                "maturity": "stable",
                "asset_classes": ["equity", "etf", "index", "future", "option"],
                "configurable": true,
                "market_data": {
                    "feed_id": "zerodha_kite", "feed_name": "Zerodha Kite",
                    "quality": "live", "depth": false
                },
                "execution": {
                    "simulated": false,
                    "order_types": ["market", "limit", "stop", "stop_limit"],
                    "time_in_force": ["day"],
                    "order_fields": [{
                        "key": "product", "label": "Product",
                        "options": [
                            {"value": "CNC", "label": "CNC (delivery)"},
                            {"value": "MIS", "label": "MIS (intraday)"},
                            {"value": "NRML", "label": "NRML (F&O carry)"}
                        ]
                    }]
                },
                "shorting": {"supported": true, "enabled": false},
                "live_order_entry": {"allowed": true, "blocked_reason": null}
            })
        );
    }

    #[test]
    fn absent_support_is_null_not_missing() {
        for (id, absent) in [("polymarket", "execution"), ("paper", "market_data")] {
            let adapter = capabilities().into_iter().find(|c| c.id == id).unwrap();
            let value = serde_json::to_value(adapter).unwrap();
            assert_eq!(value.get(absent), Some(&serde_json::Value::Null), "{id}");
        }
    }

    #[test]
    fn shorting_follows_the_automation_switch_for_live_brokers() {
        let shorting = |switch: bool, id: &str| {
            let found = registry().capabilities(switch);
            let s = found.into_iter().find(|c| c.id == id).unwrap().shorting;
            (s.supported, s.enabled)
        };
        for switch in [false, true] {
            assert_eq!(shorting(switch, "paper"), (true, true));
            assert_eq!(shorting(switch, "zerodha"), (true, switch));
            for id in [
                "yahoo_finance",
                "angel_one",
                "groww",
                "robinhood",
                "binance",
                "coinbase",
                "polymarket",
            ] {
                assert_eq!(shorting(switch, id), (false, false), "{id}");
            }
        }
    }

    #[test]
    fn feeds_are_found_by_feed_id_or_adapter_id() {
        for (asked, id) in [
            ("yahoo", "yahoo_finance"),
            ("yahoo_finance", "yahoo_finance"),
            ("zerodha_kite", "zerodha"),
            ("zerodha", "zerodha"),
            ("binance", "binance"),
        ] {
            assert_eq!(registry().by_feed(asked).map(|a| a.id), Some(id), "{asked}");
        }
        assert!(registry().by_feed("paper").is_none());
        assert!(registry().by_feed("some_custom").is_none());
    }

    #[tokio::test]
    async fn a_loaded_kite_catalogue_is_searched_without_a_session() {
        use apex_adapters::kite::instruments::InstrumentMaster;
        use apex_adapters::kite::KiteSession;
        use apex_adapters::market_data::zerodha_kite::ZerodhaKiteAdapter;

        let session = KiteSession::new("key".into(), None).unwrap();
        let master = std::sync::Arc::new(InstrumentMaster::new());
        master.load_csv(
            "instrument_token,tradingsymbol,name,tick_size,lot_size,instrument_type,segment,exchange\n\
             1,RELIANCE,RELIANCE INDUSTRIES,0.05,1,EQ,NSE,NSE\n",
        );
        let feed = market_data(ZerodhaKiteAdapter::from_shared(session, master));
        let found = feed.session.search_instruments("reli".into(), 5).unwrap();
        let found = found.await;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "RELIANCE.NS");
        assert_eq!(found[0].tick_size, Some(0.05));
        // Adapters without a catalogue say so.
        let yahoo = market_data(apex_adapters::market_data::binance::BinanceAdapter::new());
        assert!(yahoo.session.search_instruments("btc".into(), 5).is_none());
    }
}
