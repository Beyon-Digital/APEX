# Switching a live automation on needs the owner's confirmation

## The gap

A live automation (any broker other than `paper`) orders without asking once it is on. The only
question about switching it on was in the UI: `create_automation` made every rule already on,
restoring a version could switch one on, and `set_automation_enabled` took no confirmation.

## Rules

- A new live rule is saved switched off.
- Restoring a version never switches a live rule on.
- Changing what a live rule would do while it is on switches it off.
- Switching a live rule on needs a confirmation id from `preview_enable_automation`: single use,
  valid 60 seconds, bound to the rule definition that was shown, and recorded in the audit trail.
- Switching any rule off is never blocked.
- Paper rules behave as before.
- Rules already on at upgrade stay on.

A rule's **definition** is its versioned audit content without the switch: id, name, kind, symbol,
model id, interval, quantity, threshold, broker, shorting and creation time.

## Where it is enforced

`AutomationEngine` (apex-core) refuses to switch a live rule on except through
`switch_on(id, definition)`, which compares the definition under the same lock that sets the
switch. Every caller goes through the engine, so a caller added later is covered too. The app
(apex-tauri) issues and consumes the confirmation, in the same store as live order confirmations,
and calls `switch_on` only after it.

## Every path that creates, changes or switches on a rule

| Path | Gate |
| --- | --- |
| `create_automation` command | Engine saves a live rule off. |
| Copilot `create_automation` | Same. Live calls still pause for approval. |
| `set_automation_enabled(on)` command | Live and off: confirmation id required, consumed, audited, then `switch_on`. |
| Copilot `set_automation_enabled(on)` | A live rule that is off is refused. Only the owner's confirmation switches it on. Nothing is asked for approval, because approval could not make it run. |
| `set_automation_short(allow)` command | Allowing shorts on a live rule that is on switches it off. |
| `ledger_restore` command and Copilot tool | A live rule comes back off, unless it is on now and the version has the same definition. |
| Load at startup (`automations.json`, or its `.bak`) | See below. |
| Scheduler | A live run goes by the rule as it is now: one switched off or changed since the run was picked up sends no order. |
| `delete_automation`, Copilot `delete_automation` | Removes only. |
| Run counters, holdings, run results | Not part of the definition; cannot switch a rule on. |

There is no other edit command.

### Startup

The rule file can differ from what was confirmed: edited outside APEX, a stale `.bak` after a crash,
or a switch-off that could not be written. At startup a live rule that is on stays on only when the
audit ledger's latest version of it has the same content. Otherwise it is switched off, the file's
content is kept in the ledger as an `external` version, and the rule says why.

A rule with no ledger history at all is accepted only on the first start that runs this check,
which then leaves a marker in the ledger's `automations` stream listing the live rules it found
on. That covers rules from before the ledger.

Without an open ledger nothing can be compared, so rules load as they are. No live rule can be
switched on in that state, because the confirmation cannot be recorded.

## Differences from the brief

- **Forbidding shorts keeps a live rule on.** It only narrows what the rule does, and the rule has
  to run to cover a short it holds; switching it off would leave that short unmanaged.
- **The Copilot cannot switch a live rule on at all.** Its approval card is not a view of the stored
  definition and does not expire, so the one route is the owner's confirmation in the app.

## UI

The dialog asks for a preview when it opens, shows the definition the confirmation is bound to,
counts down its life and offers "Review again" when it has expired or was refused. Creating,
restoring and allowing shorts say when a live rule is off as a result. The browser mock enforces the
same rules.

## Not covered

- Rules already on at upgrade stay on without ever having had a backend confirmation.
- Resetting a trading halt resumes the scheduler for rules that are still on.
- `[automations]` settings (`allow_live_trading`, `allow_live_shorting`) change what rules that are
  on may do. Only the owner edits them.
- Model files are treated as fixed for a model id. A file replaced on disk is not noticed.
- Code with write access to the data directory can rewrite both the rule file and the ledger
  consistently. This includes Python the Copilot runs in notebooks, which Agent mode does not ask
  about. No check inside APEX can close that; it needs a sandbox for that Python.
