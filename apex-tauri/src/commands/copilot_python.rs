//! Python the Copilot asks to run needs the user's approval of exactly that code, in every mode.
//!
//! Anything a user or the Copilot can edit counts: notebook cells, strategy files, custom
//! estimator files and the copy of one saved with a trained model. [`plan`] reads that code once,
//! builds the approval card from what it read, and [`execute`] runs those same bytes (or has the
//! Python side refuse other ones), so nothing can be swapped between the card and the run.
//!
//! An approval is single use, expires after [`APPROVAL_TTL`], and is part of a key that holds the
//! arguments and a fingerprint of the code. A request whose code has changed voids the approval.
//!
//! Design: `docs/superpowers/specs/2026-12-05-copilot-python-approval-design.md`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use apex_core::application::automation::AutomationRule;
use serde::Serialize;
use serde_json::{json, Value};

use super::python_runtime::RuntimePaths;
use super::{ml, ml_estimators, notebook, strategy};
use crate::ledger::{Kind, Ledger};
use crate::state::AppState;

/// How long the user has to answer a request, and then how long the answer holds.
pub const APPROVAL_TTL: Duration = Duration::from_secs(10 * 60);

/// More code than this is not put on a card. It is refused rather than shown in part.
pub const MAX_REVIEW_BYTES: usize = 400_000;

/// Marks the key of a call whose approval covers code.
pub const KEY_MARK: &str = "#python=";

/// Why a call that runs Python does nothing when it arrives without the approved code.
pub const NEEDS_APPROVAL: &str =
    "This runs Python, so it needs the user's approval of the code. Nothing ran.";

/// One piece of code on an approval card, shown in full.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApprovalCodeDto {
    pub label: String,
    pub text: String,
    pub lines: usize,
}

/// What an approved call runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Pinned {
    /// The cells of a notebook up to one cell, joined.
    Notebook { cell_id: String, script: String },
    /// The source of a strategy file, for a backtest or a session.
    Strategy { source: String },
    /// A custom estimator file: the trainer refuses any other content.
    Estimator { sha256: String },
    /// A trained custom model: the predictor refuses any other artifact or estimator copy.
    Model(ml::ModelPin),
    /// A change after which the scheduler runs a model's code. The call itself runs nothing.
    Scheduled,
}

/// A call that runs Python: what to show, what to run and what the approval is bound to.
#[derive(Debug, Clone)]
pub struct CodeRun {
    /// One or two sentences for the card.
    pub summary: String,
    pub code: Vec<ApprovalCodeDto>,
    pub pinned: Pinned,
    pub fingerprint: String,
}

impl CodeRun {
    /// `base` is the key of the call and its arguments.
    pub fn key(&self, base: &str) -> String {
        format!("{base}{KEY_MARK}{}", self.fingerprint)
    }
}

// ── What a call would run ────────────────────────────────────────────

fn text<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    text(args, key).ok_or_else(|| format!("missing `{key}`"))
}

/// The code this call would run, or `None` when it runs no Python a user can edit. An error means
/// it would run code that cannot be shown, so it is neither asked for nor run.
pub fn plan(
    name: &str,
    args: &Value,
    state: &AppState,
    paths: &RuntimePaths,
) -> Option<Result<CodeRun, String>> {
    match name {
        "run_notebook_cell" => Some(notebook_run(args, paths)),
        "run_backtest" => Some(strategy_run(name, args, paths)),
        "start_strategy" => Some(strategy_run(name, args, paths)),
        "train_ml_model" if args.get("algorithm").and_then(Value::as_str) == Some("custom") => {
            Some(estimator_run(args, paths))
        }
        "get_model_signal" => {
            let model = text(args, "model_id")?;
            model_run(paths, model, |_| {
                format!("Scores model {model}, which runs the Python it was trained with.")
            })
        }
        "create_automation" => {
            let model = text(args, "model_id")?;
            model_run(paths, model, |_| {
                format!(
                    "Creates a rule that scores model {model} on a schedule. Every run of the rule \
                     runs the Python the model was trained with, without asking again."
                )
            })
            .map(|run| run.map(later))
        }
        "set_automation_enabled" => {
            if args.get("enabled").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            let rule = state.automations.get(text(args, "id")?)?;
            // A rule that is on already changes nothing; a live one is the owner's to switch on.
            if rule.enabled || rule.is_live() {
                return None;
            }
            scheduled(paths, &rule, "Switches on")
        }
        "ledger_restore" => restore_run(args, state, paths),
        _ => None,
    }
}

