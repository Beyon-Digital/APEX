use apex_model::{Notional, ParseFixedError, Px, Qty, Rounding};

fn px(s: &str) -> Px {
    s.parse().unwrap()
}

fn qty(s: &str) -> Qty {
    s.parse().unwrap()
}

fn money(s: &str) -> Notional {
    s.parse().unwrap()
}

#[test]
fn parses_and_formats_exactly() {
    for (input, canonical) in [
        ("0", "0"),
        ("-0", "0"),
        ("1.50", "1.5"),
        ("007.10", "7.1"),
        ("-12.000", "-12"),
        ("0.00000001", "0.00000001"),
        ("21000000.00000001", "21000000.00000001"),
        ("-0.000000000001", "-0.000000000001"),
        // Extra places are fine while they carry nothing.
        ("1.00000000000000000000", "1"),
    ] {
        assert_eq!(qty(input).to_string(), canonical, "{input}");
        assert_eq!(qty(canonical), qty(input), "{input}");
    }
}

#[test]
fn refuses_what_it_cannot_hold_exactly() {
    use ParseFixedError::*;
    for (input, error) in [
        ("", Empty),
        ("-", InvalidFormat),
        (".5", InvalidFormat),
        ("5.", InvalidFormat),
        ("+1", InvalidFormat),
        ("--1", InvalidFormat),
        ("1e5", InvalidFormat),
        (" 1", InvalidFormat),
        ("1_000", InvalidFormat),
        ("1,5", InvalidFormat),
        ("1.2.3", InvalidFormat),
        ("NaN", InvalidFormat),
        ("inf", InvalidFormat),
        ("١", InvalidFormat),
        ("0.0000000000001", TooPrecise),
        ("1000000000000000000000000000", Overflow),
        ("99999999999999999999999999999999999999999", Overflow),
    ] {
        assert_eq!(input.parse::<Px>(), Err(error), "{input:?}");
    }
}

#[test]
fn every_value_round_trips_through_text() {
    let mut x: u128 = 0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835;
    let mut values = vec![0, 1, -1, i128::MAX, i128::MIN, 1_000_000_000_000];
    for i in 0..20_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        // Mix magnitudes, so both tiny and huge values are covered.
        values.push((x as i128) >> (i % 127));
    }
    for raw in values {
        let value = Px::from_raw(raw);
        assert_eq!(value.to_string().parse::<Px>(), Ok(value), "{raw}");
    }
}

#[test]
fn decimal_sums_are_exact() {
    assert_eq!(px("0.1").checked_add(px("0.2")), Some(px("0.3")));
    assert_eq!(px("0.3").checked_sub(px("0.1")), Some(px("0.2")));
    let mut total = Qty::ZERO;
    for _ in 0..100_000 {
        total = total.checked_add(qty("0.00000001")).unwrap();
    }
    assert_eq!(total, qty("0.001"));
}

#[test]
fn arithmetic_reports_overflow_instead_of_wrapping() {
    let max = Qty::from_raw(i128::MAX);
    assert_eq!(max.checked_add(Qty::from_raw(1)), None);
    assert_eq!(Qty::from_raw(i128::MIN).checked_sub(Qty::from_raw(1)), None);
    assert_eq!(Qty::from_raw(i128::MIN).checked_neg(), None);
    assert_eq!(Qty::from_raw(i128::MIN).checked_abs(), None);
    assert_eq!(max.checked_mul_int(2), None);
    assert_eq!(qty("2.5").checked_mul_int(-4), Some(qty("-10")));
    assert_eq!(qty("2.5").checked_neg(), Some(qty("-2.5")));
    assert_eq!(Qty::from_int(i64::MIN).to_string(), i64::MIN.to_string());
}

#[test]
fn price_times_quantity_is_exact_even_past_the_naive_i128_product() {
    assert_eq!(
        px("123.45").checked_notional(qty("0.00000001"), Rounding::TowardZero),
        Some(money("0.0000012345"))
    );
    // In raw units this product is 1e41, far beyond i128, though the result fits easily.
    assert_eq!(
        px("1000000").checked_notional(qty("100000000000"), Rounding::TowardZero),
        Some(money("100000000000000000"))
    );
    assert_eq!(
        px("-37.63").checked_notional(qty("1000"), Rounding::TowardZero),
        Some(money("-37630"))
    );
    assert_eq!(
        Px::from_raw(i128::MAX).checked_notional(qty("2"), Rounding::TowardZero),
        None
    );
}

