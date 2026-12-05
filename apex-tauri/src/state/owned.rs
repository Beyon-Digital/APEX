//! Closing what an automation rule or a strategy session opened, and nothing else.
//!
//! Design: `docs/superpowers/specs/2026-12-05-automated-closes-design.md`.

use super::*;
use apex_core::application::holding::{Holding, OwnOrder};
use apex_core::domain::models::{OrderId, PositionClose, Symbol};

/// Float noise in a broker's quantities.
const DUST: f64 = 1e-9;

/// What can be done with a holding as the broker stands now.
#[derive(Debug)]
pub(crate) enum Standing {
    /// `owned` of the row is still the caller's. `on_record` is what rules and sessions together
    /// have on record in it.
    Open { owned: f64, on_record: f64 },
    /// All of it has been closed: forget it.
    Spent,
    /// It no longer describes anything at the broker: forget it and carry on.
    Void(String),
    /// The position was closed by someone else: forget it, and send nothing this time.
    Gone(String),
    /// Nothing may be sent now. The record is kept.
    Blocked(String),
}

fn label(holding: &Holding) -> String {
    match &holding.product {
        Some(product) => format!("{} {product}", holding.symbol),
        None => holding.symbol.clone(),
    }
}

impl AppState {
    /// Read from the broker how far the orders of a holding have got. One that cannot be read
    /// stays as it was, which for a closing order means filled in full.
    pub(crate) async fn read_fills(&self, holding: &mut Holding) {
        let broker_id = holding.broker_id.clone();
        for order in std::iter::once(&mut holding.entry).chain(holding.exits.iter_mut()) {
            if order.done {
                continue;
            }
            let id = OrderId(order.order_id.clone());
            match self.otm.order_report(&broker_id, &id).await {
                Ok(report) => order.report(&report),
                Err(error) => {
                    tracing::warn!(order = %id.0, %error, "could not read a fill");
                }
            }
        }
        holding.lapse(chrono::Utc::now());
    }

    /// What the other rules and running sessions have on record in the same row.
    fn recorded_by_others(&self, key: &str, holding: &Holding) -> f64 {
        let now = chrono::Utc::now();
        let rules = self
            .automations
            .list()
            .into_iter()
            .filter(|rule| rule.enabled && format!("automation:{}", rule.id) != key)
            .filter_map(|rule| rule.holding);
        let sessions: Vec<Holding> = self
            .session_holdings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .filter(|(other, _)| other.as_str() != key)
            .map(|(_, held)| held.clone())
            .collect();
        rules
            .chain(sessions)
            .filter(|other| {
                other.broker_id == holding.broker_id
                    && other.product == holding.product
                    && other.exchange == holding.exchange
                    && other.side == holding.side
                    && self
                        .otm
                        .same_instrument(&holding.broker_id, &other.symbol, &holding.symbol)
                    && other.void_reason(now, &self.run_id).is_none()
            })
            .map(|other| other.owned())
            .sum()
    }

    /// Look at a holding against its orders and the broker's positions. `key` names the caller
    /// (`automation:<id>` or `strategy:<path>`) so that its own record is not counted twice.
    pub(crate) async fn check_holding(&self, key: &str, holding: &mut Holding) -> Standing {
        if let Some(reason) = holding.void_reason(chrono::Utc::now(), &self.run_id) {
            return Standing::Void(reason);
        }
        self.read_fills(holding).await;
        if !holding.entry.done && holding.entry.filled <= 0.0 {
            return Standing::Blocked(format!(
                "opening order {} has not finished or could not be read; nothing was sent",
                holding.entry.order_id
            ));
        }
        if holding.owned() <= DUST {
            return if holding.settled() {
                Standing::Spent
            } else {
                Standing::Blocked("a closing order has not finished; nothing was sent".into())
            };
        }
        let broker_id = holding.broker_id.clone();
        if let Err(error) = self.otm.reconcile_positions(&broker_id).await {
            return Standing::Blocked(format!(
                "could not read the {broker_id} position ({error}); no order was sent"
            ));
        }
        let label = label(holding);
        let row = self
            .otm
            .positions_in(&broker_id, &holding.symbol)
            .into_iter()
            .find(|position| position.quantity > 0.0 && holding.is_row(position));
        let Some(row) = row else {
            return if holding.settled() {
                Standing::Gone(format!(
                    "the {label} position opened here is not open at {broker_id}: it was closed \
                     outside APEX's record, or is not showing yet. Nothing was sent; check \
                     {broker_id}"
                ))
            } else {
                Standing::Blocked(format!(
                    "the {label} position is not showing at {broker_id} yet; nothing was sent"
                ))
            };
        };
        let owned = holding.owned();
        let on_record = owned + self.recorded_by_others(key, holding);
        if row.quantity + DUST < on_record {
            return Standing::Blocked(format!(
                "the {label} position at {broker_id} is {}, less than the {on_record} on record \
                 as opened by rules and strategies. Something else traded it, so APEX cannot tell \
                 whose the rest is; nothing was sent. Close it yourself in Positions or in the \
                 broker's app",
                row.quantity
            ));
        }
        Standing::Open { owned, on_record }
    }

    /// Close `quantity` of a holding found [`Standing::Open`], with a reduce-only close of its
    /// row, and put the order on the holding's record. `symbol` is the caller's spelling, which
    /// its quotes go by, and `tag` names the caller on the order.
    pub(crate) async fn close_holding(
        &self,
        holding: &mut Holding,
        symbol: &str,
        quantity: f64,
        on_record: f64,
        source: OrderSource,
        tag: &str,
    ) -> std::result::Result<OrderId, SendFailure> {
        let close = PositionClose {
            symbol: Symbol(symbol.to_string()),
            exchange: holding.exchange.clone(),
            product: holding.product.clone(),
            side: holding.side.clone(),
            quantity: quantity.min(holding.owned()),
        };
        let asked = close.quantity;
        let broker_id = holding.broker_id.clone();
        let sent = self
            .unattended_close(close, &broker_id, source, tag, on_record)
            .await;
        match &sent {
            Ok(id) => holding.exits.push(OwnOrder::sent(&id.0, asked)),
            // It may have closed that much, so it is not asked for again.
            Err(SendFailure::MaybeSent { order_id, .. }) => holding.exits.push(match order_id {
                Some(id) => OwnOrder::sent(&id.0, asked),
                None => OwnOrder::filled("unknown", asked),
            }),
            Err(SendFailure::NotSent(_)) => {}
        }
        if sent.is_ok() {
            self.read_fills(holding).await;
        }
        sent
    }
}
