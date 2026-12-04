# Adapter guide: adding a broker adapter

How adapters are wired **today**. A plugin SDK that replaces most of these steps is planned; see
[the upgrade design](superpowers/specs/2026-12-04-apex-studio-upgrade-design.md).

## The ports

Adapters implement traits in `apex-core/src/ports/` and live in `apex-adapters/src/`:

- `ExecutionPort` (`execution.rs`): placing, changing and cancelling orders, positions and balance.
  Methods with defaults cover open-order listing, holdings, realised P&L, pushed order updates and
  finding an order by its tag.
- `MarketDataPort` (`market_data.rs`): subscribe, unsubscribe, snapshot and history, plus
  `supports_symbol` and `priority`, which decide which feed serves a ticker.

Rules an execution adapter must follow:

- If a placement may have reached the broker but you cannot tell (timeout, dropped connection,
  server error), return `OutcomeUnknown` with the tag you sent, and implement
  `find_order_by_client_tag`. A plain error means the order was **not** placed.
- Never report success for a cancel or change the broker refused.
- `modify_order` must not cancel an order it cannot replace.
- Set `Order::broker_id` to your own id.
- Override `MarketDataPort::supports_symbol`; the default claims every ticker.

## A minimal execution adapter

Create `apex-adapters/src/execution/mock_broker.rs`:

```rust
use std::collections::HashMap;

use anyhow::{anyhow, Result};
use apex_core::domain::models::*;
use apex_core::ports::execution::ExecutionPort;
use apex_core::ports::market_data::AdapterHealth;
use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::RwLock;

/// A broker that fills market orders at once and rests everything else.
#[derive(Default)]
pub struct MockBrokerAdapter {
    orders: RwLock<HashMap<String, Order>>,
}

#[async_trait]
impl ExecutionPort for MockBrokerAdapter {
    async fn place_order(&self, request: &NewOrderRequest) -> Result<OrderId> {
        let id = OrderId(uuid::Uuid::new_v4().to_string());
        let filled = request.order_type == OrderType::Market;
        let now = Utc::now();
        let order = Order {
            id: id.clone(),
            symbol: request.symbol.clone(),
            side: request.side.clone(),
            order_type: request.order_type.clone(),
            quantity: request.quantity,
            price: request.price,
            stop_price: request.stop_price,
            status: if filled {
                OrderStatus::Filled
            } else {
                OrderStatus::Open
            },
            filled_qty: if filled { request.quantity } else { 0.0 },
            avg_price: if filled {
                request.price.unwrap_or(100.0)
            } else {
                0.0
            },
            created_at: now,
            updated_at: now,
            broker_id: "mock_broker".into(),
            source: request.tag.clone().unwrap_or_else(|| "api".into()),
            rejection_reason: None,
        };
        self.orders.write().await.insert(id.0.clone(), order);
        Ok(id)
    }

    async fn cancel_order(&self, order_id: &OrderId) -> Result<()> {
        let mut orders = self.orders.write().await;
        let order = orders
            .get_mut(&order_id.0)
            .ok_or_else(|| anyhow!("Unknown order {}", order_id.0))?;
        if order.status == OrderStatus::Filled {
            return Err(anyhow!("Order {} is already filled", order_id.0));
        }
        order.status = OrderStatus::Cancelled;
        order.updated_at = Utc::now();
        Ok(())
    }

    async fn modify_order(&self, order_id: &OrderId, params: &ModifyParams) -> Result<()> {
        let mut orders = self.orders.write().await;
        let order = orders
            .get_mut(&order_id.0)
            .ok_or_else(|| anyhow!("Unknown order {}", order_id.0))?;
        if let Some(price) = params.price {
            order.price = Some(price);
        }
        if let Some(quantity) = params.quantity {
            order.quantity = quantity;
        }
        order.updated_at = Utc::now();
        Ok(())
    }

    async fn get_order_status(&self, order_id: &OrderId) -> Result<Order> {
        self.orders
            .read()
            .await
            .get(&order_id.0)
            .cloned()
            .ok_or_else(|| anyhow!("Unknown order {}", order_id.0))
    }

    async fn get_positions(&self) -> Result<Vec<Position>> {
        Ok(Vec::new())
    }

    async fn get_account_balance(&self) -> Result<AccountBalance> {
        Ok(AccountBalance {
            total_value: 1_000_000.0,
            cash: 1_000_000.0,
            margin_used: 0.0,
            margin_available: 1_000_000.0,
            unrealized_pnl: 0.0,
            realized_pnl: 0.0,
            currency: "INR".into(),
        })
    }

    fn broker_id(&self) -> &'static str {
        "mock_broker"
    }

    fn supported_order_types(&self) -> &[OrderType] {
        &[OrderType::Market, OrderType::Limit]
    }

    fn health(&self) -> AdapterHealth {
        AdapterHealth::Healthy
    }
}
```

and a test (here in the same file or under `apex-adapters/tests/`):

```rust
#[tokio::test]
async fn places_and_cancels() {
    let adapter = MockBrokerAdapter::default();
    let id = adapter
        .place_order(&NewOrderRequest {
            symbol: Symbol("TEST.NS".into()),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: 10.0,
            price: Some(100.0),
            stop_price: None,
            tag: None,
            broker_params: None,
        })
        .await
        .unwrap();
    adapter.cancel_order(&id).await.unwrap();
    assert_eq!(
        adapter.get_order_status(&id).await.unwrap().status,
        OrderStatus::Cancelled
    );
}
```

## Wiring it in

There is no registry yet, so a new broker id has to be added in each of these places:

1. `apex-adapters/src/execution/mod.rs` (and `market_data/mod.rs`): declare the module.
2. `apex-tauri/src/broker_runtime.rs`: `CONFIGURABLE_BROKERS`, `session_token_field`, an arm in
   `build_broker`, a variant in `ExecutionHandle` / `MarketDataHandle` and their match arms, and
   `live_block_reason` while the adapter is not yet safe for live orders.
3. `apex-tauri/src/commands/adapters.rs`: the credential form schema.
4. `apex-tauri/src/validation.rs` and `commands/settings.rs`: the accepted ids.
5. `apex-tauri/src/commands/market.rs`: feed name and quality (market data).
6. `apex-tauri/src/commands/signal_policy.rs`: whether the broker can short.
7. `apex-ui/src/lib/feeds.ts` and `components/workspace/Workspace.tsx`: labels.
8. `apex-ui/src/lib/tauri.ts`: browser-mock entries used by the UI tests.

Credentials are entered in the app and stored in the encrypted vault; `config/apex.toml` does not
configure adapters, and unknown sections in it are ignored.

## Checklist

- [ ] Unknown outcomes, refusals and rejections are told apart
- [ ] Reconnects, rate limits and request timeouts for network brokers
- [ ] `health()` reports the real state
- [ ] No panics on unexpected replies
- [ ] Tests against a recorded or mock server (see the Zerodha adapter's `wiremock` tests)