#[test]
fn rounding_is_what_the_caller_asked_for() {
    use Rounding::*;
    let tiny = |s: &str, mode| px("0.000000000001").checked_notional(qty(s), mode);
    assert_eq!(tiny("0.5", TowardZero), Some(money("0")));
    assert_eq!(tiny("0.5", AwayFromZero), Some(money("0.000000000001")));
    assert_eq!(tiny("0.5", HalfEven), Some(money("0")));
    assert_eq!(tiny("1.5", HalfEven), Some(money("0.000000000002")));
    assert_eq!(
        tiny("0.500000000001", HalfEven),
        Some(money("0.000000000001"))
    );
    assert_eq!(tiny("-0.5", AwayFromZero), Some(money("-0.000000000001")));
    assert_eq!(tiny("-1.5", HalfEven), Some(money("-0.000000000002")));
    assert_eq!(tiny("-1.5", TowardZero), Some(money("-0.000000000001")));
}

#[test]
fn an_average_price_comes_back_from_notional_and_quantity() {
    use Rounding::*;
    assert_eq!(
        money("10").checked_div_qty(qty("3"), TowardZero),
        Some(px("3.333333333333"))
    );
    assert_eq!(
        money("10").checked_div_qty(qty("3"), AwayFromZero),
        Some(px("3.333333333334"))
    );
    assert_eq!(
        money("-10").checked_div_qty(qty("3"), HalfEven),
        Some(px("-3.333333333333"))
    );
    // A divisor wider than 64 bits.
    assert_eq!(
        money("100000000000000").checked_div_qty(qty("100000000"), TowardZero),
        Some(px("1000000"))
    );
    assert_eq!(money("1").checked_div_qty(Qty::ZERO, TowardZero), None);
}

#[test]
fn wide_multiply_and_divide_agree_with_plain_arithmetic_where_it_fits() {
    const SCALE: i128 = 1_000_000_000_000;
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..20_000 {
        let a = (next() >> 2) as i128 - (1 << 61);
        let b = (next() >> 2) as i128 - (1 << 61);
        let got = Px::from_raw(a)
            .checked_notional(Qty::from_raw(b), Rounding::TowardZero)
            .unwrap();
        assert_eq!(got.raw(), a * b / SCALE, "{a} * {b}");
        if b != 0 {
            let n = a >> 24;
            let got = Notional::from_raw(n)
                .checked_div_qty(Qty::from_raw(b), Rounding::TowardZero)
                .unwrap();
            assert_eq!(got.raw(), n * SCALE / b, "{n} / {b}");
        }
    }
}

#[test]
fn an_amount_is_shared_out_in_proportion() {
    let share = |amount: &str, part: &str, whole: &str| {
        money(amount).checked_pro_rata(qty(part), qty(whole), Rounding::HalfEven)
    };
    assert_eq!(share("100", "1", "3"), Some(money("33.333333333333")));
    // The whole is always exactly the amount.
    assert_eq!(share("100", "7", "7"), Some(money("100")));
    assert_eq!(share("-90", "2", "3"), Some(money("-60")));
    assert_eq!(share("100", "1", "0"), None);
    // The intermediate does not overflow where the answer fits.
    let huge = Notional::from_raw(i128::MAX / 2);
    assert_eq!(
        huge.checked_pro_rata(qty("1000000"), qty("2000000"), Rounding::TowardZero),
        Some(Notional::from_raw(i128::MAX / 4))
    );
}

#[test]
fn tick_and_lot_multiples() {
    assert!(px("100.05").is_multiple_of(px("0.05")));
    assert!(!px("100.07").is_multiple_of(px("0.05")));
    assert!(qty("-150").is_multiple_of(qty("75")));
    assert!(!qty("1").is_multiple_of(Qty::ZERO));
}

#[test]
fn serde_uses_exact_strings_and_refuses_floats() {
    assert_eq!(
        serde_json::to_string(&qty("0.00000001")).unwrap(),
        "\"0.00000001\""
    );
    assert_eq!(serde_json::from_str::<Qty>("\"2.50\"").unwrap(), qty("2.5"));
    assert!(serde_json::from_str::<Qty>("2.5").is_err());
    assert!(serde_json::from_str::<Qty>("3").is_err());
    assert!(serde_json::from_str::<Qty>("\"abc\"").is_err());
}

#[test]
fn display_honours_width_and_never_truncates() {
    assert_eq!(format!("[{:>6}]", px("-1.5")), "[  -1.5]");
    assert_eq!(format!("{:.1}", px("12.345")), "12.345");
    assert_eq!(format!("{:?}", px("1.5")), "Px(1.5)");
}
