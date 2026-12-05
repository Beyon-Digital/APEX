//! The shadow order manager: an `apex-oms` book built from the app's own order events.
//!
//! It is never given a real venue and it has no limits and no halts, so it cannot send, refuse
//! or hold up anything. Where the order manager needs a venue's answer, [`ReplayVenue`] repeats
//! the one the real venue already gave.

use super::record::Observation;
use apex_adapters::kite::{parse_symbol, to_apex_symbol};
use apex_journal::{Actor, ActorKind, Journal};
use apex_model::{
    ClientOrderId, Notional, OrderEvent, OrderState, Px, Qty, Rounding, TradeId, VenueOrderId,
};
use apex_oms::{
    FillOutcome, FillReport, NewOrder, Oms, OmsConfig, OmsError, OrderKind, OrderRecord,
    RiskLimits, Side, Venue, VenueError, VenueOrder, ORDER_VENUES,
};
use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::str::FromStr;
use std::sync::Arc;

pub(super) const PAPER: &str = "paper";
const ZERODHA: &str = "zerodha";
/// Submissions whose venue answer is still awaited. The oldest is forgotten beyond this.
const MAX_INTENTS: usize = 4096;
/// Trades the shadow made out of the app's cumulative fill figures.
const TRADE_PREFIX: &str = "app:";
/// What the app calls an order whose broker id it never learned: this and the request id.
const UNKNOWN_PREFIX: &str = "unknown-";

/// Repeats what a venue said. Nothing here reaches a broker.
struct ReplayVenue<'a> {
    id: &'a str,
    answer: Result<VenueOrderId, VenueError>,
}

#[allow(clippy::double_must_use)]
#[async_trait]
impl Venue for ReplayVenue<'_> {
    fn id(&self) -> &str {
        self.id
    }

    async fn place(&self, _: &NewOrder) -> Result<VenueOrderId, VenueError> {
        self.answer.clone()
    }

    async fn cancel(&self, _: &ClientOrderId, _: Option<&VenueOrderId>) -> Result<(), VenueError> {
        Err(VenueError::Refused("the shadow reaches no venue".into()))
    }

    async fn lookup(&self, _: &ClientOrderId) -> Result<Option<VenueOrder>, String> {
        Err("the shadow reaches no venue".into())
    }
}

/// An order the app is about to send.
struct Intent {
    order: NewOrder,
    /// The price the app's risk engine valued it at.
    valued: Option<Px>,
}

#[derive(Default)]
struct Intents {
    waiting: BTreeMap<String, Intent>,
    oldest: VecDeque<String>,
}

impl Intents {
    fn hold(&mut self, request: String, intent: Intent) {
        self.waiting.insert(request.clone(), intent);
        self.oldest.push_back(request);
        while self.oldest.len() > MAX_INTENTS {
            if let Some(request) = self.oldest.pop_front() {
                self.waiting.remove(&request);
            }
        }
    }
}

/// Per venue and venue order id, the quantity and value already booked as trades.
type Booked = HashMap<(String, String), (Qty, Notional)>;

pub(super) struct ShadowBook {
    oms: Oms,
    intents: Intents,
    booked: Booked,
}

/// The same order gets the same id in every run, so no table has to survive a restart.
fn client_order_id(request: &str) -> Result<ClientOrderId, String> {
    let digest = Sha256::digest(format!("apex-shadow-order\n{request}").as_bytes());
    let text = format!("sh{}", &hex::encode(digest)[..18]);
    ClientOrderId::new(text).map_err(|e| e.to_string())
}

/// An `f64` of the old order path as a fixed-point figure: 12 places, ties to even.
pub(super) fn fixed<T: FromStr>(value: f64) -> Option<T> {
    value
        .is_finite()
        .then(|| format!("{value:.12}").parse().ok())
        .flatten()
}

fn number<T: FromStr>(value: &Value) -> Option<T> {
    fixed(value.as_f64()?)
}

/// The name the book keeps an instrument under. Zerodha answers with the exchange spelled the
/// adapter's way, whatever was typed.
pub(super) fn instrument(venue: &str, symbol: &str, exchange: Option<&str>) -> String {
    if venue != ZERODHA {
        return symbol.to_string();
    }
    let parsed = parse_symbol(symbol);
    let exchange = exchange.map_or(parsed.exchange, str::to_uppercase);
    to_apex_symbol(&exchange, &parsed.tradingsymbol)
}

fn side(value: &Value) -> Option<Side> {
    match value.as_str()? {
        "buy" => Some(Side::Buy),
        "sell" => Some(Side::Sell),
        _ => None,
    }
}

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str, String> {
    data[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("the event has no '{key}'"))
}

