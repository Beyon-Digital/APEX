//! The backtest on the simulator, with scripted signals in place of Python. All prices are made up.

use super::*;
use apex_core::application::backtest_engine::{BacktestConfig, BacktestEngine, BacktestSignal};
use chrono::{TimeDelta, TimeZone, Utc};
use std::collections::HashMap;

/// 09:15 in India on `days` calendar days after Monday 1 January 2024.
fn nse_open(days: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2024, 1, 1, 3, 45, 0).unwrap() + TimeDelta::days(days)
}

fn candle(time: DateTime<Utc>, [open, high, low, close]: [f64; 4]) -> OHLCV {
    OHLCV {
        time,
        symbol: Symbol("TEST.NS".into()),
        timeframe: Timeframe::D1,
        open,
        high,
        low,
        close,
        volume: 1_000,
    }
}

/// Monday to Friday: a jump on Tuesday, a gap up on Wednesday, a gap down on Friday.
fn week() -> Vec<OHLCV> {
    [
        [100.0, 100.0, 100.0, 100.0],
        [100.0, 121.0, 100.0, 120.0],
        [125.0, 127.0, 124.0, 126.0],
        [128.0, 128.0, 120.0, 121.0],
        [110.0, 111.0, 109.0, 110.0],
    ]
    .into_iter()
    .enumerate()
    .map(|(day, ohlc)| candle(nse_open(day as i64), ohlc))
    .collect()
}

fn settings(symbol: &str, timeframe: Timeframe) -> SimSettings {
    SimSettings {
        symbol: symbol.into(),
        timeframe,
        currency: "INR",
        initial_capital: 100_000.0,
        commission_bps: 0.0,
        slippage_bps: 0.0,
        quantity: 10.0,
        allow_short: false,
        strategy_name: "test.py".into(),
    }
}

fn daily() -> SimSettings {
    settings("TEST.NS", Timeframe::D1)
}

/// Signals by the number of the bar, from 0.
fn script(steps: &[(usize, Direction)]) -> impl FnMut(&OHLCV) -> Result<Option<Direction>, String> {
    let steps: HashMap<usize, Direction> = steps.iter().copied().collect();
    let mut seen = 0;
    move |_| {
        seen += 1;
        Ok(steps.get(&(seen - 1)).copied())
    }
}

fn run_script(settings: &SimSettings, bars: &[OHLCV], steps: &[(usize, Direction)]) -> SimBacktest {
    run(settings, bars, script(steps)).unwrap()
}

fn closed(result: &SimBacktest) -> Vec<&BacktestTrade> {
    result
        .trades
        .iter()
        .filter(|trade| trade.exit_time.is_some())
        .collect()
}

fn close_to(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{actual} is not {expected}"
    );
}

fn warned<'a>(result: &'a SimBacktest, needle: &str) -> Option<&'a String> {
    result
        .simulation
        .warnings
        .iter()
        .find(|warning| warning.contains(needle))
}

fn assumption<'a>(result: &'a SimBacktest, id: &str) -> &'a str {
    &result
        .simulation
        .assumptions
        .iter()
        .find(|a| a.id == id)
        .unwrap_or_else(|| panic!("no assumption {id}"))
        .text
}

const LONG_TUESDAY_FLAT_THURSDAY: &[(usize, Direction)] =
    &[(1, Direction::Long), (3, Direction::Flat)];

#[test]
fn a_signal_fills_at_the_next_bars_open_never_at_its_own_close() {
    let bars = week();
    let result = run_script(&daily(), &bars, LONG_TUESDAY_FLAT_THURSDAY);
    let trades = closed(&result);
    assert_eq!(trades.len(), 1);
    close_to(trades[0].entry_price, 125.0);
    assert_eq!(trades[0].entry_time, bars[2].time);
    close_to(trades[0].exit_price.unwrap(), 110.0);
    assert_eq!(trades[0].exit_time, Some(bars[4].time));
    close_to(trades[0].pnl, -150.0);
    close_to(result.metrics.final_equity, 99_850.0);
    assert_eq!(trades[0].side, OrderSide::Sell, "the side of the exit");
}

