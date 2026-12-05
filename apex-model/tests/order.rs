use apex_model::{
    ClientOrderId, OrderEvent, OrderLifecycle, OrderState, Px, Qty, Rounding, TradeId,
    TransitionError, VenueOrderId,
};
use OrderState::*;

fn q(s: &str) -> Qty {
    s.parse().unwrap()
}

fn p(s: &str) -> Px {
    s.parse().unwrap()
}

fn ack(id: &str) -> OrderEvent {
    OrderEvent::Ack {
        venue_order_id: VenueOrderId::new(id).unwrap(),
    }
}

fn fill(trade: &str, quantity: &str, price: &str) -> OrderEvent {
    OrderEvent::Fill {
        trade_id: TradeId::new(trade).unwrap(),
        quantity: q(quantity),
        price: p(price),
    }
}

fn unknown() -> OrderEvent {
    OrderEvent::OutcomeUnknown {
        reason: "timed out".into(),
    }
}

fn rejected() -> OrderEvent {
    OrderEvent::Rejected {
        reason: "refused".into(),
    }
}

fn cancel_rejected() -> OrderEvent {
    OrderEvent::CancelRejected {
        reason: "too late".into(),
    }
}

fn order_after(events: &[OrderEvent]) -> OrderLifecycle {
    let mut order = OrderLifecycle::new(ClientOrderId::generate(), q("10")).unwrap();
    for event in events {
        order.apply(event).unwrap();
    }
    order
}

/// An order brought into `state` the ordinary way.
fn in_state(state: OrderState) -> OrderLifecycle {
    use OrderEvent::{Cancelled as C, Expired as E, RequestCancel, Submit};
    let events = match state {
        Created => vec![],
        Submitting => vec![Submit],
        Unknown => vec![Submit, unknown()],
        Open => vec![Submit, ack("v1")],
        PartiallyFilled => vec![Submit, ack("v1"), fill("t1", "4", "100")],
        PendingCancel => vec![Submit, ack("v1"), RequestCancel],
        Filled => vec![Submit, ack("v1"), fill("t1", "10", "100")],
        Cancelled => vec![Submit, ack("v1"), C],
        Rejected => vec![Submit, rejected()],
        Expired => vec![Submit, ack("v1"), E],
    };
    let order = order_after(&events);
    assert_eq!(order.state(), state);
    order
}

const STATES: [OrderState; 10] = [
    Created,
    Submitting,
    Unknown,
    Open,
    PartiallyFilled,
    PendingCancel,
    Filled,
    Cancelled,
    Rejected,
    Expired,
];

#[test]
fn only_the_listed_transitions_are_legal() {
    let events: [(&str, OrderEvent); 10] = [
        ("submit", OrderEvent::Submit),
        ("ack", ack("v1")),
        ("unknown", unknown()),
        ("fill", fill("new", "1", "100")),
        ("request_cancel", OrderEvent::RequestCancel),
        ("cancel_rejected", cancel_rejected()),
        ("amended", OrderEvent::Amended { quantity: q("20") }),
        ("cancelled", OrderEvent::Cancelled),
        ("rejected", rejected()),
        ("expired", OrderEvent::Expired),
    ];
    let legal: &[(OrderState, &str, OrderState)] = &[
        (Created, "submit", Submitting),
        (Created, "cancelled", Cancelled),
        (Created, "rejected", Rejected),
        (Submitting, "ack", Open),
        (Submitting, "unknown", Unknown),
        (Submitting, "fill", PartiallyFilled),
        (Submitting, "cancelled", Cancelled),
        (Submitting, "rejected", Rejected),
        (Submitting, "expired", Expired),
        (Unknown, "ack", Open),
        (Unknown, "fill", PartiallyFilled),
        (Unknown, "cancelled", Cancelled),
        (Unknown, "rejected", Rejected),
        (Unknown, "expired", Expired),
        (Open, "fill", PartiallyFilled),
        (Open, "request_cancel", PendingCancel),
        (Open, "amended", Open),
        (Open, "cancelled", Cancelled),
        (Open, "rejected", Rejected),
        (Open, "expired", Expired),
        (PartiallyFilled, "fill", PartiallyFilled),
        (PartiallyFilled, "request_cancel", PendingCancel),
        (PartiallyFilled, "amended", PartiallyFilled),
        (PartiallyFilled, "cancelled", Cancelled),
        (PartiallyFilled, "expired", Expired),
        (PendingCancel, "fill", PendingCancel),
        (PendingCancel, "cancel_rejected", Open),
        (PendingCancel, "cancelled", Cancelled),
        (PendingCancel, "rejected", Rejected),
        (PendingCancel, "expired", Expired),
        // A fill the venue reports after it confirmed the cancel or expiry is still money moved.
        (Cancelled, "fill", Cancelled),
        (Expired, "fill", Expired),
    ];
    for state in STATES {
        for (name, event) in &events {
            let mut order = in_state(state);
            let before = order.clone();
            let expected = legal
                .iter()
                .find(|(from, n, _)| *from == state && n == name)
                .map(|(_, _, to)| *to);
            let result = order.apply(event);
            match expected {
                Some(to) => {
                    assert_eq!(result, Ok(to), "{state:?} + {name}");
                    assert_eq!(order.state(), to, "{state:?} + {name}");
                }
                None => {
                    assert!(
                        result.is_err(),
                        "{state:?} + {name} must be refused: {result:?}"
                    );
                    assert_eq!(order, before, "{state:?} + {name} changed the order");
                }
            }
        }
    }
}