fn notebook_run(args: &Value, paths: &RuntimePaths) -> Result<CodeRun, String> {
    let path = required(args, "path")?.trim();
    let cell_id = required(args, "cell_id")?.trim();
    let document = notebook::load_for_run(paths, path)?;
    let script = notebook::cell_script(&document.cells, cell_id)?;
    build(
        format!(
            "Runs this Python on your computer with your full file access: the code cells of {} up \
             to the chosen one.",
            document.path
        ),
        vec![(
            format!("{} up to cell {cell_id}", document.path),
            script.clone(),
        )],
        Pinned::Notebook {
            cell_id: cell_id.to_string(),
            script,
        },
        &[],
    )
}

fn strategy_run(name: &str, args: &Value, paths: &RuntimePaths) -> Result<CodeRun, String> {
    let path = required(args, "path")?;
    let full = strategy::normalize_strategy_path(path, paths)?;
    let source = read_code(&full, path)?;
    let id = strategy::strategy_id(paths, &full);
    let summary = if name == "start_strategy" {
        format!(
            "Starts a session that runs this Python on your computer with your full file access, \
             until it is stopped or for up to {} minutes.",
            args.get("duration_minutes")
                .and_then(Value::as_u64)
                .unwrap_or(30)
        )
    } else if args.get("allow_short").and_then(Value::as_bool) == Some(true) {
        "Backtests, with short selling allowed, by running this Python on your computer with your \
         full file access."
            .to_string()
    } else {
        "Backtests by running this Python on your computer with your full file access.".to_string()
    };
    build(
        summary,
        vec![(id, source.clone())],
        Pinned::Strategy { source },
        &[],
    )
}

fn estimator_run(args: &Value, paths: &RuntimePaths) -> Result<CodeRun, String> {
    let name = required(args, "estimator_file")?;
    let full = ml_estimators::resolve_for_training(paths.work_root(), name)?;
    let source = read_code(&full, name)?;
    let sha256 = Ledger::sha256_hex(source.as_bytes());
    build(
        "Trains by running this Python on your computer with your full file access. A copy is kept \
         with the model and runs again whenever the model scores."
            .to_string(),
        vec![(format!("estimators/{name}"), source)],
        Pinned::Estimator { sha256 },
        &[],
    )
}

/// A run of a model's own Python: `None` for a model without any.
fn model_run(
    paths: &RuntimePaths,
    model_id: &str,
    summary: impl FnOnce(&ml::ModelCode) -> String,
) -> Option<Result<CodeRun, String>> {
    match ml::custom_model_code(paths.models_dir(), model_id) {
        Ok(None) => None,
        Ok(Some(model)) => Some(from_model(summary(&model), model, &[])),
        Err(error) => Some(Err(error)),
    }
}

/// The same approval for a call after which the scheduler runs the code.
fn later(mut run: CodeRun) -> CodeRun {
    run.pinned = Pinned::Scheduled;
    run
}

fn from_model(summary: String, model: ml::ModelCode, bound: &[&str]) -> Result<CodeRun, String> {
    let source = decode(&model.estimator, &model.label)?;
    let mut parts = vec![
        model.pin.model_sha256.clone(),
        model.metadata_sha256.clone(),
    ];
    parts.extend(bound.iter().map(|s| s.to_string()));
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    build(
        format!(
            "{summary} The model file (sha256 {}) was written by this code.",
            &model.pin.model_sha256[..12]
        ),
        vec![(model.label.clone(), source)],
        Pinned::Model(model.pin),
        &parts,
    )
}

/// Switching a rule on (or bringing one back switched on) when its model carries its own Python.
fn scheduled(
    paths: &RuntimePaths,
    rule: &AutomationRule,
    verb: &str,
) -> Option<Result<CodeRun, String>> {
    let model = match ml::custom_model_code(paths.models_dir(), &rule.model_id) {
        Ok(None) => return None,
        Ok(Some(model)) => model,
        Err(error) => return Some(Err(error)),
    };
    let summary = format!(
        "{verb} automation `{}`, which scores model {} every {}s on {}. Every run runs the Python \
         the model was trained with, without asking again.",
        rule.name, rule.model_id, rule.interval_secs, rule.symbol
    );
    Some(from_model(summary, model, &[&rule.definition()]).map(later))
}

/// Whether `rule` would load the files of `model_id`. Case is ignored, as macOS and Windows
/// ignore it in the file names.
fn names_model(rule: &AutomationRule, model_id: &str) -> bool {
    rule.model_id.eq_ignore_ascii_case(model_id)
}

