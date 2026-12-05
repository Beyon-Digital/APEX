# The Copilot asks before running Python

## The gap

Agent mode wrote and ran notebook Python and strategy files without asking. That Python has the
owner's full file access: it could rewrite the automation rules and the audit ledger so that a live
automation loads switched on, or read the vault files. Review mode asked, but the card showed no
code for a notebook cell, and an approved strategy or estimator was trusted for later runs.

## Rule

No Copilot action, in any mode, runs Python that the owner or the Copilot can edit without the
owner's approval of exactly that code. Ask mode refuses. Python the owner runs from the interface
asks nothing new.

## Mechanism

`apex-tauri/src/commands/copilot_python.rs`.

The existing approval (a key of tool name and arguments, scoped to the chat turn, approved by
`approve_copilot_tools`) had no expiry, accepted any key sent to it, and bound a backtest only to
its path. For calls that run Python it now has:

- **The code**, read once, on the card in full. Invisible and text-reordering characters are spelled
  out. A file over 400 KB, not UTF-8, or declaring another encoding is refused rather than offered.
- **Binding**: the key holds the arguments and a fingerprint of the code (and, for a model, of its
  artifact, metadata and the rules involved). The run uses the bytes that were read; the Python
  side refuses other ones. A changed file voids the earlier approval.
- **Single use**: spent before the run starts. The result is kept only so that replaying the turn
  returns it.
- **Expiry**: ten minutes to answer, and ten minutes for the answer to be used. A code key is only
  approved if that request was put to the user.

An approved run is also started with `python -P`, so the work folder is not on the import path: a
file the card did not show cannot be imported. Code that was approved can still open and execute
files itself; that is visible in what was approved.

Replaying a turn after an approval no longer repeats the writes Agent mode had already made in it
(they return their first result), and the model is told which calls were approved.

The other approvals (live orders and the rest) are unchanged: they still have no backend expiry.

## Every path to Python

| Path | Gate |
| --- | --- |
| `run_notebook_cell` | Approval. The card shows the joined cells that run; that script runs. |
| `run_backtest` | Approval. The card shows the file; that source is sent to the worker, and nothing runs if the file or its ledger version differs. Short selling (`allow_short`) is an argument, so an approval covers it only as shown, and the card says so. Not offered in Ask. |
| `start_strategy` (paper or live) | Approval, as for a backtest. The session runs the approved source. |
| `stop_strategy`, `kill_switch` | Run `on_stop` of code a session loaded when it started: the approved source, or the owner's own run. |
| `train_ml_model` `custom` | Approval of the estimator, every time. The trainer refuses other content. |
| `train_ml_model` built-in or `recipe` | No approval: shipped trainer, data arguments only (recipes name fixed library parts; parameters are checked against a catalogue). Runs with `-P`. |
| `get_model_signal`, custom model | Approval of the model's estimator copy. The predictor loads the artifact (a pickle) and the copy only if both hash as shown. |
| `get_model_signal`, other models | No approval. The predictor is told to refuse a model with its own estimator. |
| `create_automation` on a custom model | Approval: the scheduler will run that code every interval. |
| `set_automation_enabled(true)` on a paper rule with a custom model | Approval, bound to the rule and the code. A live rule cannot be switched on by the Copilot. |
| `ledger_restore` of an automation to a switched-on paper version with a custom model | Approval. |
| `ledger_restore` of a custom model that a switched-on rule names | Approval of the code that comes back. |
| A rule naming a model id before that model exists | A custom training switches off any rule that already names the new model. |
| `validate_recipe`, `recipe_building_blocks`, `list_algorithms` | Shipped modules (`ml.recipes`, `ml.catalog`) given data. Run with `-P`. No `eval`. |
| `build_dataset`, `check_expression`, custom features | Formulas are evaluated in Rust (`ml_expr`); no Python. |
| `run_scan`, indicators, quant, graph, news, alerts | No Python. |
| `write_notebook`, `save_strategy`, `save_estimator_file`, `ledger_restore` of those | Write only. Nothing executes them on its own: no startup, scheduler or screen refresh runs a strategy, notebook or estimator file. |
| Other file writes (exports, datasets, recipes, model notes) | Fixed folders and extensions that nothing executes. No tool writes the settings or APEX's own Python. Strategy and notebook writes through a symbolic link are now refused. |
| Automation scheduler | Runs `ml.predict` on the rule's model, with `-P`. |
| Startup | Runs no user or Copilot Python. |

## Not covered

- **ACP providers.** An external agent configured under `[acp]` is its own process with the owner's
  rights. APEX offers it no file or terminal access and refuses its requests, but cannot stop what
  the agent does with its own tools, in any mode. Nothing inside APEX can gate it.
- **Approved code** has the owner's full file access and can arrange for other code to run later.
  Only a sandbox for that Python changes this.
- **The owner's own runs execute whatever the files hold.** After the Copilot writes a strategy,
  notebook or estimator, running, backtesting, executing or training it from the interface asks
  nothing, and the interface does not mark that the Copilot changed it since the owner last looked.
- **Imports in the owner's own runs.** A strategy, notebook or estimator the owner runs can import
  another file of the work folder that the Copilot has changed, including one imported late by a
  session that is already running.
- Models and automations that already existed are not re-approved.
- Not about Python, found on the way: in Agent mode, restoring a *model* version is not treated as a
  live action, even when a live automation that is on names the model (bringing back a deleted one
  lets that automation score and trade again).
- `-P` needs Python 3.11 or newer, which APEX already requires; an older interpreter fails to
  start rather than run without it.

## Behaviour changes

- Agent mode pauses for every backtest, strategy start, notebook cell, custom training, and
  anything that runs a custom model. There is no "trusted file" any more.
- Copilot backtests, sessions and notebook runs cannot import other files of the work folder.
- Model scoring (the owner's and automations' too) cannot import files of the work folder: a custom
  estimator has to be self-contained, as its template says.