#[test]
fn an_unknown_order_is_never_sent_again() {
    let mut order = in_state(Unknown);
    assert!(matches!(
        order.apply(&OrderEvent::Submit),
        Err(TransitionError::Illegal {
            state: Unknown,
            event: "submit"
        })
    ));
    assert!(order.may_be_working());
}

#[test]
fn fills_accumulate_and_give_an_average_price() {
    let mut order = in_state(Open);
    assert_eq!(order.average_fill_price(Rounding::HalfEven), None);
    order.apply(&fill("a", "4", "100")).unwrap();
    assert_eq!(order.remaining(), q("6"));
    assert_eq!(order.apply(&fill("b", "6", "110")), Ok(Filled));
    assert_eq!(order.filled(), q("10"));
    assert_eq!(order.remaining(), Qty::ZERO);
    assert_eq!(order.average_fill_price(Rounding::HalfEven), Some(p("106")));
}

#[test]
fn a_repeated_or_impossible_fill_changes_nothing() {
    let mut order = in_state(PartiallyFilled);
    let before = order.clone();
    assert_eq!(
        order.apply(&fill("t1", "4", "100")),
        Err(TransitionError::DuplicateTrade(TradeId::new("t1").unwrap()))
    );
    assert!(matches!(
        order.apply(&fill("t2", "6.00000001", "100")),
        Err(TransitionError::Overfill { .. })
    ));
    for quantity in ["0", "-1"] {
        assert_eq!(
            order.apply(&fill("t3", quantity, "100")),
            Err(TransitionError::NonPositiveQuantity)
        );
    }
    assert_eq!(
        order.apply(&fill("t4", "6", "100000000000000000000000000")),
        Err(TransitionError::Overflow)
    );
    assert_eq!(order, before);
}

#[test]
fn a_fill_before_the_acknowledgement_is_kept_and_the_late_ack_names_the_order() {
    let mut order = order_after(&[OrderEvent::Submit, fill("a", "3", "5")]);
    assert_eq!(order.state(), PartiallyFilled);
    assert_eq!(order.venue_order_id(), None);
    assert_eq!(order.apply(&ack("v9")), Ok(PartiallyFilled));
    assert_eq!(
        order.venue_order_id(),
        Some(&VenueOrderId::new("v9").unwrap())
    );
    assert_eq!(order.apply(&ack("v9")), Err(TransitionError::DuplicateAck));
    assert!(matches!(
        order.apply(&ack("other")),
        Err(TransitionError::VenueIdMismatch { .. })
    ));
}