/// Restores that leave the scheduler with a model's Python to run.
fn restore_run(
    args: &Value,
    state: &AppState,
    paths: &RuntimePaths,
) -> Option<Result<CodeRun, String>> {
    // The same parser the restore uses, so no spelling reaches the restore without this check.
    let kind: Kind = text(args, "kind")?.trim().parse().ok()?;
    let id = text(args, "id")?;
    let version = u32::try_from(args.get("version").and_then(Value::as_u64)?).ok()?;
    match kind {
        Kind::Automation => {
            let ledger = match super::versioned_files::ledger() {
                Ok(ledger) => ledger,
                Err(error) => return Some(Err(error)),
            };
            // A version that cannot be read restores nothing: the restore itself says why.
            let bytes = ledger.content(Kind::Automation, id, version).ok()?;
            let rule: AutomationRule = serde_json::from_slice(&bytes).ok()?;
            // A live rule is never switched on by a restore.
            if !rule.enabled || rule.is_live() {
                return None;
            }
            scheduled(paths, &rule, "Brings back, switched on,")
        }
        Kind::Model => {
            let users: Vec<AutomationRule> = state
                .automations
                .list()
                .into_iter()
                .filter(|rule| rule.enabled && names_model(rule, id))
                .collect();
            if users.is_empty() {
                return None;
            }
            let model = match ml::restored_model_code(paths.models_dir(), id, version) {
                Ok(None) => return None,
                Ok(Some(model)) => model,
                Err(error) => return Some(Err(error)),
            };
            let names: Vec<&str> = users.iter().map(|r| r.name.as_str()).collect();
            let definitions: Vec<String> = users.iter().map(|r| r.definition()).collect();
            let mut bound: Vec<&str> = definitions.iter().map(String::as_str).collect();
            bound.sort_unstable();
            let summary = format!(
                "Restores model {id}, which these automations that are on then run without asking \
                 again: {}.",
                names.join(", ")
            );
            Some(from_model(summary, model, &bound).map(later))
        }
        _ => None,
    }
}

// ── Reading and showing code ─────────────────────────────────────────

fn read_code(path: &std::path::Path, label: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {label}: {e}"))?;
    decode(&bytes, label)
}

/// The text Python would run. Refused when the card could not show it faithfully.
fn decode(bytes: &[u8], label: &str) -> Result<String, String> {
    if bytes.len() > MAX_REVIEW_BYTES {
        return Err(too_large(label));
    }
    let source = std::str::from_utf8(bytes).map_err(|_| {
        format!("{label} is not UTF-8 text, so its code cannot be shown. Nothing ran.")
    })?;
    check_encoding(without_mark(source), label)?;
    // Kept byte for byte: the run is checked against the file's hash.
    Ok(source.to_string())
}

/// `source` without a leading byte order mark, which Python does not see.
fn without_mark(source: &str) -> &str {
    source.strip_prefix('\u{feff}').unwrap_or(source)
}

fn too_large(label: &str) -> String {
    format!(
        "{label} is too long to show for approval (the limit is {} KB), so the Copilot cannot run \
         it. Run it yourself.",
        MAX_REVIEW_BYTES / 1000
    )
}

/// A coding comment makes Python read the bytes as something other than what is shown (with
/// `raw_unicode_escape`, text in a comment becomes code).
fn check_encoding(source: &str, label: &str) -> Result<(), String> {
    for line in source.split(['\n', '\r']).filter(|l| !l.is_empty()).take(2) {
        let line = line.trim_start_matches([' ', '\t', '\u{c}']);
        if !line.starts_with('#') {
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find("coding") {
            rest = &rest[at + "coding".len()..];
            let Some(value) = rest.strip_prefix([':', '=']) else {
                continue;
            };
            let name: String = value
                .trim_start_matches([' ', '\t'])
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect::<String>()
                .to_ascii_lowercase()
                .replace('_', "-");
            if name.is_empty()
                || matches!(name.as_str(), "utf-8" | "utf8" | "ascii" | "us-ascii")
                || name.starts_with("utf-8-")
            {
                continue;
            }
            return Err(format!(
                "{label} declares the encoding `{name}`, so what Python would run can differ from \
                 what can be shown. Nothing ran."
            ));
        }
    }
    Ok(())
}

/// Characters that are invisible or reorder the text around them.
fn hides(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}')
}

/// `source` as it can be read: line ends as Python takes them, hidden characters spelled out.
pub fn readable(source: &str) -> (String, usize) {
    let unix = without_mark(source)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut out = String::with_capacity(unix.len());
    let mut hidden = 0;
    for c in unix.chars() {
        if hides(c) {
            hidden += 1;
            out.push_str(&format!("\u{27e8}U+{:04X}\u{27e9}", c as u32));
        } else {
            out.push(c);
        }
    }
    (out, hidden)
}

