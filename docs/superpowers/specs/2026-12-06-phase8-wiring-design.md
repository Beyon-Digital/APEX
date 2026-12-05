> Status: design for the second Phase 8 increment, written on 6 December 2026 under the owner's instruction to complete the phases without waiting for design approval. It builds on `2026-12-05-phase8-simulation-design.md`.

# Phase 8, increment 2: backtests run on `apex-sim`

## Decision: replace, not offer a choice

The app's one backtest (the strategy page, the Backtest tile and the Copilot's `run_backtest`) now runs on `apex-sim`. The old path is gone from the app. It is replaced rather than offered beside the new one because:

* every input of the old backtest is covered: strategy file, symbol, timeframe, date range, initial capital, commission and slippage in basis points, and trade size;
* every field of its result is still there (metrics, trade rows, equity curve, bar count, notes, strategy version and hash);
* the strategy interface is the same Python `on_bar`, run by the same worker, with the same Copilot approval;
* keeping the old one selectable would keep a result known to be wrong (fills at the close the decision was made on, √252 whatever the bar).

`apex_core::application::backtest_engine` stays in the tree, unused by the app. A test runs it beside the new path to show the difference.

## Shape

```text
stored or Yahoo bars ──▶ strategy_sim::prepare ──▶ apex_sim::simulate (blocking thread)
                                                      │ on_data: one closed bar
                                                      ▼
                                     Python worker (runtime.event_bridge) ── signal
                                                      │
                                                      ▼
                                     market orders through apex-oms to the simulated venue
```

`apex-tauri/src/commands/strategy_sim.rs` turns bars and settings into a run and the run back into the app's figures. The strategy is a closure, so the whole of it is tested without Python.

## No look-ahead

The simulator calls the strategy once for each bar, when that bar has closed, and the worker is sent that bar and nothing later. An order sent in answer fills at the open of the next bar at the earliest. Tests: the bars arrive once each and in order; cutting the data after any bar, or changing everything after it, changes no earlier trade or equity point; a signal on the last bar does nothing.

### Bars

| Matter | Rule |
|---|---|
| A bar's close time | Intraday: open plus the timeframe. Daily: the end of that trading day (15:30 in India, midnight UTC otherwise). Weekly: the end of the week's last trading day. Never past the next bar's open |
| Rows with one time | The later row in the data is used; said in the warnings |
| An open or close outside high and low | High or low widened; said in the warnings. Market orders fill at the open and are not affected |
| A price that is not positive | The run is refused |
| Intraday bars about a day apart (Yahoo serves daily bars for 4h) | Run as given; said in the warnings |

## Strategy API

`Signal.direction` in the SDK is `long`, `short` or `flat`, so shorts can be expressed. The worker used to refuse `short` everywhere. Now:

* a backtest takes `short` only when the request says `allow_short: true` (the "Positions" choice on the form; `allow_short` in the Copilot tool). Otherwise the signal fails the run with a message that says so;
* paper and live sessions never set it and refuse `short` as before;
* nothing else is added. There is no size, price, order type or position feedback in the API, and no `on_tick`; none is invented here.

`long` asks to hold the trade size, `short` minus the trade size, `flat` nothing. The difference from what is held or on its way is sent as market orders. Going from one side to the other is two orders, closing first, so that the close is never refused for margin.

A short sets aside its full value and is closed by the venue if equity falls below half of it (`Margin::paid_in_full`). Borrowing cost and availability are not modelled, and nothing checks that the market allows the short (Indian cash equity cannot be held short overnight).

## Fees

The run charges the entered commission as a flat rate on each fill's value, both sides, and nothing else. **The Indian schedules in `apex-sim/fees/india.json` are not used**: they are unverified, and the old backtest had no such input. The result says that taxes and exchange charges are not modelled.

## Annualisation

| Bars | Return series | Periods a year |
|---|---|---|
| Intraday and daily | one return a day | 250 for `.NS` and `.BO`; 365 for crypto pairs; 252 otherwise |
| Weekly | one a week | 365.25 / 7 |

Daily returns for intraday bars make the factor independent of session length, half days and daylight saving, which `apex-sim`'s fixed-offset calendar does not handle. The cost is that a short intraday run has few returns; below 30 the result says that the figures mean little. The market is read from how the symbol is written. A symbol that is neither Indian nor a crypto pair is taken to trade weekdays, 252 a year, in UTC days; data on other days is named in the warnings.

## What the result says

`simulation` on the result carries the engine, the assumptions in words (that it is a simulation, fills, fees, slippage, position size, short selling, annualisation), warnings, a position still open at the end, the number of returns and periods a year, and the run's journal hash (equal for equal bars, settings and orders). The interface shows all of it with the figures, and the Copilot is given it with the instruction to report it.

## Numbers that change

The same strategy on the same bars can now give different figures.

| Figure or behaviour | Before | Now | Why |
|---|---|---|---|
| Fill price and time | Close of the bar that gave the signal | Open of the next bar, plus slippage | The old fill used a price the decision was made from: look-ahead (`the_old_engine_filled_at_the_signal_close_and_the_new_one_does_not`: +10 before, −150 now on the same bars) |
| Signal on the last bar | Filled at the last close | Nothing happens | There is no next bar |
| Position open at the end | Sold at the last close, with costs | Marked at the last close, listed as open; no exit cost; not a trade | The old sale was a trade nobody asked for. Closed trades, win rate, profit factor and averages leave it out |
| Order the account cannot cover | Dropped silently if cost with slippage and commission exceeded cash | Refused and reported if the value at the signal close exceeds equity; a gap and costs can then take cash below zero, which is reported | The venue cannot know the next open when the order arrives |
| Sharpe ratio | Per-bar returns × √252, population deviation | Daily or weekly returns × √(periods a year), sample deviation; "Not defined" instead of 0 | √252 was wrong for any bar but a day (`intraday_sharpe_comes_from_daily_returns_not_from_bars_times_root_252`) |
| Annualised return | Compounded over calendar days / 365 | Compounded over returns / periods a year; "Not defined" without returns | One basis with the Sharpe ratio |
| Equity and drawdown points | Stamped with the bar's open time | Stamped when the bar closes | A bar's close is not known at its open |
| Duplicate and inconsistent bars | Used as they came; non-positive prices accepted | See "Bars" above | The simulator refuses impossible data |
| Total return, drawdown, final equity | | Follow from the rows above | |

Commission and slippage are the same rates applied the same way, to different fill prices.

## Copilot approval

Unchanged: the approved source is checked against the file and its ledger version, sent to the worker, and imported with `-P`. `allow_short` is an argument of the call, so an approval covers it only as shown, and the card says when short selling is allowed. Tests: `an_approved_backtest_runs_the_approved_strategy`, `an_approval_without_short_selling_does_not_cover_a_backtest_with_it`, `a_backtest_refuses_a_file_that_is_not_the_approved_source`. These and the Python end-to-end tests are skipped where `apex-python/.venv` is absent, as in the Rust CI job.

## Where it is crude

* Every order fills whole at the next open, whatever the volume.
* The calendar knows no holidays and one session for India.
* One instrument a run, no multipliers, margin trading, futures or funding from the app yet, although the simulator has them.
* The simulator keeps its journal and every bar in memory.

## Not in this increment

Paper trading on the simulated venue; Python ticks; sweeps and walk-forward in the app; choosing a fee schedule (including India, which needs its figures verified first); latency settings; saving a run's journal.
