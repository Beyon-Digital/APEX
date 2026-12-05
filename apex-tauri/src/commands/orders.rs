use crate::dto::{
    AccountBalanceDto, ClosePositionRequestDto, ClosePreviewDto, NewOrderRequestDto, OrderDto,
    OrderPreviewDto, PositionDto,
};
use crate::state::{AppState, LiveAuth};
use crate::validation;
use apex_core::domain::models::*;
use tauri::State;

/// Validate a UI order request and convert it to the domain type.
fn parse_order(request: &NewOrderRequestDto) -> Result<NewOrderRequest, String> {
    validation::validate_symbol(&request.symbol)?;
    validation::validate_quantity(request.quantity)?;
    validation::validate_price(request.price)?;
    validation::validate_price(request.stop_price)?;
    validation::validate_broker_id(&request.broker_id)?;
    if let Some(ref tag) = request.tag {
        validation::validate_string_length(tag, "tag")?;
    }
    if let Some(ref product) = request.product {
        validation::validate_string_length(product, "product")?;
    }

    let side = match request.side.to_lowercase().as_str() {
        "buy" => OrderSide::Buy,
        "sell" => OrderSide::Sell,
        _ => return Err(format!("Invalid side: {}", request.side)),
    };

    let order_type = match request.order_type.to_lowercase().as_str() {
        "market" => OrderType::Market,
        "limit" => OrderType::Limit,
        "stop" => OrderType::Stop,
        "stoplimit" | "stop_limit" => OrderType::StopLimit,
        "trailingstop" | "trailing_stop" => OrderType::TrailingStop,
        _ => return Err(format!("Invalid order type: {}", request.order_type)),
    };

    Ok(NewOrderRequest {
        symbol: Symbol(request.symbol.clone()),
        side,
        order_type,
        quantity: request.quantity,
        price: request.price,
        stop_price: request.stop_price,
        tag: request.tag.clone(),
        broker_params: request.product.clone().map(|product| BrokerOrderParams {
            product: Some(product.to_uppercase()),
            ..Default::default()
        }),
    })
}

/// Validate a UI close request and convert it to the domain type.
fn parse_close(request: &ClosePositionRequestDto) -> Result<PositionClose, String> {
    validation::validate_symbol(&request.symbol)?;
    validation::validate_quantity(request.quantity)?;
    validation::validate_broker_id(&request.broker_id)?;
    let named = |value: &Option<String>, field: &str| -> Result<Option<String>, String> {
        let Some(value) = value else {
            return Ok(None);
        };
        validation::validate_string_length(value, field)?;
        let value = value.trim().to_uppercase();
        Ok((!value.is_empty()).then_some(value))
    };
    let side = match request.side.to_lowercase().as_str() {
        "buy" => OrderSide::Buy,
        "sell" => OrderSide::Sell,
        _ => return Err(format!("Invalid side: {}", request.side)),
    };
    Ok(PositionClose {
        symbol: Symbol(request.symbol.clone()),
        exchange: named(&request.exchange, "exchange")?,
        product: named(&request.product, "product")?,
        side,
        quantity: request.quantity,
    })
}

/// What closing all or part of a position would do, against the broker's books as they are now.
/// For live brokers it issues the confirmation id that `close_position` requires.
#[tauri::command]
pub async fn preview_close_position(
    request: ClosePositionRequestDto,
    state: State<'_, AppState>,
) -> Result<ClosePreviewDto, String> {
    let close = parse_close(&request)?;
    state.preview_close(&close, &request.broker_id).await
}

/// Close all or part of a position with a market order that can only reduce it. Live closes need
/// `confirmation_id` from `preview_close_position`.
#[tauri::command]
pub async fn close_position(
    request: ClosePositionRequestDto,
    confirmation_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let close = parse_close(&request)?;
    // A paper market order fills against the latest quote.
    if request.broker_id == "paper" {
        state.ensure_quote(&close.symbol.0).await?;
    }
    state
        .guarded_close(close, &request.broker_id, confirmation_id.as_deref())
        .await
        .map(|id| id.0)
}

/// Place a new order. Live orders need `confirmation_id` from `preview_order`.
#[tauri::command]
pub async fn place_order(
    request: NewOrderRequestDto,
    confirmation_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let new_order = parse_order(&request)?;

    if request.broker_id == "paper" && new_order.order_type != OrderType::Market {
        state
            .aggregator
            .start(&[new_order.symbol.clone()])
            .await
            .map_err(|e| format!("Could not subscribe to market data for paper order: {e}"))?;
    }

    // Stated explicitly: a user-typed tag such as "copilot" must not pass for another origin.
    state
        .guarded_submit_with(
            new_order,
            &request.broker_id,
            LiveAuth::Manual(confirmation_id.as_deref()),
            Some(crate::order_audit::manual_source()),
        )
        .await
        .map(|id| id.0)
}

/// Describe what an order would do and, for live brokers, issue the
/// confirmation id that `place_order` requires.
#[tauri::command]
pub async fn preview_order(
    request: NewOrderRequestDto,
    state: State<'_, AppState>,
) -> Result<OrderPreviewDto, String> {
    let order = parse_order(&request)?;
    if let Some(reason) = crate::broker_runtime::live_block_reason(&request.broker_id) {
        return Err(reason.to_string());
    }
    let live = request.broker_id != "paper";
    let (estimated_value, warnings) = state.preview_checks(&request.broker_id, &order);

    let (confirmation_id, expires_in_secs) = if live && AppState::confirmable(&warnings) {
        let (id, ttl) = state
            .live_guard
            .issue_confirmation(&request.broker_id, &order);
        (Some(id), ttl)
    } else {
        (None, 0)
    };

    Ok(OrderPreviewDto {
        broker_id: request.broker_id,
        live,
        estimated_value,
        confirmation_id,
        expires_in_secs,
        warnings,
    })
}