/// The difference an owner sees: the old engine traded at the very close the strategy decided on.
#[test]
fn the_old_engine_filled_at_the_signal_close_and_the_new_one_does_not() {
    let bars = week();
    let mut old = BacktestEngine::new(BacktestConfig {
        initial_capital: 100_000.0,
        commission_bps: 0.0,
        slippage_bps: 0.0,
        ..BacktestConfig::default()
    });
    let signals: HashMap<_, _> = [(bars[1].time, true), (bars[3].time, false)].into();
    let data = HashMap::from([("TEST.NS".to_string(), bars.clone())]);
    let old = old
        .run(&data, move |symbol, bar, _, _| {
            signals.get(&bar.time).map(|buy| {
                let symbol = Symbol(symbol.to_string());
                if *buy {
                    BacktestSignal::Buy {
                        symbol,
                        quantity: 10.0,
                    }
                } else {
                    BacktestSignal::Close { symbol }
                }
            })
        })
        .unwrap();
    let old_exit = old.trades.iter().find(|t| t.exit_time.is_some()).unwrap();
    close_to(old_exit.entry_price, bars[1].close);
    close_to(old_exit.exit_price.unwrap(), bars[3].close);
    close_to(old.metrics.total_return, 10.0);

    let new = run_script(&daily(), &bars, LONG_TUESDAY_FLAT_THURSDAY);
    close_to(closed(&new)[0].entry_price, bars[2].open);
    close_to(new.metrics.total_return, -150.0);
}

#[test]
fn the_strategy_is_given_each_delivered_bar_once_in_order_and_what_follows_changes_nothing() {
    let bars = week();
    let decide = |bar: &OHLCV| {
        Ok(Some(if bar.close > bar.open {
            Direction::Long
        } else {
            Direction::Flat
        }))
    };
    let mut seen = Vec::new();
    let full = run(&daily(), &bars, |bar| {
        seen.push(bar.time);
        decide(bar)
    })
    .unwrap();
    assert_eq!(seen, bars.iter().map(|b| b.time).collect::<Vec<_>>());

    for cut in 2..bars.len() {
        let mut changed = bars[..cut].to_vec();
        changed.extend(bars[cut..].iter().map(|bar| OHLCV {
            open: 500.0,
            high: 900.0,
            low: 400.0,
            close: 800.0,
            ..bar.clone()
        }));
        let short = run(&daily(), &bars[..cut], decide).unwrap();
        let other = run(&daily(), &changed, decide).unwrap();
        let before = |result: &SimBacktest| {
            let until = bars[cut - 1].time;
            let trades: Vec<_> = result
                .trades
                .iter()
                .filter(|t| t.exit_time.unwrap_or(t.entry_time) <= until)
                .map(|t| (t.entry_time, t.entry_price, t.exit_time, t.exit_price))
                .collect();
            let equity: Vec<_> = result.equity_curve[..cut]
                .iter()
                .map(|p| (p.time, p.equity))
                .collect();
            (trades, equity)
        };
        // The cut run's last bar closes when it would have: the next bar only clips it.
        assert_eq!(before(&short).0, before(&full).0, "cut at {cut}");
        assert_eq!(before(&other), before(&full), "changed after {cut}");
    }
}

#[test]
fn a_signal_on_the_last_bar_does_nothing_and_says_so() {
    let result = run_script(&daily(), &week(), &[(4, Direction::Long)]);
    assert!(result.trades.is_empty());
    close_to(result.metrics.final_equity, 100_000.0);
    assert!(warned(&result, "no next bar").is_some(), "{result:?}");
}

#[test]
fn commission_and_slippage_are_charged_on_both_fills() {
    let mut costly = daily();
    costly.commission_bps = 10.0;
    costly.slippage_bps = 20.0;
    let result = run_script(&costly, &week(), LONG_TUESDAY_FLAT_THURSDAY);
    let trade = closed(&result)[0];
    close_to(trade.entry_price, 125.25);
    close_to(trade.exit_price.unwrap(), 109.78);
    close_to(trade.commission, 1.0978);
    close_to(result.trades[0].commission, 1.2525);
    close_to(trade.pnl, -154.7 - 1.2525 - 1.0978);
    close_to(result.metrics.total_return, trade.pnl);
    assert!(assumption(&result, "fees").contains("10 basis points"));
    assert!(assumption(&result, "slippage").contains("20 basis points"));
    assert!(
        warned(&result, "unverified").is_none(),
        "the caller's own rate is not a tariff"
    );
}