fn build(
    mut summary: String,
    files: Vec<(String, String)>,
    pinned: Pinned,
    bound: &[&str],
) -> Result<CodeRun, String> {
    let total: usize = files.iter().map(|(_, source)| source.len()).sum();
    if total > MAX_REVIEW_BYTES {
        return Err(too_large(&files[0].0));
    }
    let mut hashed: Vec<Value> = files
        .iter()
        .map(|(label, source)| json!([label, Ledger::sha256_hex(source.as_bytes())]))
        .collect();
    hashed.extend(bound.iter().map(|s| json!(s)));
    let fingerprint = Ledger::sha256_hex(Value::Array(hashed).to_string().as_bytes());

    let mut hidden = 0;
    let code = files
        .into_iter()
        .map(|(label, source)| {
            let (text, count) = readable(&source);
            hidden += count;
            ApprovalCodeDto {
                label: format!(
                    "{} (sha256 {})",
                    readable(&label).0,
                    &Ledger::sha256_hex(source.as_bytes())[..12]
                ),
                lines: text.lines().count(),
                text,
            }
        })
        .collect();
    if hidden > 0 {
        summary.push_str(&format!(
            " Warning: {hidden} invisible or text-reordering character(s) are spelled out as \
             \u{27e8}U+....\u{27e9}."
        ));
    }
    Ok(CodeRun {
        summary,
        code,
        pinned,
        fingerprint,
    })
}

// ── Requests and approvals ───────────────────────────────────────────

/// An approval request for code that has been put to the user.
#[derive(Debug, Clone)]
pub struct CodeRequest {
    asked: Instant,
    approved: Option<Instant>,
}

impl CodeRequest {
    fn live(&self) -> bool {
        self.approved.unwrap_or(self.asked).elapsed() < APPROVAL_TTL
    }
}

fn requests(state: &AppState) -> std::sync::MutexGuard<'_, HashMap<String, CodeRequest>> {
    state
        .copilot_code_requests
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn approvals(state: &AppState) -> std::sync::MutexGuard<'_, std::collections::HashSet<String>> {
    state
        .copilot_approvals
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Record that `key` (of `turn`) was put to the user. Any approval of the same call over other
/// code is void: returns whether there was one, so the card can say why it is asking again.
pub fn ask(state: &AppState, key: &str) -> bool {
    let mut requests = requests(state);
    let mut approvals = approvals(state);
    let (call, turn) = split_key(key);
    let stale: Vec<String> = requests
        .keys()
        .filter(|other| other.as_str() != key && split_key(other) == (call, turn))
        .cloned()
        .collect();
    let mut voided = false;
    for other in stale {
        voided |= requests
            .remove(&other)
            .is_some_and(|r| r.approved.is_some());
        approvals.remove(&other);
    }
    approvals.remove(key);
    requests.insert(
        key.to_string(),
        CodeRequest {
            asked: Instant::now(),
            approved: None,
        },
    );
    voided
}

/// The call (name and arguments) and the turn a code key belongs to.
fn split_key(key: &str) -> (&str, &str) {
    // The mark and what follows it are ours, so the last one is the real one even if an argument
    // holds the same text.
    let Some((call, rest)) = key.rsplit_once(KEY_MARK) else {
        return (key, "");
    };
    let turn = rest.split_once("@@").map_or("", |(_, turn)| turn);
    (call, turn)
}

/// Approve pending calls. A key that covers code is only good if that request was put to the user
/// and has not expired; one that is not refuses the whole approval.
pub fn approve(state: &AppState, keys: Vec<String>) -> Result<usize, String> {
    let mut requests = requests(state);
    let covers_code = |key: &str| key.contains(KEY_MARK);
    if keys
        .iter()
        .any(|k| covers_code(k) && !requests.get(k).is_some_and(CodeRequest::live))
    {
        return Err(
            "That request to run Python has expired or is no longer open, so nothing was approved. \
             Ask again to review the code."
                .to_string(),
        );
    }
    let count = keys.len();
    let mut approvals = approvals(state);
    for key in keys {
        if let Some(request) = requests.get_mut(&key) {
            request.approved = Some(Instant::now());
        }
        approvals.insert(key);
    }
    Ok(count)
}