/// Cancel an order.
#[tauri::command]
pub async fn cancel_order(
    order_id: String,
    broker_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    validation::validate_string_length(&order_id, "order_id")?;
    validation::validate_broker_id(&broker_id)?;

    let ctx =
        crate::order_audit::AuditContext::new("user", Some(crate::order_audit::manual_source()));
    state
        .otm
        .cancel_order_with(&OrderId(order_id), &broker_id, ctx)
        .await
        .map_err(|e| e.to_string())
}

/// Modify an existing order.
#[tauri::command]
pub async fn modify_order(
    order_id: String,
    new_quantity: Option<f64>,
    new_price: Option<f64>,
    broker_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    validation::validate_string_length(&order_id, "order_id")?;
    validation::validate_broker_id(&broker_id)?;
    if let Some(q) = new_quantity {
        validation::validate_quantity(q)?;
    }
    validation::validate_price(new_price)?;

    let params = ModifyParams {
        quantity: new_quantity,
        price: new_price,
        stop_price: None,
    };

    state
        .guarded_modify_with(
            &OrderId(order_id),
            &broker_id,
            &params,
            Some(crate::order_audit::manual_source()),
        )
        .await
        .map_err(|e| format!("Failed to modify order: {}", e))
}

/// Get all positions.
#[tauri::command]
pub async fn get_positions(state: State<'_, AppState>) -> Result<Vec<PositionDto>, String> {
    Ok(state
        .otm
        .get_positions()
        .iter()
        .map(PositionDto::from)
        .collect())
}

/// Long-term holdings reported by a broker (empty for brokers without them).
#[tauri::command]
pub async fn get_holdings(
    broker_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<PositionDto>, String> {
    validation::validate_broker_id(&broker_id)?;
    state
        .otm
        .get_holdings(&broker_id)
        .await
        .map(|holdings| holdings.iter().map(PositionDto::from).collect())
        .map_err(|e| e.to_string())
}

/// Get all open orders.
#[tauri::command]
pub async fn get_open_orders(state: State<'_, AppState>) -> Result<Vec<OrderDto>, String> {
    Ok(state.otm.open_orders().iter().map(OrderDto::from).collect())
}

/// Get order history (all statuses, newest first) — backs the order blotter.
/// Falls back to the in-memory open-order map when storage has no rows yet,
/// so a fresh session still shows resting orders.
#[tauri::command]
pub async fn get_orders(
    symbol: Option<String>,
    limit: Option<usize>,
    state: State<'_, AppState>,
) -> Result<Vec<OrderDto>, String> {
    if let Some(ref s) = symbol {
        validation::validate_symbol(s)?;
    }

    let mut orders = state
        .storage
        .query_orders(OrderQuery {
            symbol: symbol.clone().map(Symbol),
            status: None,
            broker_id: None,
            from: None,
            to: None,
            limit: Some(limit.unwrap_or(200).min(1000)),
        })
        .await
        .map_err(|e| format!("Failed to query orders: {}", e))?;

    // Prefer the newer in-memory lifecycle while the journal catches up.
    for open in state.otm.open_orders() {
        if let Some(existing) = orders
            .iter_mut()
            .find(|o| o.id == open.id && o.broker_id == open.broker_id)
        {
            if open.updated_at >= existing.updated_at {
                *existing = open;
            }
        } else {
            if symbol.as_ref().map(|s| open.symbol.0 == *s).unwrap_or(true) {
                orders.push(open);
            }
        }
    }
    orders.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    orders.truncate(limit.unwrap_or(200).min(1000));

    Ok(orders.iter().map(OrderDto::from).collect())
}

/// Get account balance for a broker.
#[tauri::command]
pub async fn get_account_balance(
    broker_id: String,
    state: State<'_, AppState>,
) -> Result<AccountBalanceDto, String> {
    validation::validate_broker_id(&broker_id)?;

    let balance = state
        .otm
        .get_account_balance(&broker_id)
        .await
        .map_err(|e| format!("Failed to get account balance: {}", e))?;

    Ok(AccountBalanceDto::from(&balance))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> ClosePositionRequestDto {
        ClosePositionRequestDto {
            broker_id: "zerodha".into(),
            symbol: "INFY.NS".into(),
            exchange: Some("nse".into()),
            product: Some("mis".into()),
            side: "Sell".into(),
            quantity: 3.0,
        }
    }

    #[test]
    fn a_close_request_names_the_position_exactly() {
        let close = parse_close(&request()).unwrap();
        assert_eq!(close.symbol.0, "INFY.NS");
        assert_eq!(close.exchange.as_deref(), Some("NSE"));
        assert_eq!(close.product.as_deref(), Some("MIS"));
        assert_eq!((close.side, close.quantity), (OrderSide::Sell, 3.0));

        let mut plain = request();
        plain.broker_id = "paper".into();
        plain.exchange = None;
        plain.product = Some("  ".into());
        let close = parse_close(&plain).unwrap();
        assert_eq!((close.exchange, close.product), (None, None));
    }

    #[test]
    fn a_close_request_that_makes_no_sense_is_refused() {
        let changes: [fn(&mut ClosePositionRequestDto); 6] = [
            |r| r.side = "close".into(),
            |r| r.quantity = 0.0,
            |r| r.quantity = f64::NAN,
            |r| r.symbol = "".into(),
            |r| r.broker_id = "nobody".into(),
            |r| r.product = Some("x".repeat(300)),
        ];
        for change in changes {
            let mut wrong = request();
            change(&mut wrong);
            assert!(parse_close(&wrong).is_err(), "{wrong:?}");
        }
    }
}