#[test]
fn a_short_is_sold_and_covered_when_short_selling_is_allowed() {
    let mut short = daily();
    short.allow_short = true;
    let result = run_script(
        &short,
        &week(),
        &[(1, Direction::Short), (3, Direction::Flat)],
    );
    let trade = closed(&result)[0];
    assert_eq!(trade.side, OrderSide::Buy, "a short is covered by buying");
    close_to(trade.entry_price, 125.0);
    close_to(trade.exit_price.unwrap(), 110.0);
    close_to(trade.pnl, 150.0);
    assert_eq!(result.trades[0].side, OrderSide::Sell);
    close_to(result.metrics.final_equity, 100_150.0);
    assert!(assumption(&result, "short_selling").contains("Allowed"));
}

#[test]
fn going_from_long_to_short_closes_one_trade_and_opens_another() {
    let mut short = daily();
    short.allow_short = true;
    let result = run_script(
        &short,
        &week(),
        &[
            (0, Direction::Long),
            (1, Direction::Short),
            (3, Direction::Flat),
        ],
    );
    let sides: Vec<_> = result
        .trades
        .iter()
        .map(|t| (t.side.clone(), t.exit_time.is_some()))
        .collect();
    assert_eq!(
        sides,
        [
            (OrderSide::Buy, false),
            (OrderSide::Sell, true),
            (OrderSide::Sell, false),
            (OrderSide::Buy, true)
        ]
    );
    assert_eq!(result.metrics.total_trades, 2);
    close_to(result.metrics.total_return, 250.0 + 150.0);
    assert!(result.simulation.open_position.is_none());
}

#[test]
fn a_short_the_account_can_no_longer_hold_is_closed_by_the_venue_and_reported() {
    let mut short = daily();
    short.allow_short = true;
    short.initial_capital = 1_500.0;
    let bars: Vec<OHLCV> = [100.0, 100.0, 200.0, 200.0]
        .into_iter()
        .enumerate()
        .map(|(day, price)| {
            let open = if day == 2 { 100.0 } else { price };
            candle(nse_open(day as i64), [open, price, open, price])
        })
        .collect();
    let result = run_script(&short, &bars, &[(0, Direction::Short)]);
    let trade = closed(&result)[0];
    close_to(trade.pnl, -1_000.0);
    close_to(result.metrics.final_equity, 500.0);
    assert!(result.simulation.open_position.is_none());
    assert!(warned(&result, "closed the short position").is_some());
}

#[test]
fn a_short_signal_without_permission_ends_the_run_and_asks_nothing_more() {
    let mut calls = 0;
    let error = run(&daily(), &week(), |_| {
        calls += 1;
        Ok(Some(Direction::Short))
    })
    .unwrap_err();
    assert!(error.contains("short selling"), "{error}");
    assert_eq!(calls, 1);
}

#[test]
fn a_failing_strategy_ends_the_run_with_its_error() {
    let mut calls = 0;
    let error = run(&daily(), &week(), |_| {
        calls += 1;
        if calls == 2 {
            Err("RuntimeError: broken".to_string())
        } else {
            Ok(None)
        }
    })
    .unwrap_err();
    assert_eq!(error, "RuntimeError: broken");
    assert_eq!(calls, 2);
}

#[test]
fn a_position_open_at_the_end_is_valued_at_the_last_close_not_sold() {
    let mut costly = daily();
    costly.commission_bps = 10.0;
    let result = run_script(&costly, &week(), &[(1, Direction::Long)]);
    assert_eq!(result.metrics.total_trades, 0);
    assert_eq!(result.trades.len(), 1);
    let open = result.simulation.open_position.as_ref().unwrap();
    assert_eq!(open.side, OrderSide::Buy);
    close_to(open.quantity, 10.0);
    close_to(open.entry_price, 125.0);
    close_to(open.mark_price, 110.0);
    close_to(open.unrealized_pnl, -150.0 - 1.25);
    close_to(result.metrics.total_return, open.unrealized_pnl);
    assert!(warned(&result, "not closed").is_some());
}

#[test]
fn an_order_the_account_cannot_cover_is_refused_and_reported() {
    let mut poor = daily();
    poor.initial_capital = 500.0;
    let result = run_script(&poor, &week(), &[(1, Direction::Long)]);
    assert!(result.trades.is_empty());
    let warning = warned(&result, "refused").expect("said so");
    assert!(warning.contains("insufficient margin"), "{warning}");
}

