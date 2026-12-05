//! Chat modes for the AI copilot: how much it may do on its own.
//!
//! * **Ask**: read-only. Write tools are not even offered to the model, and a call that gets
//!   through anyway is refused.
//! * **Review**: every write-class call pauses for the user's approval (the original behaviour).
//! * **Agent**: write-class calls run without asking so the copilot can carry a task through
//!   (write a strategy, build a dataset, iterate). Anything that involves a live (non-paper) broker
//!   still pauses for approval, and the live-trading guard still applies underneath.
//!
//! In every mode a call that would run Python the user or the Copilot can edit needs the user's
//! approval of exactly that code (see `copilot_python`), so Ask refuses it.
//!
//! The mode is chosen by the user in the chat panel and enforced here on the backend; the model
//! cannot change it.

use super::{copilot, copilot_more, copilot_python, copilot_tools};
use crate::commands::python_runtime::RuntimePaths;
use crate::state::AppState;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMode {
    Ask,
    Review,
    Agent,
}

/// Tools that change state or run code, beyond the lists owned by the other copilot modules.
const OTHER_WRITE_TOOLS: &[&str] = &["stop_strategy", "add_to_watchlist", "remove_from_watchlist"];

impl ChatMode {
    /// The requested mode, or the configured default when none was sent. An unknown string is an
    /// error rather than a silent fallback, so a typo can never grant more freedom than intended.
    /// While `[copilot] require_approval` is on, Agent runs as Review whatever the chat asks for.
    pub fn resolve(
        requested: Option<&str>,
        require_approval_default: bool,
    ) -> Result<Self, String> {
        match requested.map(|m| m.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") => Ok(if require_approval_default {
                Self::Review
            } else {
                Self::Agent
            }),
            Some("ask") => Ok(Self::Ask),
            Some("review") => Ok(Self::Review),
            Some("agent") => Ok(if require_approval_default {
                Self::Review
            } else {
                Self::Agent
            }),
            Some(other) => Err(format!(
                "unknown copilot mode `{other}` (expected ask, review or agent)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Review => "review",
            Self::Agent => "agent",
        }
    }

    /// What the model is told about its own freedom.
    pub fn prompt_note(self) -> &'static str {
        match self {
            Self::Ask => {
                "MODE: ASK. You are read-only. Only read tools are available and nothing you do changes anything. \
                 If the user wants something done, say exactly what you would do and tell them to switch to Review or Agent mode."
            }
            Self::Review => {
                "MODE: REVIEW. Write-class tools (orders, strategies, automations, alerts, training, notebooks, data-feed pins) \
                 pause for the user's approval; say what you are about to do and wait. Running Python (backtests, strategy sessions, notebook cells, \
                 custom estimators) always shows the user the code first. Do not retry a call the user declined."
            }
            Self::Agent => {
                "MODE: AGENT. Carry the task through on your own: call tools, check each result and keep going until the job is done. \
                 Research and paper-trading actions run without asking. Anything involving a live (non-paper) broker still pauses \
                 for the user's approval, and so does anything that runs Python (backtests, strategy sessions, notebook cells, \
                 custom estimators and the models trained with them): the user reads that code first. Propose it clearly and wait. \
                 Do not retry a call the user declined."
            }
        }
    }

    /// How many model/tool rounds one message may take.
    pub fn max_rounds(self) -> usize {
        match self {
            Self::Ask | Self::Review => 10,
            Self::Agent => 25,
        }
    }
}

/// Whether a tool changes state or runs code.
pub fn is_write_tool(name: &str) -> bool {
    copilot::WRITE_TOOLS.contains(&name)
        || copilot_tools::EXTRA_WRITE_TOOLS.contains(&name)
        || copilot_more::WRITE_TOOLS.contains(&name)
        || OTHER_WRITE_TOOLS.contains(&name)
}

/// Tools that run Python on every call, beyond the write lists. Ask cannot approve that.
const ALWAYS_RUNS_PYTHON: &[&str] = &["run_backtest"];

