use apex_model::{ClientOrderId, TradeId, VenueOrderId};
use std::collections::HashSet;

#[test]
fn generated_client_ids_fit_the_strictest_venue_tag_and_do_not_repeat() {
    let mut seen = HashSet::new();
    for _ in 0..20_000 {
        let id = ClientOrderId::generate();
        let text = id.as_str();
        assert_eq!(text.len(), 20, "{text}");
        assert!(text.starts_with("ax"), "{text}");
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{text}"
        );
        assert_eq!(text.parse::<ClientOrderId>().unwrap(), id);
        assert!(seen.insert(id));
    }
    // Every position after the prefix really varies.
    for position in 2..20 {
        let distinct: HashSet<u8> = seen
            .iter()
            .map(|id| id.as_str().as_bytes()[position])
            .collect();
        assert_eq!(distinct.len(), 32, "position {position}");
    }
}

#[test]
fn client_ids_that_a_venue_could_mangle_are_refused() {
    for bad in [
        "",
        "abcdefghijklmnopqrstu",
        "a-b",
        "a b",
        "a_b",
        "é",
        "abc\n",
    ] {
        assert!(bad.parse::<ClientOrderId>().is_err(), "{bad:?}");
        let json = serde_json::to_string(bad).unwrap();
        assert!(
            serde_json::from_str::<ClientOrderId>(&json).is_err(),
            "{bad:?}"
        );
    }
    assert!("APEXmanual1234".parse::<ClientOrderId>().is_ok());
}

#[test]
fn venue_ids_are_non_empty_printable_strings() {
    assert_eq!(
        VenueOrderId::new("240101000000001").unwrap().as_str(),
        "240101000000001"
    );
    assert_eq!(TradeId::new("T/1-a").unwrap().to_string(), "T/1-a");
    for bad in [String::new(), "a\nb".to_string(), "x".repeat(129)] {
        assert!(VenueOrderId::new(bad.clone()).is_err(), "{bad:?}");
        assert!(TradeId::new(bad).is_err());
    }
    assert!(serde_json::from_str::<TradeId>("\"\"").is_err());
    assert_eq!(
        serde_json::to_string(&TradeId::new("9").unwrap()).unwrap(),
        "\"9\""
    );
}