/// The order a `submitted` event describes.
fn intended(venue: &str, data: &Value) -> Result<(String, Intent), String> {
    let request = text(data, "request_id")?.to_string();
    let asked = &data["request"];
    let price: Option<Px> = number(&asked["price"]);
    let trigger: Option<Px> = number(&asked["stop_price"]);
    let wanted = text(asked, "order_type")?;
    let kind = match (wanted, price, trigger) {
        ("limit", Some(price), _) => OrderKind::Limit { price },
        ("stop", _, Some(trigger)) => OrderKind::Stop { trigger },
        ("stop_limit", Some(price), Some(trigger)) => OrderKind::StopLimit { trigger, price },
        // A market order, or one the order manager has no kind for.
        _ => OrderKind::Market,
    };
    let mut params = BTreeMap::new();
    if kind == OrderKind::Market && wanted != "market" {
        params.insert("order_type".to_string(), wanted.to_string());
    }
    let broker = &asked["broker_params"];
    for key in ["product", "exchange", "validity", "variety"] {
        if let Some(value) = broker[key].as_str() {
            params.insert(key.to_string(), value.to_string());
        }
    }
    if let Some(tag) = asked["tag"].as_str() {
        params.insert("tag".to_string(), tag.to_string());
    }
    let symbol = text(asked, "symbol")?;
    let order = NewOrder {
        client_order_id: client_order_id(&request)?,
        instrument: instrument(venue, symbol, broker["exchange"].as_str()),
        side: side(&asked["side"]).ok_or("the order has no side")?,
        quantity: number(&asked["quantity"]).ok_or("the order has no usable quantity")?,
        kind,
        params,
    };
    Ok((
        request,
        Intent {
            order,
            valued: number(&data["valued_price"]),
        },
    ))
}