/// Keep only the tool definitions this mode may use (Ask hides every write tool).
pub fn tools_for_mode(all: Value, mode: ChatMode) -> Value {
    if mode != ChatMode::Ask {
        return all;
    }
    Value::Array(
        all.as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter(|t| {
                        t.pointer("/function/name")
                            .and_then(|n| n.as_str())
                            .map(|n| !is_write_tool(n) && !ALWAYS_RUNS_PYTHON.contains(&n))
                            .unwrap_or(true)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Whether this call touches a live (non-paper) broker. `automation_broker` maps an automation
/// id to its broker, for the tools that act on an existing rule.
pub fn live_involved(
    name: &str,
    args: &Value,
    automation_broker: &dyn Fn(&str) -> Option<String>,
) -> bool {
    let live = |broker: Option<&str>| broker.map(|b| b != "paper").unwrap_or(false);
    let arg_broker = || {
        args.get("broker_id")
            .and_then(|v| v.as_str())
            .unwrap_or("paper")
            .to_string()
    };
    match name {
        "place_order" | "close_position" | "cancel_order" | "modify_order" | "start_strategy"
        | "create_automation" => live(Some(&arg_broker())),
        "set_automation_enabled" | "delete_automation" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            live(automation_broker(id).as_deref())
        }
        // Restoring an automation can bring a rule back on its saved broker. This looks at the rule
        // as it is now; `requires_action_approval` also looks at the version being restored. The kind
        // is trimmed as the restore itself trims it.
        "ledger_restore"
            if args.get("kind").and_then(|v| v.as_str()).map(str::trim) == Some("automation") =>
        {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("");
            live(automation_broker(id).as_deref())
        }
        _ => false,
    }
}

/// Whether the call must pause for the user's approval under `mode`: because it runs Python (see
/// `copilot_python::plan`) or for what it does (see [`requires_action_approval`]).
#[cfg(test)]
pub fn requires_approval(
    mode: ChatMode,
    name: &str,
    args: &Value,
    state: &AppState,
    paths: &RuntimePaths,
) -> bool {
    (mode != ChatMode::Ask && copilot_python::plan(name, args, state, paths).is_some())
        || requires_action_approval(mode, name, args, state)
}

/// Whether what the call does needs approval under `mode`, apart from any code it runs. Review
/// pauses for every write-class call. Agent pauses for live-broker calls (including
/// `create_automation` with `allow_short` on a non-paper broker) and live stops.
pub fn requires_action_approval(
    mode: ChatMode,
    name: &str,
    args: &Value,
    state: &AppState,
) -> bool {
    // Refused when run: asking first would offer an approval that cannot do it.
    if copilot_tools::only_the_owner(name, args, state) {
        return false;
    }
    match mode {
        // Writes are refused in Ask mode before this is consulted.
        ChatMode::Ask => false,
        ChatMode::Review => {
            copilot::WRITE_TOOLS.contains(&name) || copilot_tools::needs_approval(name, args)
        }
        ChatMode::Agent => {
            let broker_of = |id: &str| {
                state
                    .automations
                    .list()
                    .iter()
                    .find(|rule| rule.id == id)
                    .map(|rule| rule.broker_id.clone())
            };
            live_involved(name, args, &broker_of)
                // A restored automation may trade live again, judged by the version that comes back.
                || (name == "ledger_restore" && super::ledger_cmds::restore_needs_live_approval(state, args))
                // Stopping a live session closes its position at market.
                || (name == "stop_strategy" && copilot_tools::needs_approval(name, args))
        }
    }
}

/// Whether a call must be refused outright because the mode is read-only.
pub fn refused_in_ask(name: &str, args: &Value, state: &AppState, paths: &RuntimePaths) -> bool {
    is_write_tool(name)
        || copilot_tools::needs_approval(name, args)
        || copilot_python::plan(name, args, state, paths).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn required_approval_holds_whatever_mode_the_chat_asks_for() {
        assert_eq!(
            ChatMode::resolve(Some("agent"), true).unwrap(),
            ChatMode::Review
        );
        assert_eq!(
            ChatMode::resolve(Some("agent"), false).unwrap(),
            ChatMode::Agent
        );
        assert_eq!(ChatMode::resolve(Some("ask"), true).unwrap(), ChatMode::Ask);
    }

    #[test]
    fn mode_resolution_defaults_follow_config_and_typos_are_errors() {
        assert_eq!(
            ChatMode::resolve(Some("ASK"), false).unwrap(),
            ChatMode::Ask
        );
        assert_eq!(
            ChatMode::resolve(Some(" agent "), false).unwrap(),
            ChatMode::Agent
        );
        assert_eq!(
            ChatMode::resolve(Some("review"), false).unwrap(),
            ChatMode::Review
        );
        assert_eq!(ChatMode::resolve(None, true).unwrap(), ChatMode::Review);
        assert_eq!(ChatMode::resolve(None, false).unwrap(), ChatMode::Agent);
        assert_eq!(ChatMode::resolve(Some(""), true).unwrap(), ChatMode::Review);
        assert!(ChatMode::resolve(Some("autonomous"), true).is_err());
        assert!(ChatMode::resolve(Some("agnet"), true).is_err());
    }

    #[test]
    fn agent_gets_more_rounds_than_the_others() {
        assert!(ChatMode::Agent.max_rounds() > ChatMode::Review.max_rounds());
        assert_eq!(ChatMode::Ask.max_rounds(), ChatMode::Review.max_rounds());
    }

    #[test]
    fn ask_mode_hides_every_write_tool_and_keeps_the_reads() {
        let all = Value::Array(copilot_tools::extra_tool_schemas());
        let ask = tools_for_mode(all.clone(), ChatMode::Ask);
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect()
        };
        for name in names(&ask) {
            assert!(
                !is_write_tool(&name),
                "{name} is a write tool but is offered in Ask mode"
            );
        }
        let ask_names = names(&ask);
        assert!(ask_names.contains(&"web_fetch".to_string()));
        assert!(ask_names.contains(&"get_system_status".to_string()));
        assert!(
            ask_names.contains(&"kill_switch".to_string()),
            "the safety stop stays available"
        );
        for write in [
            "start_strategy",
            "modify_order",
            "write_notebook",
            "set_symbol_provider",
            "run_notebook_cell",
        ] {
            assert!(
                names(&all).contains(&write.to_string()),
                "{write} should exist in the full set"
            );
            assert!(
                !ask_names.contains(&write.to_string()),
                "{write} must be hidden in Ask"
            );
        }
        // Review and Agent see everything.
        assert_eq!(tools_for_mode(all.clone(), ChatMode::Agent), all);
        assert_eq!(tools_for_mode(all.clone(), ChatMode::Review), all);
    }

    #[test]
    fn write_tools_are_classified() {
        for t in [
            "place_order",
            "cancel_order",
            "save_strategy",
            "train_ml_model",
            "create_alert",
            "remove_alert",
            "create_automation",
            "start_strategy",
            "stop_strategy",
            "modify_order",
            "add_to_watchlist",
            "write_notebook",
            "run_notebook_cell",
            "set_symbol_provider",
            "export_bars_csv",
        ] {
            assert!(is_write_tool(t), "{t} should be a write tool");
        }
        for t in [
            "get_quote",
            "web_fetch",
            "compute_indicator",
            "read_notebook",
            "list_notebooks",
            "kill_switch",
            "run_backtest",
            "get_system_status",
        ] {
            assert!(!is_write_tool(t), "{t} should not be a write tool");
        }
    }

    #[test]
    fn live_orders_and_strategies_are_flagged_but_paper_is_not() {
        for tool in [
            "place_order",
            "close_position",
            "cancel_order",
            "modify_order",
            "start_strategy",
            "create_automation",
        ] {
            assert!(
                live_involved(tool, &json!({"broker_id": "zerodha"}), &none),
                "{tool} on zerodha"
            );
            assert!(
                !live_involved(tool, &json!({"broker_id": "paper"}), &none),
                "{tool} on paper"
            );
            assert!(
                !live_involved(tool, &json!({}), &none),
                "{tool} defaults to paper"
            );
        }
        assert!(!live_involved(
            "save_strategy",
            &json!({"broker_id": "zerodha"}),
            &none
        ));
        assert!(!live_involved(
            "get_quote",
            &json!({"broker_id": "zerodha"}),
            &none
        ));
    }

    #[test]
    fn changing_an_existing_automation_is_judged_by_its_broker() {
        let lookup = |id: &str| match id {
            "live-rule" => Some("zerodha".to_string()),
            "paper-rule" => Some("paper".to_string()),
            _ => None,
        };
        assert!(live_involved(
            "set_automation_enabled",
            &json!({"id": "live-rule", "enabled": true}),
            &lookup
        ));
        assert!(live_involved(
            "delete_automation",
            &json!({"id": "live-rule"}),
            &lookup
        ));
        assert!(!live_involved(
            "set_automation_enabled",
            &json!({"id": "paper-rule"}),
            &lookup
        ));
        assert!(!live_involved(
            "delete_automation",
            &json!({"id": "missing"}),
            &lookup
        ));
    }

    #[test]
    fn every_mode_tells_the_model_its_limits() {
        assert!(ChatMode::Ask.prompt_note().contains("read-only"));
        assert!(ChatMode::Review.prompt_note().contains("approval"));
        let agent = ChatMode::Agent.prompt_note();
        assert!(agent.contains("live") && agent.contains("approval"));
    }

    #[test]
    fn a_short_automation_on_a_live_broker_is_a_live_action() {
        let short = |broker: Option<&str>| {
            let mut args =
                json!({"name": "m", "symbol": "TCS.NS", "model_id": "m1", "allow_short": true});
            if let Some(b) = broker {
                args["broker_id"] = json!(b);
            }
            args
        };
        assert!(live_involved(
            "create_automation",
            &short(Some("zerodha")),
            &none
        ));
        assert!(live_involved(
            "create_automation",
            &short(Some("binance")),
            &none
        ));
        assert!(!live_involved(
            "create_automation",
            &short(Some("paper")),
            &none
        ));
        assert!(!live_involved("create_automation", &short(None), &none));
    }

    #[test]
    fn the_new_data_and_estimator_tools_are_classified_and_ask_hides_the_writes() {
        let reads = [
            "check_expression",
            "list_symbol_data",
            "list_algorithms",
            "list_estimator_files",
        ];
        let writes = [
            "fetch_symbol_history",
            "save_estimator_file",
            "delete_estimator_file",
        ];
        for t in reads {
            assert!(!is_write_tool(t), "{t} only reads");
        }
        for t in writes {
            assert!(is_write_tool(t), "{t} changes state");
        }
        let all = Value::Array(copilot_tools::extra_tool_schemas());
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect()
        };
        let ask = names(&tools_for_mode(all.clone(), ChatMode::Ask));
        for t in reads {
            assert!(ask.contains(&t.to_string()), "{t} stays in Ask");
        }
        for t in writes {
            assert!(!ask.contains(&t.to_string()), "{t} hidden in Ask");
            assert!(names(&all).contains(&t.to_string()), "{t} exists");
        }
    }

    #[test]
    fn recipe_tools_are_classified_and_ask_keeps_only_the_reads() {
        let reads = [
            "list_recipes",
            "get_recipe",
            "recipe_building_blocks",
            "validate_recipe",
        ];
        let writes = ["save_recipe", "delete_recipe"];
        for t in reads {
            assert!(!is_write_tool(t), "{t} only reads");
        }
        for t in writes {
            assert!(is_write_tool(t), "{t} changes state");
        }
        let all = Value::Array(copilot_tools::extra_tool_schemas());
        let names = |v: &Value| -> Vec<String> {
            v.as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(String::from))
                .collect()
        };
        let ask = names(&tools_for_mode(all.clone(), ChatMode::Ask));
        for t in reads {
            assert!(ask.contains(&t.to_string()), "{t} stays in Ask");
        }
        for t in writes {
            assert!(!ask.contains(&t.to_string()), "{t} hidden in Ask");
            assert!(names(&all).contains(&t.to_string()), "{t} exists");
        }
    }

    #[tokio::test]
    async fn training_a_recipe_follows_the_normal_mode_rules_and_needs_no_extra_approval() {
        let (state, paths) = copilot_tools::test_support::state("mode-recipe").await;
        let recipe = json!({"algorithm": "recipe", "recipe": "calm_vote", "dataset": "d", "hyperparams": {"x": 1}});
        let gated = |mode| requires_approval(mode, "train_ml_model", &recipe, &state, &paths);
        assert!(gated(ChatMode::Review), "Review asks before any training");
        assert!(
            !gated(ChatMode::Agent),
            "a recipe runs no custom code, so Agent runs it freely"
        );
        assert!(
            refused_in_ask("train_ml_model", &recipe, &state, &paths),
            "Ask refuses all training"
        );
        assert!(copilot_python::plan("train_ml_model", &recipe, &state, &paths).is_none());
        // Saving and deleting recipes: Review asks, Agent runs on its own (paper-class research).
        for tool in ["save_recipe", "delete_recipe"] {
            let args = json!({"name": "calm_vote"});
            assert!(
                requires_approval(ChatMode::Review, tool, &args, &state, &paths),
                "{tool} in Review"
            );
            assert!(
                !requires_approval(ChatMode::Agent, tool, &args, &state, &paths),
                "{tool} in Agent"
            );
            assert!(refused_in_ask(tool, &args, &state, &paths), "{tool} in Ask");
        }
    }

    #[tokio::test]
    async fn custom_training_needs_approval_every_time_and_is_refused_in_ask() {
        let (state, paths) = copilot_tools::test_support::state("mode-custom").await;
        copilot_tools::test_support::write_estimator(
            &paths,
            "mine.py",
            copilot_tools::test_support::ESTIMATOR,
        );
        let custom = json!({"algorithm": "custom", "dataset": "d", "estimator_file": "mine.py"});
        let plain = json!({"algorithm": "random_forest", "dataset": "d"});
        let gated =
            |mode, args: &Value| requires_approval(mode, "train_ml_model", args, &state, &paths);

        assert!(
            refused_in_ask("train_ml_model", &custom, &state, &paths),
            "Ask refuses custom training"
        );
        assert!(
            refused_in_ask("train_ml_model", &plain, &state, &paths),
            "Ask refuses all training"
        );
        assert!(gated(ChatMode::Review, &custom));
        assert!(
            gated(ChatMode::Agent, &custom),
            "Agent mode asks before running Python"
        );
        assert!(
            !gated(ChatMode::Agent, &plain),
            "ordinary paper research runs freely in Agent mode"
        );
        assert!(gated(ChatMode::Review, &plain));
    }

    #[test]
    fn a_restore_of_a_live_automation_is_flagged_however_the_kind_is_spaced() {
        let lookup = |_: &str| Some("zerodha".to_string());
        for kind in ["automation", " automation ", "automation\n"] {
            assert!(
                live_involved("ledger_restore", &json!({"kind": kind, "id": "a"}), &lookup),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn ask_mode_is_not_offered_the_backtest_it_could_not_run() {
        let all = serde_json::json!([{"function": {"name": "run_backtest"}}, {"function": {"name": "get_quote"}}]);
        let ask = tools_for_mode(all, ChatMode::Ask);
        assert_eq!(
            ask,
            serde_json::json!([{"function": {"name": "get_quote"}}])
        );
    }

    #[tokio::test]
    async fn a_short_automation_needs_approval_in_every_non_ask_mode_on_a_live_broker() {
        let (state, paths) = copilot_tools::test_support::state("mode-short").await;
        let live = json!({"name": "m", "symbol": "TCS.NS", "model_id": "m1", "allow_short": true, "broker_id": "zerodha"});
        let paper = json!({"name": "m", "symbol": "TCS.NS", "model_id": "m1", "allow_short": true});
        for mode in [ChatMode::Review, ChatMode::Agent] {
            assert!(
                requires_approval(mode, "create_automation", &live, &state, &paths),
                "{mode:?} live short"
            );
        }
        // Paper: Review asks as for every write; Agent runs paper actions on its own.
        assert!(requires_approval(
            ChatMode::Review,
            "create_automation",
            &paper,
            &state,
            &paths
        ));
        assert!(!requires_approval(
            ChatMode::Agent,
            "create_automation",
            &paper,
            &state,
            &paths
        ));
        assert!(refused_in_ask("create_automation", &live, &state, &paths));
        assert!(refused_in_ask("create_automation", &paper, &state, &paths));
    }
}