#[test]
fn cash_driven_below_zero_by_a_gap_is_reported() {
    let mut tight = daily();
    // Enough at Tuesday's close of 120, not at Wednesday's open of 125.
    tight.initial_capital = 1_201.0;
    let result = run_script(&tight, &week(), LONG_TUESDAY_FLAT_THURSDAY);
    assert_eq!(result.metrics.total_trades, 1);
    assert!(warned(&result, "below zero").is_some(), "{result:?}");
}

#[test]
fn the_market_a_symbol_trades_on_decides_the_trading_days_in_a_year() {
    for (symbol, market) in [
        ("RELIANCE.NS", Market::India),
        ("TCS.BO", Market::India),
        ("BTC-USD", Market::Crypto),
        ("BTC-INR", Market::Crypto),
        ("BTCUSDT", Market::Crypto),
        ("ETH/USDT", Market::Crypto),
        ("AAPL", Market::Other),
        ("BRK-B", Market::Other),
        ("EURUSD=X", Market::Other),
        ("^NSEI", Market::Other),
        ("USDT", Market::Other),
    ] {
        assert_eq!(Market::of(symbol), market, "{symbol}");
    }
}

#[test]
fn annualisation_follows_the_market_and_the_timeframe() {
    for (symbol, timeframe, per_year) in [
        ("TEST.NS", Timeframe::D1, 250.0),
        ("AAPL", Timeframe::D1, 252.0),
        ("BTC-USD", Timeframe::D1, 365.0),
        ("TEST.NS", Timeframe::H1, 250.0),
        ("TEST.NS", Timeframe::M1, 250.0),
        ("TEST.NS", Timeframe::W1, 365.25 / 7.0),
        ("BTC-USD", Timeframe::W1, 365.25 / 7.0),
    ] {
        let result = run_script(&settings(symbol, timeframe.clone()), &week(), &[]);
        close_to(result.simulation.periods_per_year, per_year);
        assert!(
            assumption(&result, "annualisation").contains(&format!("{}", per_year.round() as u32)),
            "{symbol} {timeframe:?}: {}",
            assumption(&result, "annualisation")
        );
    }
}

/// Three days of three hourly bars: three returns, one a day, whatever the bar.
fn three_days_of_hours() -> Vec<OHLCV> {
    let closes = [100.0, 101.0, 102.0, 103.0, 101.0, 99.0, 104.0, 108.0, 112.0];
    let mut open = 100.0;
    closes
        .iter()
        .enumerate()
        .map(|(i, close)| {
            let time = nse_open((i / 3) as i64) + TimeDelta::hours((i % 3) as i64);
            let bar = candle(
                time,
                [open, f64::max(open, *close), f64::min(open, *close), *close],
            );
            open = *close;
            bar
        })
        .collect()
}

#[test]
fn intraday_sharpe_comes_from_daily_returns_not_from_bars_times_root_252() {
    let bars = three_days_of_hours();
    let mut hourly = settings("TEST.NS", Timeframe::H1);
    hourly.initial_capital = 2_000.0;
    let result = run_script(&hourly, &bars, &[(0, Direction::Long)]);
    assert_eq!(result.bars, 9);
    assert_eq!(result.simulation.return_periods, 3);

    // Bought at the second bar's open (100), held: equity at each day's last close.
    let ends = [2_000.0 + 20.0, 2_000.0 - 10.0, 2_000.0 + 120.0];
    let mut previous = 2_000.0;
    let returns: Vec<f64> = ends
        .iter()
        .map(|end| {
            let r = end / previous - 1.0;
            previous = *end;
            r
        })
        .collect();
    let mean = returns.iter().sum::<f64>() / 3.0;
    let deviation = (returns.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / 2.0).sqrt();
    close_to(
        result.metrics.sharpe_ratio.unwrap(),
        mean / deviation * 250.0_f64.sqrt(),
    );
    assert!(warned(&result, "3 daily returns").is_some());

    // The old engine took each bar's return and annualised as if it were a day's.
    let mut old = BacktestEngine::new(BacktestConfig {
        initial_capital: 2_000.0,
        commission_bps: 0.0,
        slippage_bps: 0.0,
        ..BacktestConfig::default()
    });
    let first = bars[1].time;
    let old = old
        .run(
            &HashMap::from([("TEST.NS".to_string(), bars.clone())]),
            move |symbol, bar, _, _| {
                (bar.time == first).then(|| BacktestSignal::Buy {
                    symbol: Symbol(symbol.to_string()),
                    quantity: 10.0,
                })
            },
        )
        .unwrap();
    assert!((old.metrics.sharpe_ratio - result.metrics.sharpe_ratio.unwrap()).abs() > 0.5);
}

