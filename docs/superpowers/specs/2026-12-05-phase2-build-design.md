# Phase 2: the Build area, first increment (strategies)

The next part of Phase 2 in `2026-12-04-apex-studio-upgrade-design.md`. Written 5 December 2026;
the owner asked for the phases to be completed without a design approval step. It follows
`~/.agents/DESIGN.md` and `apex-ui/docs/design-exceptions.md`.

## Scope

In: one page per strategy with its stages and the tabs Code, Backtests, Runs and Versions; rename
and delete; one backtest instead of two; unsaved edits that survive any navigation.

Not in this part: the ML workbench (model pages toward automations, and training as a background
job with progress and cancel, which needs a job API in `commands/ml.rs`); automations; promoting
paper to live.

## The page

A list of strategy files on the left (new, deleted ones, and per file "Unsaved", "Running" and the
Copilot mark). On the right: the name with Save, History, Rename and Delete; the stages; the tabs.

### Stages

Each stage states only what is recorded. Nothing says a strategy passed or was promoted, and the
page says that a live run requires neither a backtest nor a paper run.

| Stage | Source | Words |
|---|---|---|
| Draft | newest ledger version | "Version n, saved …", plus "unsaved edits" |
| Backtested | successful `strategy.backtest` activity | count, and whether one ran the saved code |
| Paper | running paper session, else successful `strategy.start` on `paper` | "Running now", or the count and code |
| Live | the same for any other broker | "Running now on x", or the count and code |

"The saved code" compares the content hash in the activity entry with the newest version's hash,
so it stays right across renames and restores, and edits still in the editor do not count. An entry
without a hash reads "code version not recorded". If the record cannot be read, stages read "History not read", never "none".

### Tabs

- **Code**: account, size, minutes, run and stop; the editor (it follows light and dark); output.
  A live run still needs two clicks, and a double click counts as one.
- **Backtests**: the backtest and the recorded backtests. With unsaved edits the main button is
  "Save and run backtest", beside "Run saved version", which tests the file on disk.
- **Runs**: the same run controls, this strategy's sessions, and the recorded starts and stops.
- **Versions**: every version under every name, with its content and "Restore".

Running sessions of any strategy stay listed above the page, each with Stop, as before.

## One backtest

`BacktestRunner` replaces both the form inside the editor and the Backtest section. It has the
union of the two: every timeframe, capital, size, commission and slippage; all metrics, the equity
and drawdown charts, the closed trades and the notes; stale results said in words.

The Backtest sidebar section is gone. `:BACKTEST`, `:BT` and `:OPTIMIZE` open the strategy page on
Backtests. The Backtest **tile** stays, for keeping results beside the code in tiled view: it is
the same component with a strategy chooser, sharing files, inputs and results. The Build area's
default layout is now the strategy page alone, and the Build tile preset gives it more height than
the chart; saved layouts keep their tiles.

## Unsaved edits

Files, edits, output, inputs and results live in `stores/strategyStore.ts`, not in a component, so
switching section, tab, area or layout mode, applying a preset or closing a tile discards nothing.

- A change on disk never overwrites an edit: the page asks Reload or Keep mine.
- Text typed while a save is under way stays, unsaved. A listing read during a write is thrown away.
- Rename carries the edit to the new name. Delete saves it as a version first, and says so.
- Quitting or reloading the app still loses unsaved edits; drafts are not written anywhere.

## Backend

| Command | What it does |
|---|---|
| `rename_strategy_file(path, new_name)` | Renames within the folder, keeping history |
| `delete_strategy_file(path)` | As before (ledger tombstone), now refused while running |
| `strategy_record(path)` | Versions and activity of one strategy across its names |
| `restore_strategy_version(path, from_path, version)` | Brings any version in that history back |

**Rename.** The ledger's object id is the path and records are never rewritten. A rename appends a
version with action `rename` under the new name ("Renamed from <old> version n") and a delete
marker on the old one ("Renamed to <new>"). History is followed back through those links and stops
where another strategy left a name behind. The record format and its hash are unchanged, so old
ledgers verify as before. The new name is recorded and its file written before the old is closed.
Such a marker is not listed as a deleted strategy.

**Names.** A new name is 1 to 64 letters, digits, `_` or `-` (not starting with `-`) plus `.py`:
never a path. Refused: a name in use, a deleted strategy's name (its history would be mixed in),
and a change of letter case only. Create, rename and delete also refuse to act through a symbolic
link below the strategy folder.

**Running.** Delete and rename are refused while the strategy has a session, however its path was
spelled, starting and stopping ones included. The check and the file change happen under the lock a
session needs to register, and a session whose file has gone does not start.

**Audit.** `strategy.rename`, `strategy.delete` and `strategy.restore` are recorded, refusals too.
Restoring a deleted strategy goes through `ledger_restore` as before.

**Starter file.** `my_strategy.py` is now created only when the ledger has never held a strategy.
Before, deleting the last strategy brought it back at once.

The browser mock (`lib/mockStrategy.ts`) enforces the same rules.

## States

Loading skeletons for the list, the page and the record; "No strategies yet" with one action;
errors inline with Try again; a refused rename or delete says why in its dialog and keeps it open.

## Gaps in the backend

- A backtest is recorded as one summary line (return, Sharpe, trades, version). Results, inputs
  and charts are not stored, so past backtests cannot be reopened or compared.
- Nothing records a promotion, an approval or any criterion a stage must meet.
- Whether a run was paper or live is read from the activity summary, which is written in one place
  beside its reader. The entry has no field for broker or mode.
- The activity log is fail-open, and one read returns at most 1000 entries per strategy.
- Session details and output are kept only while the app runs (60 lines, 20 finished sessions).
- A rename does not move order-audit entries: they keep the name that traded.
- Automations do not refer to strategy files, so there is nothing to show of them here.
- No command lists strategies without their whole content, or creates folders.