#[test]
fn a_late_ack_is_accepted_on_any_submitted_order_that_still_lacks_a_venue_id() {
    use OrderEvent::{Cancelled as C, Expired as E, RequestCancel, Submit};
    for (events, state) in [
        (vec![Submit, fill("a", "10", "1")], Filled),
        (vec![Submit, C], Cancelled),
        (vec![Submit, E], Expired),
        (
            vec![Submit, fill("a", "1", "1"), RequestCancel],
            PendingCancel,
        ),
    ] {
        let mut order = order_after(&events);
        assert_eq!(order.apply(&ack("v")), Ok(state));
    }
}

#[test]
fn an_order_that_was_never_sent_cannot_be_acknowledged_or_filled() {
    let mut order = order_after(&[OrderEvent::Cancelled]);
    assert!(order.apply(&ack("v")).is_err());
    assert!(order.apply(&fill("a", "1", "1")).is_err());
    assert!(!order.may_be_working());
}

#[test]
fn fills_while_a_cancel_is_pending_keep_it_pending_until_complete() {
    let mut order = in_state(PendingCancel);
    assert_eq!(order.apply(&fill("a", "2", "1")), Ok(PendingCancel));
    assert_eq!(
        order.apply(&rejected()),
        Err(TransitionError::RejectedAfterFill)
    );
    assert_eq!(order.apply(&cancel_rejected()), Ok(PartiallyFilled));
    assert_eq!(order.apply(&OrderEvent::RequestCancel), Ok(PendingCancel));
    assert_eq!(order.apply(&fill("b", "8", "1")), Ok(Filled));
}

#[test]
fn late_fills_can_complete_a_cancelled_order() {
    let mut order = in_state(Cancelled);
    assert_eq!(order.apply(&fill("a", "4", "1")), Ok(Cancelled));
    assert_eq!(order.filled(), q("4"));
    assert_eq!(order.apply(&fill("b", "6", "1")), Ok(Filled));
}

#[test]
fn an_amendment_cannot_go_at_or_below_what_has_filled() {
    let mut order = in_state(PartiallyFilled);
    for quantity in ["4", "3"] {
        assert_eq!(
            order.apply(&OrderEvent::Amended {
                quantity: q(quantity)
            }),
            Err(TransitionError::AmendBelowFilled)
        );
    }
    assert_eq!(
        order.apply(&OrderEvent::Amended { quantity: q("5") }),
        Ok(PartiallyFilled)
    );
    assert_eq!(order.apply(&fill("z", "1", "1")), Ok(Filled));
}

#[test]
fn an_order_needs_a_positive_quantity() {
    for quantity in ["0", "-5"] {
        assert_eq!(
            OrderLifecycle::new(ClientOrderId::generate(), q(quantity)),
            Err(TransitionError::NonPositiveQuantity)
        );
    }
}

#[test]
fn which_states_may_still_be_working_at_the_venue() {
    for state in STATES {
        let working = matches!(
            state,
            Submitting | Unknown | Open | PartiallyFilled | PendingCancel
        );
        assert_eq!(in_state(state).may_be_working(), working, "{state:?}");
        let terminal = matches!(state, Filled | Cancelled | Rejected | Expired);
        assert_eq!(state.is_terminal(), terminal, "{state:?}");
    }
}

#[test]
fn replaying_serialized_events_rebuilds_the_same_order() {
    let events = vec![
        OrderEvent::Submit,
        unknown(),
        ack("v1"),
        fill("a", "0.00000001", "63000.5"),
        OrderEvent::RequestCancel,
        cancel_rejected(),
        OrderEvent::Amended { quantity: q("2") },
        OrderEvent::Expired,
    ];
    let id = ClientOrderId::generate();
    let mut live = OrderLifecycle::new(id.clone(), q("10")).unwrap();
    let mut replayed = OrderLifecycle::new(id, q("10")).unwrap();
    for event in &events {
        live.apply(event).unwrap();
        let text = serde_json::to_string(event).unwrap();
        replayed
            .apply(&serde_json::from_str(&text).unwrap())
            .unwrap();
    }
    assert_eq!(live, replayed);
    assert_eq!(
        serde_json::to_value(&events[3]).unwrap(),
        serde_json::json!({"type": "fill", "trade_id": "a", "quantity": "0.00000001", "price": "63000.5"})
    );
}