#[test]
fn a_figure_that_is_not_defined_is_absent_not_zero() {
    let result = run_script(&daily(), &week(), &[]);
    assert_eq!(result.metrics.sharpe_ratio, None);
    close_to(result.metrics.annualized_return_pct.unwrap(), 0.0);
    let json = serde_json::to_value(&result.metrics).unwrap();
    assert!(json["sharpe_ratio"].is_null());
}

#[test]
fn the_result_says_it_is_a_simulation_and_what_it_assumed() {
    let result = run_script(&daily(), &week(), LONG_TUESDAY_FLAT_THURSDAY);
    assert_eq!(result.simulation.engine, "apex-sim");
    let ids: Vec<_> = result.simulation.assumptions.iter().map(|a| a.id).collect();
    assert_eq!(
        ids,
        [
            "simulation",
            "fill",
            "fees",
            "slippage",
            "size",
            "short_selling",
            "annualisation"
        ]
    );
    assert!(assumption(&result, "simulation").contains("no order"));
    assert!(assumption(&result, "fill").contains("next bar"));
    assert!(assumption(&result, "fees").contains("not modelled"));
    assert!(assumption(&result, "slippage").contains("None"));
    assert!(assumption(&result, "short_selling").contains("Not allowed"));
    assert_eq!(result.simulation.journal_hash.len(), 64);
}

#[test]
fn the_same_inputs_give_the_same_run() {
    let first = run_script(&daily(), &week(), LONG_TUESDAY_FLAT_THURSDAY);
    let again = run_script(&daily(), &week(), LONG_TUESDAY_FLAT_THURSDAY);
    assert_eq!(first.simulation.journal_hash, again.simulation.journal_hash);
    let other = run_script(&daily(), &week(), &[(0, Direction::Long)]);
    assert_ne!(first.simulation.journal_hash, other.simulation.journal_hash);
}

#[test]
fn bars_are_put_in_order_and_what_is_wrong_with_them_is_said() {
    let mut bars = week();
    // A close above the high, as public data sometimes has it.
    bars[1].high = 119.0;
    // The same time twice: the later row stands.
    let mut again = bars[3].clone();
    again.close = 121.5;
    bars.push(again);
    bars.swap(0, 2);
    let mut seen = Vec::new();
    let result = run(&daily(), &bars, |bar| {
        seen.push(bar.close);
        Ok(None)
    })
    .unwrap();
    assert_eq!(seen, [100.0, 120.0, 126.0, 121.5, 110.0]);
    assert_eq!(result.bars, 5);
    assert!(warned(&result, "high or low").is_some());
    assert!(warned(&result, "same time").is_some());

    for broken in [0.0, -1.0, f64::NAN] {
        let mut bars = week();
        bars[2].low = broken;
        let error = run(&daily(), &bars, |_| Ok(None)).unwrap_err();
        assert!(error.contains("price"), "{broken}: {error}");
    }
    assert!(run(&daily(), &week()[..1], |_| Ok(None)).is_err());
}

#[test]
fn bars_much_farther_apart_than_the_timeframe_are_pointed_out() {
    let result = run_script(&settings("TEST.NS", Timeframe::H4), &week(), &[]);
    assert!(warned(&result, "apart").is_some(), "{result:?}");
    let result = run_script(&daily(), &week(), &[]);
    assert!(warned(&result, "apart").is_none());
    assert!(warned(&result, "does not trade").is_none(), "{result:?}");
}

#[test]
fn a_daily_bar_is_worth_its_close_on_its_own_day() {
    let bars = week();
    let result = run_script(&daily(), &bars, &[]);
    let days: Vec<_> = result
        .equity_curve
        .iter()
        .map(|p| p.time.date_naive())
        .collect();
    assert_eq!(
        days,
        bars.iter().map(|b| b.time.date_naive()).collect::<Vec<_>>()
    );
    // The session closes at 15:30 in India.
    assert_eq!(
        result.equity_curve[0].time,
        Utc.with_ymd_and_hms(2024, 1, 1, 10, 0, 0).unwrap()
    );
}