/// What earlier runs booked, rebuilt from their own trades on the journal.
fn booked_so_far(journal: &Journal) -> Result<Booked, String> {
    let mut booked = Booked::new();
    let mut seen = HashSet::new();
    journal
        .replay(1, |record| {
            if record.kind != "oms.fill" {
                return;
            }
            let trade = &record.payload["trade"];
            let (Some(venue), Some(order), Some(id)) = (
                trade["venue"].as_str(),
                trade["venue_order_id"].as_str(),
                trade["trade_id"].as_str(),
            ) else {
                return;
            };
            // A trade is recorded again when it is attached to its order.
            if !id.starts_with(TRADE_PREFIX) || !seen.insert((venue.to_string(), id.to_string())) {
                return;
            }
            let figure = |key: &str| trade[key].as_str().unwrap_or_default().to_string();
            let (Ok(quantity), Ok(price)) = (
                figure("quantity").parse::<Qty>(),
                figure("price").parse::<Px>(),
            ) else {
                return;
            };
            let entry = booked
                .entry((venue.to_string(), order.to_string()))
                .or_default();
            let value = price.checked_notional(quantity, Rounding::HalfEven);
            if let (Some(total), Some(sum)) = (
                entry.0.checked_add(quantity),
                value.and_then(|value| entry.1.checked_add(value)),
            ) {
                *entry = (total, sum);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(booked)
}

fn trade_id(order: &str, cumulative: Qty) -> Result<TradeId, String> {
    let mut id = format!("{TRADE_PREFIX}{order}:{cumulative}");
    if id.len() > 128 {
        let digest = hex::encode(Sha256::digest(order.as_bytes()));
        id = format!("{TRADE_PREFIX}{digest}:{cumulative}");
    }
    TradeId::new(id).map_err(|e| e.to_string())
}

/// A report that does not fit the order is already on record as an anomaly of the order manager.
fn noted<T>(result: Result<T, OmsError>) -> Result<(), String> {
    match result {
        Ok(_) | Err(OmsError::Transition(_)) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

impl ShadowBook {
    /// Rebuild the book from the journal and bring the paper account to the empty state the
    /// paper simulator starts every run in.
    pub async fn open(journal: Arc<Journal>, session: &str) -> Result<ShadowBook, String> {
        let booked = booked_so_far(&journal)?;
        let oms = Oms::open(
            journal,
            OmsConfig {
                limits: RiskLimits::unlimited(),
            },
            Arc::new(|| chrono::Local::now().date_naive()),
        )
        .await
        .map_err(|e| e.to_string())?;
        let book = ShadowBook {
            oms,
            intents: Intents::default(),
            booked,
        };
        book.empty_paper_account(session).await?;
        Ok(book)
    }

    async fn empty_paper_account(&self, session: &str) -> Result<(), String> {
        let actor = || Actor::new(ActorKind::System, "apex-tauri").with_session(session);
        let reason = "the paper account starts empty with each run of the app";
        for order in self.oms.pending_lookups() {
            if order.venue == PAPER {
                let id = &order.client_order_id;
                noted(
                    self.oms
                        .report(PAPER, id, OrderEvent::Cancelled, actor())
                        .await,
                )?;
            }
        }
        for (instrument, position) in self.oms.positions(PAPER) {
            let price = position
                .cost
                .checked_div_qty(position.quantity, Rounding::HalfEven)
                .filter(|price| price.is_positive())
                .unwrap_or(Px::from_int(1));
            let change = position
                .quantity
                .checked_neg()
                .ok_or("a paper position is out of range")?;
            self.oms
                .adjust_position(PAPER, &instrument, change, price, reason, actor())
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn oms(&self) -> &Oms {
        &self.oms
    }

    /// Whether events of this venue feed the book.
    pub fn concerns(venue: &str) -> bool {
        ORDER_VENUES.contains(&venue)
    }

    /// Whether applying an event can make the order manager write, and so wait for the disk.
    pub fn may_write(event: &str) -> bool {
        matches!(
            event,
            "broker_ack"
                | "rejected"
                | "outcome_unknown"
                | "outcome_resolved"
                | "status"
                | "fill"
                | "cancelled"
                | "modified"
        )
    }

    pub async fn apply(&mut self, observation: &Observation, actor: Actor) -> Result<(), String> {
        let event = &observation.event;
        let (venue, order, data) = (
            event.broker_id.as_str(),
            event.order_id.as_str(),
            &event.data,
        );
        match event.event.as_str() {
            "submitted" => {
                // A live order the audit ledger could not take is not sent.
                if observation.ledger_recorded == Some(false) && venue != PAPER {
                    return Ok(());
                }
                let (request, intent) = intended(venue, data)?;
                self.intents.hold(request, intent);
                Ok(())
            }
            "risk_accepted" => {
                if let Some(intent) = self.intents.waiting.get_mut(text(data, "request_id")?) {
                    intent.valued = number(&data["valued_price"]);
                }
                Ok(())
            }
            "risk_rejected" => {
                self.intents.waiting.remove(text(data, "request_id")?);
                Ok(())
            }
            "broker_ack" => {
                let answer = VenueOrderId::new(order).map_err(|e| e.to_string())?;
                self.sent(venue, data, Ok(answer), actor).await
            }
            "outcome_unknown" => {
                let reason = data["reason"].as_str().unwrap_or_default().to_string();
                self.sent(venue, data, Err(VenueError::Unknown(reason)), actor)
                    .await
            }
            // Without an order id the order never got one: refused on the way out.
            "rejected" if order.is_empty() => {
                if data["stage"] == "broker" {
                    let reason = data["reason"].as_str().unwrap_or_default().to_string();
                    self.sent(venue, data, Err(VenueError::Refused(reason)), actor)
                        .await
                } else {
                    self.intents.waiting.remove(text(data, "request_id")?);
                    Ok(())
                }
            }
            "outcome_resolved" => {
                let stand_in = text(data, "unknown_order_id")?;
                let Some(request) = stand_in.strip_prefix(UNKNOWN_PREFIX) else {
                    return Ok(());
                };
                let id = client_order_id(request)?;
                if self.oms.order(&id).is_none() {
                    return Ok(());
                }
                let found = text(data, "broker_order_id")?;
                let venue_order_id = VenueOrderId::new(found).map_err(|e| e.to_string())?;
                let ack = OrderEvent::Ack { venue_order_id };
                noted(self.oms.report(venue, &id, ack, actor).await)
            }
            "status" | "fill" | "cancelled" | "modified" | "rejected" if !order.is_empty() => {
                // The cancel of a paper order left over from the last run is not news of a fill.
                let leftover = event
                    .source
                    .as_ref()
                    .is_some_and(|source| source.kind == "startup_cleanup");
                self.seen(venue, order, data, leftover, actor).await
            }
            _ => Ok(()),
        }
    }

    /// The app sent an order and this is what the venue answered.
    async fn sent(
        &mut self,
        venue: &str,
        data: &Value,
        answer: Result<VenueOrderId, VenueError>,
        actor: Actor,
    ) -> Result<(), String> {
        // No intent: it was lost in a gap. Its fills are still booked, as an outside order's.
        let Some(intent) = self.intents.waiting.remove(text(data, "request_id")?) else {
            return Ok(());
        };
        let replay = ReplayVenue { id: venue, answer };
        match self
            .oms
            .submit(&replay, intent.order, intent.valued, actor)
            .await
        {
            Ok(submitted) => submitted.journal_error.map_or(Ok(()), Err),
            Err(error) => Err(error.to_string()),
        }
    }

    fn named(&self, venue: &str, order: &str) -> Result<Option<OrderRecord>, String> {
        if let Some(request) = order.strip_prefix(UNKNOWN_PREFIX) {
            return Ok(self.oms.order(&client_order_id(request)?));
        }
        let id = VenueOrderId::new(order).map_err(|e| e.to_string())?;
        Ok(self.oms.order_by_venue_id(venue, &id))
    }

    /// The app reported the state of an order.
    async fn seen(
        &mut self,
        venue: &str,
        order: &str,
        data: &Value,
        leftover: bool,
        actor: Actor,
    ) -> Result<(), String> {
        let record = self.named(venue, order)?;
        let id = record.as_ref().map(|r| r.life.client_order_id().clone());
        let quantity: Option<Qty> = number(&data["quantity"]);
        // A larger quantity makes room for the fill; a smaller one has to wait for it.
        let grown = match (&record, quantity) {
            (Some(record), Some(quantity)) => quantity > record.life.quantity(),
            _ => false,
        };
        if grown {
            self.amend(venue, id.as_ref(), quantity, actor.clone())
                .await?;
        }
        let stand_in = order.starts_with(UNKNOWN_PREFIX);
        if !leftover && !stand_in && data["filled_qty"].as_f64().is_some_and(|f| f > 0.0) {
            self.fill(venue, order, record.as_ref(), data, actor.clone())
                .await?;
        }
        if !grown {
            self.amend(venue, id.as_ref(), quantity, actor.clone())
                .await?;
        }
        let Some(id) = id else {
            return Ok(());
        };
        let ended = match data["status"].as_str() {
            Some("cancelled") => OrderEvent::Cancelled,
            Some("rejected") => OrderEvent::Rejected {
                reason: data["rejection_reason"]
                    .as_str()
                    .unwrap_or("rejected")
                    .to_string(),
            },
            _ => return Ok(()),
        };
        noted(self.oms.report(venue, &id, ended, actor).await)
    }

    async fn amend(
        &self,
        venue: &str,
        id: Option<&ClientOrderId>,
        quantity: Option<Qty>,
        actor: Actor,
    ) -> Result<(), String> {
        let (Some(id), Some(quantity)) = (id, quantity) else {
            return Ok(());
        };
        let Some(record) = self.oms.order(id) else {
            return Ok(());
        };
        let amendable = matches!(
            record.life.state(),
            OrderState::Open | OrderState::PartiallyFilled
        );
        if !amendable || record.life.quantity() == quantity || quantity <= record.life.filled() {
            return Ok(());
        }
        let amended = OrderEvent::Amended { quantity };
        noted(self.oms.report(venue, id, amended, actor).await)
    }

    /// Book what has filled since the last report, as one trade.
    async fn fill(
        &mut self,
        venue: &str,
        order: &str,
        record: Option<&OrderRecord>,
        data: &Value,
        actor: Actor,
    ) -> Result<(), String> {
        let cumulative: Qty =
            number(&data["filled_qty"]).ok_or("the filled quantity is out of range")?;
        let key = (venue.to_string(), order.to_string());
        let (before, value_before) = self.booked.get(&key).copied().unwrap_or_default();
        if cumulative <= before {
            return Ok(());
        }
        let average: Px = number(&data["avg_price"])
            .filter(|price: &Px| price.is_positive())
            .ok_or_else(|| format!("order {order} reports a fill without a price"))?;
        let value = average
            .checked_notional(cumulative, Rounding::HalfEven)
            .ok_or("the filled value is out of range")?;
        let quantity = cumulative
            .checked_sub(before)
            .ok_or("the filled quantity is out of range")?;
        // The price of the new part, from the change in the value filled.
        let price = value
            .checked_sub(value_before)
            .and_then(|value| value.checked_div_qty(quantity, Rounding::HalfEven))
            .filter(|price| price.is_positive())
            .unwrap_or(average);
        let (name, side) = match record {
            Some(record) => (record.order.instrument.clone(), record.order.side),
            None => (
                instrument(venue, text(data, "symbol")?, None),
                side(&data["side"]).ok_or("the fill has no side")?,
            ),
        };
        let report = FillReport {
            client_order_id: record.map(|r| r.life.client_order_id().clone()),
            venue_order_id: Some(VenueOrderId::new(order).map_err(|e| e.to_string())?),
            instrument: name,
            side,
            trade_id: trade_id(order, cumulative)?,
            quantity,
            price,
            fee: Notional::ZERO,
            day: None,
        };
        match self.oms.record_fill(venue, report, actor).await {
            Ok(FillOutcome::Conflict(why)) => Err(why),
            Ok(_) => {
                self.booked.insert(key, (cumulative, value));
                Ok(())
            }
            Err(error) => Err(error.to_string()),
        }
    }
}