/// Whether the user approved exactly this call and the approval still holds.
pub fn is_approved(state: &AppState, key: &str) -> bool {
    let live = requests(state)
        .get(key)
        .is_some_and(|r| r.approved.is_some() && r.live());
    live && approvals(state).contains(key)
}

/// Use up an approval, before running: it is good for one execution.
pub fn consume(state: &AppState, key: &str) {
    requests(state).remove(key);
    approvals(state).remove(key);
}

/// Forget the requests of a turn long past.
pub fn forget_turn(state: &AppState, suffix: &str) {
    requests(state).retain(|key, _| !key.ends_with(suffix));
}

/// Make every request and approval `by` older.
#[cfg(test)]
pub fn age(state: &AppState, by: Duration) {
    let older = |at: Instant| at.checked_sub(by).expect("the clock reaches back that far");
    for request in requests(state).values_mut() {
        request.asked = older(request.asked);
        request.approved = request.approved.map(older);
    }
}

// ── Running an approved call ─────────────────────────────────────────

/// Run an approved call with the code the approval covers.
pub async fn execute(
    run: &CodeRun,
    name: &str,
    args: &Value,
    state: &AppState,
    models: &ml::ModelRegistry,
    paths: &RuntimePaths,
) -> Result<Value, String> {
    match &run.pinned {
        Pinned::Notebook { cell_id, script } => {
            super::copilot_more::run_approved_cell(cell_id, script, paths).await
        }
        Pinned::Strategy { source } if name == "run_backtest" => {
            super::copilot::run_backtest(args, state, paths, source).await
        }
        Pinned::Strategy { source } => {
            super::copilot_tools::start_strategy(args, state, paths, source.clone())
        }
        Pinned::Estimator { sha256 } => {
            let out = super::copilot::train(args, state, models, paths, Some(sha256)).await?;
            Ok(after_custom_training(out, state))
        }
        Pinned::Model(pin) => {
            super::copilot::model_signal(args, state, models, paths, Some(pin)).await
        }
        Pinned::Scheduled => super::copilot::exec_tool(name, args, state, models, paths).await,
    }
}

/// A rule that named the new model before it existed would start running the model's Python without
/// the user having agreed to that, so it is switched off.
pub fn after_custom_training(mut out: Value, state: &AppState) -> Value {
    let Some(model_id) = out
        .get("model_id")
        .and_then(Value::as_str)
        .map(String::from)
    else {
        return out;
    };
    let waiting: Vec<AutomationRule> = state
        .automations
        .list()
        .into_iter()
        .filter(|rule| rule.enabled && names_model(rule, &model_id))
        .collect();
    let mut off = Vec::new();
    for rule in waiting {
        // Switching off is never refused.
        let switched = apex_core::application::automation::with_actor("copilot", || {
            state.automations.set_enabled(&rule.id, false)
        });
        if matches!(switched, Ok(true)) {
            off.push(rule.name);
        }
    }
    if !off.is_empty() {
        out["automations_switched_off"] = json!(off);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declared_encoding_other_than_utf8_is_refused() {
        for bad in [
            "# coding: raw_unicode_escape\nx = 1\n",
            "#!/usr/bin/env python\n# -*- coding: utf-7 -*-\n",
            "  # vim: set fileencoding=latin-1 :\n",
            "# coding=rot13\r x\r",
        ] {
            assert!(check_encoding(bad, "f").is_err(), "{bad:?}");
        }
        for good in [
            "# coding: utf-8\n",
            "# -*- coding: UTF_8 -*-\n",
            "# -*- coding: utf-8-unix -*-\n",
            "x = 'coding: rot13'\n",
            "# a note about coding\nx = 1\n",
            "a = 1\nb = 2\n# coding: rot13\n",
        ] {
            assert!(check_encoding(good, "f").is_ok(), "{good:?}");
        }
    }

    #[test]
    fn hidden_characters_are_spelled_out_and_line_ends_follow_python() {
        let (text, hidden) = readable("a\r\n# x\rimport os\n\tb\u{202e}c\u{200b}\u{0}");
        assert_eq!(
            text,
            "a\n# x\nimport os\n\tb\u{27e8}U+202E\u{27e9}c\u{27e8}U+200B\u{27e9}\u{27e8}U+0000\u{27e9}"
        );
        assert_eq!(hidden, 3);
    }

    #[test]
    fn the_turn_and_call_of_a_key_survive_the_mark_appearing_in_an_argument() {
        let key = "t:{\"a\":\"#python=zz@@no\"}#python=abc@@turn";
        assert_eq!(split_key(key), ("t:{\"a\":\"#python=zz@@no\"}", "turn"));
    }
}
