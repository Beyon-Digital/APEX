//! Authored Python callbacks for historical replay and bounded paper sessions.
use super::versioned_files::{self, Provenance};
use super::{python_runtime, strategy::normalize_strategy_path};
use crate::state::{AppState, SendFailure, Standing};
use apex_core::application::holding::Holding;
use apex_core::domain::models::*;
use apex_core::ports::execution::ExecutionPort;
use chrono::Utc;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{Mutex, OnceLock},
};
use tauri::{Emitter, Manager};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::watch,
};

pub struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}
impl Worker {
    /// With `approved` (the source of a run approved from a card), the worker imports only
    /// APEX's own Python and installed packages besides that source.
    pub async fn spawn(
        paths: &python_runtime::RuntimePaths,
        approved: Option<&str>,
    ) -> Result<Self, String> {
        let python =
            python_runtime::resolve_python_executable(paths, "APEX_STRATEGY_PYTHON_PATH", &[])?;
        let mut command = Command::new(&python);
        python_runtime::apply_python_env(&mut command, paths, &python)?;
        if approved.is_some() {
            python_runtime::import_only_shipped(&mut command, paths);
        }
        let mut child = command
            .current_dir(paths.work_root())
            .arg("-m")
            .arg("runtime.event_bridge")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Failed to start Python with {}: {e}", python.display()))?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        })
    }
    pub async fn request(&mut self, value: Value) -> Result<Value, String> {
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            self.input
                .write_all(format!("{}\n", value).as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            self.input.flush().await.map_err(|e| e.to_string())?;
            let mut line = String::new();
            let read = self
                .output
                .read_line(&mut line)
                .await
                .map_err(|e| e.to_string())?;
            parse_reply(read, &line)
        })
        .await
        .map_err(|_| "Strategy callback timed out after 15 seconds".to_string())?
    }
    pub async fn finish(&mut self) {
        let _ = self.request(json!({"op":"stop"})).await;
        let _ = self.child.kill().await;
    }
}

/// The first request to a worker. With `approved`, that source is the strategy and the file at
/// `full_path` is not read.
pub fn init_request(full_path: &std::path::Path, params: Value, approved: Option<&str>) -> Value {
    let mut request = json!({"op":"init","path":full_path,"params":params});
    if let Some(source) = approved {
        request["source"] = json!(source);
    }
    request
}

/// Nothing runs unless the strategy file, and the version recorded for the run, still hold exactly
/// the source the user approved.
pub fn check_approved(
    full_path: &std::path::Path,
    approved: &str,
    provenance: Option<&Provenance>,
) -> Result<(), String> {
    let hash = crate::ledger::Ledger::sha256_hex(approved.as_bytes());
    let on_disk = std::fs::read(full_path)
        .map(|bytes| crate::ledger::Ledger::sha256_hex(&bytes))
        .ok();
    if on_disk.as_deref() != Some(hash.as_str()) || provenance.is_some_and(|p| p.hash != hash) {
        return Err(
            "The strategy changed after it was approved, so nothing ran. Review it again."
                .to_string(),
        );
    }
    Ok(())
}

/// One reply line from the worker; `read` is the number of bytes it came with.
fn parse_reply(read: usize, line: &str) -> Result<Value, String> {
    if read == 0 {
        return Err("The strategy worker exited unexpectedly. Check the log output.".into());
    }
    let result: Value =
        serde_json::from_str(line).map_err(|e| format!("Strategy worker response: {e}"))?;
    if let Some(error) = result.get("error") {
        return Err(error.as_str().unwrap_or("Strategy failed").to_string());
    }
    Ok(result)
}

fn accepts_quote(
    now: chrono::DateTime<Utc>,
    previous: Option<chrono::DateTime<Utc>>,
    next: chrono::DateTime<Utc>,
) -> bool {
    let age = now.signed_duration_since(next).num_seconds();
    (-5..=30).contains(&age) && previous.map(|last| next > last).unwrap_or(true)
}

pub fn bar_request(bar: &OHLCV, timeframe: &str) -> Value {
    let canonical = match timeframe {
        "d1" => "1d",
        "w1" => "1w",
        "m1" => "1m",
        "m5" => "5m",
        "m15" => "15m",
        "h1" => "1h",
        "h4" => "4h",
        value => value,
    };
    json!({"op":"bar", "bar": {"symbol":bar.symbol.0, "timeframe":canonical,
        "open":bar.open,"high":bar.high,"low":bar.low,"close":bar.close,"volume":bar.volume,
        "timestamp_ns":bar.time.timestamp_millis()*1_000_000}})
}

type Sessions = Mutex<HashMap<String, watch::Sender<bool>>>;
static SESSIONS: OnceLock<Sessions> = OnceLock::new();
fn sessions() -> &'static Sessions {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The strategy a session key names, spelled as the ledger knows it.
fn session_strategy(paths: &python_runtime::RuntimePaths, key: &str) -> String {
    normalize_strategy_path(key, paths)
        .map(|full| super::strategy::strategy_id(paths, &full))
        .unwrap_or_else(|_| super::copilot_tools::audit::strategy_target(key))
}

/// Run `op` on strategy files only while none of `ids` has a session, starting and stopping ones
/// included. No session can start while it runs. `doing` names the refused action ("delete").
pub(crate) fn while_not_running<T>(
    paths: &python_runtime::RuntimePaths,
    ids: &[&str],
    doing: &str,
    op: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    // Read first: registering a session locks the details before the sessions.
    let brokers: HashMap<String, String> = session_details()
        .into_iter()
        .map(|s| (s.path, s.broker_id))
        .collect();
    let map = sessions().lock().map_err(|e| e.to_string())?;
    for key in map.keys().filter(|k| !k.starts_with("symbol:")) {
        let id = session_strategy(paths, key);
        if ids.contains(&id.as_str()) {
            let on = brokers
                .get(key)
                .map(|b| format!(" on {b}"))
                .unwrap_or_default();
            return Err(format!(
                "{id} has a running session{on}. Stop it and wait for it to finish, then {doing} it."
            ));
        }
    }
    op()
}

/// Act as a session of `key` until dropped.
#[cfg(test)]
pub(crate) fn pretend_running(key: &str) -> impl Drop {
    struct Running(String);
    impl Drop for Running {
        fn drop(&mut self) {
            if let Ok(mut map) = sessions().lock() {
                map.remove(&self.0);
            }
        }
    }
    let (tx, _) = watch::channel(false);
    sessions().lock().unwrap().insert(key.to_string(), tx);
    Running(key.to_string())
}

// The summaries a session writes to the activity log. The strategy page reads the broker back from
// them (see [`broker_in_summary`]), so they are written in one place.

pub(crate) fn started_summary(
    path: &str,
    symbol: &str,
    timeframe: &str,
    broker_id: &str,
    quantity: f64,
) -> String {
    let label = if broker_id == "paper" {
        "PAPER"
    } else {
        "LIVE"
    };
    format!("Started {path}: {symbol} {timeframe} on {broker_id} ({label}), quantity {quantity}")
}

fn stopped_summary(path: &str, symbol: &str, broker_id: &str, orders: u32) -> String {
    format!("Stopped {path} ({symbol} on {broker_id}, {orders} orders)")
}

fn failed_summary(path: &str, symbol: &str, broker_id: &str) -> String {
    format!("Session of {path} ended with an error ({symbol} on {broker_id})")
}

fn not_started_summary(path: &str, broker_id: &str) -> String {
    format!("Could not start {path} on {broker_id}")
}

/// The broker a `strategy.start` or `strategy.stop` summary names, if it names one.
pub(crate) fn broker_in_summary(action: &str, summary: &str) -> Option<String> {
    if !matches!(action, "strategy.start" | "strategy.stop") {
        return None;
    }
    let (_, rest) = summary.rsplit_once(" on ")?;
    let broker: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    (!broker.is_empty()).then_some(broker)
}

/// Snapshot of a strategy session, for the UI and the AI copilot.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionInfo {
    pub path: String,
    pub symbol: String,
    pub timeframe: String,
    pub broker_id: String,
    pub quantity: f64,
    pub started_at: String,
    /// "starting" | "running" | "stopped" | "error"
    pub state: String,
    pub held: bool,
    pub bars_processed: u32,
    pub orders_placed: u32,
    pub last_error: Option<String>,
    /// Newest last. Capped so a long session cannot grow without bound.
    pub recent_logs: Vec<String>,
    /// The audit-ledger version and content hash of the strategy file this session runs (absent
    /// when it could not be resolved, which is only allowed for paper sessions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy_version: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy_hash: Option<String>,
}

const MAX_RECENT_LOGS: usize = 60;
const MAX_FINISHED_SESSIONS: usize = 20;

static INFO: OnceLock<Mutex<HashMap<String, SessionInfo>>> = OnceLock::new();
fn info_map() -> &'static Mutex<HashMap<String, SessionInfo>> {
    INFO.get_or_init(|| Mutex::new(HashMap::new()))
}

fn update_info(path: &str, f: impl FnOnce(&mut SessionInfo)) {
    if let Ok(mut map) = info_map().lock() {
        if let Some(info) = map.get_mut(path) {
            f(info);
        }
    }
}

/// Record a log line and push it to the UI as it happens.
fn note(app: &tauri::AppHandle, path: &str, line: impl Into<String>) {
    let line = line.into();
    update_info(path, |info| {
        info.recent_logs.push(line.clone());
        if info.recent_logs.len() > MAX_RECENT_LOGS {
            let excess = info.recent_logs.len() - MAX_RECENT_LOGS;
            info.recent_logs.drain(..excess);
        }
    });
    let _ = app.emit("strategy-output", json!({"path": path, "line": line}));
}

/// The strategy version the latest session of `path` was started with, if that session started at
/// or after `since` (an RFC 3339 UTC time), so an older run is never reported for a new one.
pub fn session_provenance(path: &str, since: &str) -> Option<Provenance> {
    let map = info_map().lock().ok()?;
    let info = map.get(path).filter(|i| i.started_at.as_str() >= since)?;
    Some(Provenance {
        version: info.strategy_version?,
        hash: info.strategy_hash.clone()?,
    })
}

/// Pin the strategy file a session is about to run: any unsaved external edit becomes a version
/// first, then the head's version and hash are returned. A live session must trace to an exact
/// version, so it is refused when that cannot be established; a paper session proceeds without.
fn resolve_provenance(
    path: &str,
    paths: &python_runtime::RuntimePaths,
    live: bool,
) -> Result<Option<Provenance>, String> {
    let resolved = versioned_files::ledger()
        .and_then(|ledger| super::strategy::strategy_provenance(ledger, paths, path));
    match resolved {
        Ok(Some(p)) => Ok(Some(p)),
        Ok(None) if live => Err(format!("{path} is not in the audit ledger, so a live session cannot start; save the file in APEX first")),
        Ok(None) => Ok(None),
        Err(error) if live => Err(format!("Cannot record which version of {path} would trade, so the live session was not started: {error}")),
        Err(error) => {
            tracing::warn!(%path, %error, "paper session starts without a strategy version");
            Ok(None)
        }
    }
}

fn register_info(info: SessionInfo) {
    if let Ok(mut map) = info_map().lock() {
        map.insert(info.path.clone(), info);
        // Keep the newest finished sessions only.
        let active: std::collections::HashSet<String> = sessions()
            .lock()
            .map(|s| s.keys().cloned().collect())
            .unwrap_or_default();
        let mut finished: Vec<(String, String)> = map
            .iter()
            .filter(|(k, _)| !active.contains(*k))
            .map(|(k, v)| (v.started_at.clone(), k.clone()))
            .collect();
        if finished.len() > MAX_FINISHED_SESSIONS {
            finished.sort();
            for (_, key) in finished.iter().take(finished.len() - MAX_FINISHED_SESSIONS) {
                map.remove(key);
            }
        }
    }
}

#[tauri::command]
pub async fn stop_strategy_file(path: String) -> Result<(), String> {
    let map = sessions().lock().map_err(|e| e.to_string())?;
    if let Some(tx) = map.get(&path) {
        let _ = tx.send(true);
    }
    Ok(())
}

/// Ask one running session to stop. Returns false if it is not running.
pub fn stop_session(path: &str) -> bool {
    match sessions().lock() {
        Ok(map) => match map.get(path) {
            Some(tx) => {
                let _ = tx.send(true);
                true
            }
            None => false,
        },
        Err(_) => false,
    }
}

/// Ask every running strategy session to stop (used by the kill switch).
/// Returns the paths that were signalled.
pub fn stop_all_sessions() -> Vec<String> {
    let Ok(map) = sessions().lock() else {
        return Vec::new();
    };
    map.iter()
        .filter(|(key, _)| !key.starts_with("symbol:"))
        .map(|(key, tx)| {
            let _ = tx.send(true);
            key.clone()
        })
        .collect()
}

/// Stop only the sessions that trade a live broker (used when the vault locks).
pub fn stop_live_sessions() -> Vec<String> {
    let live: Vec<String> = session_details()
        .into_iter()
        .filter(|s| s.broker_id != "paper" && (s.state == "running" || s.state == "starting"))
        .map(|s| s.path)
        .collect();
    for path in &live {
        stop_session(path);
    }
    live
}

/// Details of running and recently finished sessions, newest first.
pub fn session_details() -> Vec<SessionInfo> {
    let mut all: Vec<SessionInfo> = info_map()
        .lock()
        .map(|m| m.values().cloned().collect())
        .unwrap_or_default();
    all.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    all
}

/// Parsed, validated session parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionParams {
    pub broker_id: String,
    pub quantity: f64,
    pub duration_secs: u64,
}

pub fn parse_session_params(params: &Value) -> Result<SessionParams, String> {
    let broker_id = params
        .get("broker_id")
        .and_then(Value::as_str)
        .unwrap_or("paper")
        .to_string();
    crate::validation::validate_broker_id(&broker_id)?;
    let quantity = params
        .get("quantity")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    crate::validation::validate_quantity(quantity)?;
    let minutes = params
        .get("duration_minutes")
        .and_then(Value::as_u64)
        .unwrap_or(30);
    if !(1..=1440).contains(&minutes) {
        return Err("duration_minutes must be between 1 and 1440".into());
    }
    Ok(SessionParams {
        broker_id,
        quantity,
        duration_secs: minutes * 60,
    })
}

/// Run a session in the background and return immediately (used by the copilot).
pub fn start_background(
    app: &tauri::AppHandle,
    path: String,
    params: Value,
    actor: &'static str,
    approved: String,
) -> Result<(), String> {
    parse_session_params(&params)?;
    if sessions()
        .lock()
        .map_err(|e| e.to_string())?
        .contains_key(&path)
    {
        return Err(format!("{path} already has a running session"));
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let paths = app.state::<python_runtime::RuntimePaths>();
        if let Err(error) = run(
            &app,
            path.clone(),
            params,
            state.inner(),
            paths.inner(),
            actor,
            Some(approved),
        )
        .await
        {
            note(&app, &path, format!("Session ended with an error: {error}"));
        }
    });
    Ok(())
}

/// Run a session to the end and write its start and end to the activity log.
///
/// `actor` is who started it ("user" or "copilot"). A session that could not start records one
/// failed `strategy.start`; one that ran records `strategy.start` when it goes live and
/// `strategy.stop` when it ends. These are informational entries: the strategy file did not
/// change, so open panels are not told to reload.
pub async fn run(
    app: &tauri::AppHandle,
    path: String,
    params: Value,
    state: &AppState,
    paths: &python_runtime::RuntimePaths,
    actor: &str,
    approved: Option<String>,
) -> Result<Vec<String>, String> {
    let mut reached_running = false;
    let run_started = Utc::now().to_rfc3339();
    let result = run_session(
        app,
        path.clone(),
        params.clone(),
        state,
        paths,
        actor,
        approved,
        &mut reached_running,
    )
    .await;
    if reached_running {
        let info = info_map().lock().ok().and_then(|m| m.get(&path).cloned());
        let (symbol, broker, orders) = info
            .map(|i| (i.symbol, i.broker_id, i.orders_placed))
            .unwrap_or_else(|| ("?".into(), "paper".into(), 0));
        let provenance = session_provenance(&path, &run_started).map(|p| p.details("strategy"));
        let (summary, details) = match &result {
            Ok(_) => (stopped_summary(&path, &symbol, &broker, orders), provenance),
            Err(error) => (
                failed_summary(&path, &symbol, &broker),
                Some(match provenance {
                    Some(p) => format!("{error} | {p}"),
                    None => error.clone(),
                }),
            ),
        };
        crate::activity::record_info(
            state,
            actor,
            "strategy.stop",
            "strategy",
            &path,
            &summary,
            result.is_ok(),
            details,
        );
    } else if let Err(error) = &result {
        let broker = params
            .get("broker_id")
            .and_then(Value::as_str)
            .unwrap_or("paper");
        let summary = not_started_summary(&path, broker);
        crate::activity::record_info(
            state,
            actor,
            "strategy.start",
            "strategy",
            &path,
            &summary,
            false,
            Some(error.clone()),
        );
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_session(
    app: &tauri::AppHandle,
    path: String,
    params: Value,
    state: &AppState,
    paths: &python_runtime::RuntimePaths,
    actor: &str,
    approved: Option<String>,
    reached_running: &mut bool,
) -> Result<Vec<String>, String> {
    let session = parse_session_params(&params)?;
    if session.broker_id != "paper" {
        // Live sessions need the config opt-in and a connected broker. Arming,
        // quantity caps and the daily budget are enforced per order by the guard.
        super::automation::check_broker_allowed(state, &session.broker_id)?;
        let connected = state
            .broker_connection(&session.broker_id)
            .map(|c| c.authenticated && c.execution_available)
            .unwrap_or(false);
        if !connected {
            return Err(format!(
                "{} is not connected. Unlock the vault and log in under Settings > Adapters.",
                session.broker_id
            ));
        }
    }
    let full_path = normalize_strategy_path(&path, paths)?;
    let provenance = resolve_provenance(&path, paths, session.broker_id != "paper")?;
    if let Some(source) = &approved {
        check_approved(&full_path, source, provenance.as_ref())?;
    }
    let (tx, mut stop) = watch::channel(false);
    {
        let mut map = sessions().lock().map_err(|e| e.to_string())?;
        if map.contains_key(&path) {
            return Err("This strategy already has a running session".into());
        }
        // Checked under the same lock a rename or delete holds, so neither can slip in between.
        if !full_path.is_file() {
            return Err(format!("Strategy file not found: {path}"));
        }
        map.insert(path.clone(), tx);
    }
    let result = run_inner(
        app,
        &path,
        full_path,
        params,
        &session,
        state,
        paths,
        &mut stop,
        actor,
        reached_running,
        provenance,
        approved,
    )
    .await;
    sessions().lock().map_err(|e| e.to_string())?.remove(&path);
    update_info(&path, |info| {
        info.state = if result.is_ok() { "stopped" } else { "error" }.into();
        if let Err(error) = &result {
            info.last_error = Some(error.clone());
        }
    });
    result
}

/// Whether an order is still working at the broker.
fn is_working(status: &OrderStatus) -> bool {
    matches!(
        status,
        OrderStatus::Pending | OrderStatus::Open | OrderStatus::PartiallyFilled
    )
}

fn tracked_status(state: &AppState, id: &OrderId) -> Option<OrderStatus> {
    state
        .otm
        .open_orders()
        .into_iter()
        .find(|o| &o.id == id)
        .map(|o| o.status)
}

/// Who produced this session's orders, for the audit trail: the strategy's ledger id with the
/// version and content hash the session PINNED when it started (the Python worker loaded exactly
/// that code). It is never looked up again at order time: a newer version saved while the session
/// runs must not take the credit for trades the older code made.
pub(crate) fn pinned_strategy_source(
    paths: &python_runtime::RuntimePaths,
    full_path: &std::path::Path,
    provenance: Option<&Provenance>,
) -> crate::order_audit::OrderSource {
    crate::order_audit::OrderSource {
        kind: "strategy".into(),
        // The canonical ledger id ("strategies/foo.py"), whatever spelling the session was started with.
        id: super::strategy::strategy_id(paths, full_path),
        version: provenance.map(|p| p.version),
        hash: provenance.map(|p| p.hash.clone()),
        ..Default::default()
    }
}

/// Cancel an order the session left working, as the strategy (not as "unattributed").
pub(crate) async fn cancel_working_order(
    state: &AppState,
    id: &OrderId,
    broker_id: &str,
    source: &crate::order_audit::OrderSource,
) -> Result<(), String> {
    let ctx = crate::order_audit::AuditContext::new("strategy", Some(source.clone()));
    state
        .otm
        .cancel_order_with(id, broker_id, ctx)
        .await
        .map_err(|e| e.to_string())
}

/// Wait briefly for an order to reach a final state, and say where it got to.
async fn wait_for_end(state: &AppState, id: &OrderId, polls: u32) -> OrderStatus {
    let mut status = OrderStatus::Pending;
    for poll in 0..polls {
        if let Some(found) = tracked_status(state, id) {
            status = found;
            if !is_working(&status) {
                break;
            }
        }
        if poll + 1 < polls {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    }
    status
}

/// Submit through the live-trading guard and wait briefly for a final status. `source` is the
/// session's pinned strategy version (see [`pinned_strategy_source`]).
pub(crate) async fn submit_and_wait(
    state: &AppState,
    broker_id: &str,
    order: NewOrderRequest,
    source: &crate::order_audit::OrderSource,
    polls: u32,
) -> Result<(OrderId, OrderStatus), SendFailure> {
    let id = state
        .send_order(
            order,
            broker_id,
            crate::state::LiveAuth::Unattended,
            Some(source.clone()),
        )
        .await?;
    let status = wait_for_end(state, &id, polls).await;
    Ok((id, status))
}

/// The trading side of one session: what its signals send and what its end closes. It opens with
/// ordinary orders and closes only what they filled, with reduce-only closes.
pub(crate) struct SessionTrader {
    path: String,
    symbol: String,
    broker_id: String,
    quantity: f64,
    source: crate::order_audit::OrderSource,
    /// The position the session opened, while any of it or of its orders is outstanding.
    holding: Option<Holding>,
    /// An order of this session may be at the broker with nothing to read it by.
    doubt: Option<String>,
    orders_placed: u32,
    /// How many half seconds to wait for a new order to finish.
    polls: u32,
}

impl SessionTrader {
    pub(crate) fn new(
        path: &str,
        symbol: &str,
        broker_id: &str,
        quantity: f64,
        source: crate::order_audit::OrderSource,
    ) -> Self {
        Self {
            path: path.to_string(),
            symbol: symbol.to_string(),
            broker_id: broker_id.to_string(),
            quantity,
            source,
            holding: None,
            doubt: None,
            orders_placed: 0,
            polls: 20,
        }
    }

    fn label(&self) -> &'static str {
        if self.broker_id == "paper" {
            "PAPER"
        } else {
            "LIVE"
        }
    }

    fn key(&self) -> String {
        format!("strategy:{}", self.path)
    }

    fn owned(&self) -> f64 {
        self.holding.as_ref().map_or(0.0, Holding::owned)
    }

    /// Whether an order of this session is still working.
    pub(crate) fn busy(&self) -> bool {
        self.holding.as_ref().is_some_and(|h| !h.settled())
    }

    fn publish(&self) {
        update_info(&self.path, |info| {
            info.held = self.owned() > 0.0 || self.doubt.is_some();
            info.orders_placed = self.orders_placed;
        });
    }

    /// Keep, or forget, the record of what the session holds, where rules can see it too.
    fn keep(&mut self, state: &AppState, holding: Option<Holding>) {
        self.holding = holding.filter(|h| !h.spent());
        let mut all = state
            .session_holdings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &self.holding {
            Some(held) => all.insert(self.key(), held.clone()),
            None => all.remove(&self.key()),
        };
    }

    /// Look again at the orders that had not finished.
    pub(crate) async fn resolve(&mut self, state: &AppState) -> Vec<String> {
        let mut lines = Vec::new();
        let Some(mut holding) = self.holding.clone() else {
            return lines;
        };
        let waiting: Vec<String> = std::iter::once(&holding.entry)
            .chain(&holding.exits)
            .filter(|order| !order.done)
            .map(|order| order.order_id.clone())
            .collect();
        if waiting.is_empty() {
            return lines;
        }
        state.read_fills(&mut holding).await;
        for order in std::iter::once(&holding.entry).chain(&holding.exits) {
            if !waiting.contains(&order.order_id) {
                continue;
            }
            let (id, filled, quantity) = (&order.order_id, order.filled, order.quantity);
            lines.push(if !order.done {
                format!("Order {id} is still working; skipping signals this bar")
            } else if filled >= quantity {
                format!("Order {id} filled")
            } else if filled > 0.0 {
                format!("Order {id} ended with {filled} of {quantity} filled")
            } else {
                format!("Order {id} did not fill; continuing")
            });
        }
        self.keep(state, Some(holding));
        lines
    }

    /// Act on a signal: `long` asks to hold the position, anything else to be flat. An error
    /// ends the session.
    pub(crate) async fn signal(
        &mut self,
        state: &AppState,
        long: bool,
        last: f64,
    ) -> (Vec<String>, Result<(), String>) {
        let mut lines = Vec::new();
        if self.doubt.is_some() || self.busy() || long == (self.owned() > 0.0) {
            return (lines, Ok(()));
        }
        let result = if long {
            self.open(state, last, &mut lines).await
        } else {
            self.exit(state, &mut lines).await
        };
        (lines, result)
    }

    /// A halted risk engine ends the session; any other rejection (risk cap, guard) is logged
    /// and retried on the next signal rather than killing the strategy. An unknown outcome means
    /// the order may be live at the broker: stop rather than risk sending it again.
    fn failed(
        &mut self,
        side: &str,
        failure: SendFailure,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        if let SendFailure::MaybeSent {
            order_id: None,
            reason,
        } = &failure
        {
            self.doubt = Some(reason.clone());
            return Err(reason.clone());
        }
        let error = failure.into_message();
        let lower = error.to_lowercase();
        if lower.contains("halted") || lower.contains("outcome unknown") {
            return Err(error);
        }
        lines.push(format!("{side} {} rejected: {error}", self.symbol));
        Ok(())
    }

    async fn open(
        &mut self,
        state: &AppState,
        last: f64,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let (symbol, broker_id, quantity) =
            (self.symbol.clone(), self.broker_id.clone(), self.quantity);
        let order = NewOrderRequest {
            symbol: Symbol(symbol.clone()),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity,
            // Market execution still uses the adapter quote; this
            // estimate makes notional risk checks effective.
            price: Some(last),
            stop_price: None,
            tag: Some(self.key()),
            broker_params: None,
        };
        let row = state
            .otm
            .position_row(&broker_id, &order)
            .map_err(|e| e.to_string())?;
        let sent = submit_and_wait(state, &broker_id, order, &self.source, self.polls).await;
        let placed = match &sent {
            Ok((id, _)) => Some(id.clone()),
            Err(SendFailure::MaybeSent { order_id, .. }) => order_id.clone(),
            Err(SendFailure::NotSent(_)) => None,
        };
        if let Some(id) = placed {
            let mut holding = Holding::new(
                &broker_id,
                &symbol,
                row,
                OrderSide::Buy,
                &state.run_id,
                &id.0,
                quantity,
            );
            self.keep(state, Some(holding.clone()));
            state.read_fills(&mut holding).await;
            self.keep(state, Some(holding));
        }
        match sent {
            Ok((id, status)) => {
                self.orders_placed += 1;
                lines.push(format!(
                    "BUY {symbol} {quantity} {broker_id} order {} ({status:?})",
                    id.0
                ));
                Ok(())
            }
            Err(failure) => self.failed("BUY", failure, lines),
        }
    }

    /// An exit signal: close what the session holds.
    async fn exit(&mut self, state: &AppState, lines: &mut Vec<String>) -> Result<(), String> {
        let Some(mut holding) = self.holding.clone() else {
            return Ok(());
        };
        let (symbol, broker_id, key) = (self.symbol.clone(), self.broker_id.clone(), self.key());
        let (owned, on_record) = match state.check_holding(&key, &mut holding).await {
            Standing::Open { owned, on_record } => (owned, on_record),
            Standing::Spent => {
                self.keep(state, None);
                return Ok(());
            }
            Standing::Void(reason) => {
                self.keep(state, None);
                lines.push(format!("SELL {symbol} not sent: {reason}"));
                return Ok(());
            }
            Standing::Gone(reason) => {
                self.keep(state, None);
                lines.push(format!("SELL {symbol} not sent: {reason}"));
                return Ok(());
            }
            Standing::Blocked(reason) => {
                self.keep(state, Some(holding));
                lines.push(format!("SELL {symbol} not sent: {reason}"));
                return Ok(());
            }
        };
        let sent = state
            .close_holding(
                &mut holding,
                &symbol,
                owned,
                on_record,
                self.source.clone(),
                &key,
            )
            .await;
        self.keep(state, Some(holding.clone()));
        match sent {
            Ok(id) => {
                let status = wait_for_end(state, &id, self.polls).await;
                state.read_fills(&mut holding).await;
                self.keep(state, Some(holding));
                self.orders_placed += 1;
                lines.push(format!(
                    "SELL {symbol} {owned} {broker_id} order {} ({status:?})",
                    id.0
                ));
                Ok(())
            }
            Err(failure) => self.failed("SELL", failure, lines),
        }
    }

    /// Settle what is still working and close what the session holds.
    pub(crate) async fn stop(&mut self, state: &AppState) -> (Vec<String>, Result<(), String>) {
        let mut lines = Vec::new();
        let result = self.close_down(state, &mut lines).await;
        // The session is over: what it could not close is the person's to look after.
        state
            .session_holdings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.key());
        (lines, result)
    }

    async fn close_down(
        &mut self,
        state: &AppState,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let (symbol, broker_id, key) = (self.symbol.clone(), self.broker_id.clone(), self.key());
        if let Some(reason) = &self.doubt {
            lines.push(format!(
                "Strategy stopped; the {broker_id} position in {symbol} was NOT closed: an order \
                 of this session has an unknown outcome ({reason}). Check {broker_id} and close it \
                 yourself."
            ));
            return Ok(());
        }
        let Some(mut holding) = self.holding.clone() else {
            return Ok(());
        };
        // An order that was still working when the session ended must be settled before
        // deciding what to close: a pending exit would otherwise be sold twice, and a
        // pending entry would fill later with nobody managing it.
        state.read_fills(&mut holding).await;
        let working: Vec<OrderId> = std::iter::once(&holding.entry)
            .chain(&holding.exits)
            .filter(|order| !order.done)
            .map(|order| OrderId(order.order_id.clone()))
            .collect();
        for id in &working {
            match cancel_working_order(state, id, &broker_id, &self.source).await {
                Ok(()) => lines.push(format!("Cancelled order {} that was still working", id.0)),
                Err(error) => lines.push(format!(
                    "Could not cancel working order {} ({error}); check {broker_id}",
                    id.0
                )),
            }
        }
        if !working.is_empty() {
            // It may have filled while we cancelled.
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        }
        let not_closed = |reason: String| {
            if broker_id == "paper" {
                Err(format!("Strategy stopped, but the {symbol} position remains open: {reason}. Close it manually when a fresh market price is available."))
            } else {
                Ok(format!("Strategy stopped; the {broker_id} position in {symbol} was NOT closed ({reason}). Close it manually."))
            }
        };
        let mut standing = state.check_holding(&key, &mut holding).await;
        if matches!(standing, Standing::Gone(_) | Standing::Blocked(_)) {
            // There is no later bar to try again on, and the broker's positions can trail a
            // fill: look once more.
            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            standing = state.check_holding(&key, &mut holding).await;
        }
        let (owned, on_record) = match standing {
            Standing::Open { owned, on_record } => (owned, on_record),
            Standing::Spent => {
                self.keep(state, None);
                return Ok(());
            }
            Standing::Void(reason) | Standing::Gone(reason) => {
                self.keep(state, None);
                lines.push(format!("Strategy stopped; nothing to close: {reason}"));
                return Ok(());
            }
            Standing::Blocked(reason) => {
                self.keep(state, Some(holding));
                lines.push(not_closed(reason)?);
                return Ok(());
            }
        };
        let tag = format!("strategy-stop:{}", self.path);
        let sent = state
            .close_holding(
                &mut holding,
                &symbol,
                owned,
                on_record,
                self.source.clone(),
                &tag,
            )
            .await;
        match sent {
            Ok(id) => {
                self.orders_placed += 1;
                lines.push(format!(
                    "{} position closed by stop: {}",
                    self.label(),
                    id.0
                ));
                if !holding.entry.done {
                    lines.push(format!(
                        "Order {} may still fill; check {broker_id}",
                        holding.entry.order_id
                    ));
                }
                self.keep(state, None);
                Ok(())
            }
            // A disarmed or halted live account must not be traded behind the user's back.
            Err(failure) => {
                self.keep(state, Some(holding));
                lines.push(not_closed(failure.into_message())?);
                Ok(())
            }
        }
    }
}

/// Feed recent closed bars to the strategy so indicators are populated before
/// the first live bar. Signals produced here are discarded.
async fn warm_up(
    worker: &mut Worker,
    state: &AppState,
    symbol: &str,
    tf: &str,
    seconds: i64,
) -> Result<usize, String> {
    let bars = super::data::load_bars(state, symbol, Some(tf), 250).await?;
    let current_bucket = Utc::now().timestamp() / seconds * seconds;
    let mut fed = 0;
    for bar in bars
        .iter()
        .filter(|b| b.time.timestamp() / seconds * seconds < current_bucket)
    {
        worker.request(bar_request(bar, tf)).await?;
        fed += 1;
    }
    Ok(fed)
}

#[allow(clippy::too_many_arguments)]
async fn run_inner(
    app: &tauri::AppHandle,
    path: &str,
    full_path: std::path::PathBuf,
    params: Value,
    session: &SessionParams,
    state: &AppState,
    paths: &python_runtime::RuntimePaths,
    stop: &mut watch::Receiver<bool>,
    actor: &str,
    reached_running: &mut bool,
    provenance: Option<Provenance>,
    approved: Option<String>,
) -> Result<Vec<String>, String> {
    let broker_id = session.broker_id.as_str();
    let is_paper = broker_id == "paper";
    let label = if is_paper { "PAPER" } else { "LIVE" };
    let quantity = session.quantity;

    let order_source = pinned_strategy_source(paths, &full_path, provenance.as_ref());
    let mut worker = Worker::spawn(paths, approved.as_deref()).await?;
    let init = worker
        .request(init_request(&full_path, params, approved.as_deref()))
        .await?;
    let subscriptions = init["subscriptions"]
        .as_array()
        .ok_or("Strategy did not subscribe to bars")?;
    // One symbol per worker keeps ownership and aggregation explicit.
    if subscriptions.len() != 1 || subscriptions[0][0].as_array().map(|a| a.len()) != Some(1) {
        return Err("Sessions require exactly one symbol subscription".into());
    }
    let symbol = subscriptions[0][0][0]
        .as_str()
        .ok_or("Missing subscription symbol")?
        .to_string();
    crate::validation::validate_symbol(&symbol)?;
    let tf = subscriptions[0][1].as_str().ok_or("Missing timeframe")?;
    let seconds: i64 = match tf {
        "1m" => 60,
        "5m" => 300,
        "15m" => 900,
        _ => return Err("Live sessions support 1m, 5m or 15m bars".into()),
    };

    register_info(SessionInfo {
        path: path.to_string(),
        symbol: symbol.clone(),
        timeframe: tf.to_string(),
        broker_id: broker_id.to_string(),
        quantity,
        started_at: Utc::now().to_rfc3339(),
        state: "starting".into(),
        held: false,
        bars_processed: 0,
        orders_placed: 0,
        last_error: None,
        recent_logs: Vec::new(),
        strategy_version: provenance.as_ref().map(|p| p.version),
        strategy_hash: provenance.as_ref().map(|p| p.hash.clone()),
    });
    let mut logs: Vec<String> = Vec::new();
    macro_rules! log {
        ($($arg:tt)*) => {{
            let line = format!($($arg)*);
            note(app, path, line.clone());
            logs.push(line);
        }};
    }
    if let Some(lines) = init["logs"].as_array() {
        for line in lines.iter().filter_map(Value::as_str) {
            log!("{line}");
        }
    }

    // Do not share a position with another worker or an existing holding, in any product.
    let existing = !state.otm.positions_in(broker_id, &symbol).is_empty();
    let paper_existing = is_paper
        && state
            .paper
            .get_positions()
            .await
            .map_err(|e| e.to_string())?
            .iter()
            .any(|p| p.symbol.0 == symbol && p.quantity != 0.0);
    if existing || paper_existing {
        return Err(format!(
            "Close the existing {broker_id} position in {symbol} before starting this strategy"
        ));
    }
    let ownership_key = format!("symbol:{broker_id}:{symbol}");
    {
        let mut map = sessions().lock().map_err(|e| e.to_string())?;
        if map.contains_key(&ownership_key) {
            return Err(format!(
                "Another strategy already trades {symbol} on {broker_id}"
            ));
        }
        let (owner, _) = watch::channel(false);
        map.insert(ownership_key.clone(), owner);
    }
    struct Ownership(String);
    impl Drop for Ownership {
        fn drop(&mut self) {
            if let Ok(mut map) = sessions().lock() {
                map.remove(&self.0);
            }
        }
    }
    let _ownership = Ownership(ownership_key);
    state
        .aggregator
        .start(&[Symbol(symbol.clone())])
        .await
        .map_err(|e| e.to_string())?;

    log!(
        "{label} session {path}: {symbol} {tf} on {broker_id}, quantity {quantity}; quote-sampled bars (volume unavailable); auto-stop in {} minutes",
        session.duration_secs / 60
    );
    match warm_up(&mut worker, state, &symbol, tf, seconds).await {
        Ok(0) => log!("No history available to warm up indicators; the first signals need {tf} bars to accumulate"),
        Ok(n) => log!("Warmed up the strategy with {n} historical {tf} bars"),
        Err(error) => log!("Warm-up skipped: {error}"),
    }
    update_info(path, |info| info.state = "running".into());
    *reached_running = true;
    crate::activity::record_info(
        state,
        actor,
        "strategy.start",
        "strategy",
        path,
        &started_summary(path, &symbol, tf, broker_id, quantity),
        true,
        provenance.as_ref().map(|p| p.details("strategy")),
    );

    let mut trader = SessionTrader::new(path, &symbol, broker_id, quantity, order_source.clone());
    let mut current: Option<OHLCV> = None;
    let mut last_timestamp = None;
    let mut last_fresh = tokio::time::Instant::now();
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(session.duration_secs);
    let execution: Result<(), String> = async {
        loop {
            tokio::select! {
                _ = stop.changed() => break,
                _ = tokio::time::sleep_until(deadline) => break,
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            }
            if last_fresh.elapsed() > std::time::Duration::from_secs(90) {
                return Err(format!(
                    "No fresh market data for {symbol} for 90 seconds; session stopped"
                ));
            }
            let Some(quote) = state.aggregator.get_cached_quote(&symbol) else {
                continue;
            };
            if !accepts_quote(Utc::now(), last_timestamp, quote.updated_at) {
                continue;
            }
            last_timestamp = Some(quote.updated_at);
            last_fresh = tokio::time::Instant::now();
            let bucket = quote.updated_at.timestamp() / seconds * seconds;
            if let Some(bar) = current.as_mut() {
                if bar.time.timestamp() == bucket {
                    bar.high = bar.high.max(quote.last);
                    bar.low = bar.low.min(quote.last);
                    bar.close = quote.last;
                    continue;
                }
                log!("Quote-sampled {} bar {} close {}", tf, bar.time, bar.close);
                let reply = worker.request(bar_request(bar, tf)).await?;
                update_info(path, |info| info.bars_processed += 1);
                if let Some(lines) = reply["logs"].as_array() {
                    for line in lines.iter().filter_map(Value::as_str) {
                        log!("{line}");
                    }
                }

                // Resolve an order that was still working at the previous bar.
                for line in trader.resolve(state).await {
                    log!("{line}");
                }

                if !trader.busy() {
                    if let Some(signals) = reply["signals"].as_array() {
                        for signal in signals {
                            if signal["symbol"].as_str() != Some(&symbol) {
                                return Err(
                                    "Strategy emitted a signal for an unsubscribed symbol".into()
                                );
                            }
                            let long = signal["direction"] == "long";
                            let (lines, sent) = trader.signal(state, long, quote.last).await;
                            for line in lines {
                                log!("{line}");
                            }
                            trader.publish();
                            sent?;
                        }
                    }
                }
                trader.publish();
            }
            current = Some(OHLCV {
                symbol: Symbol(symbol.clone()),
                time: chrono::DateTime::from_timestamp(bucket, 0).ok_or("Invalid quote time")?,
                timeframe: Timeframe::M1,
                open: quote.last,
                high: quote.last,
                low: quote.last,
                close: quote.last,
                volume: 0,
            });
        }
        Ok(())
    }
    .await;
    // The strategy's on_stop logs come back with the stop reply.
    if let Ok(reply) = worker.request(json!({"op":"stop"})).await {
        if let Some(lines) = reply["logs"].as_array() {
            for line in lines.iter().filter_map(Value::as_str) {
                log!("{line}");
            }
        }
    }
    worker.finish().await;

    let (lines, stopped) = trader.stop(state).await;
    for line in lines {
        log!("{line}");
    }
    trader.publish();
    stopped?;
    execution?;
    log!("Strategy stopped; worker terminated");
    Ok(logs)
}

#[tauri::command]
pub fn list_strategy_sessions() -> Result<Vec<String>, String> {
    let map = sessions().lock().map_err(|e| e.to_string())?;
    let mut paths = map
        .keys()
        .filter(|key| !key.starts_with("symbol:"))
        .cloned()
        .collect::<Vec<_>>();
    paths.sort();
    Ok(paths)
}

/// Running and recently finished sessions with state, position and logs.
#[tauri::command]
pub fn list_strategy_session_details() -> Result<Vec<SessionInfo>, String> {
    Ok(session_details())
}

#[cfg(test)]
mod owned_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_worker_that_exited_is_reported_as_such() {
        let error = parse_reply(0, "").unwrap_err();
        assert!(error.contains("exited"), "{error}");
        assert_eq!(parse_reply(9, "{\"error\":\"boom\"}").unwrap_err(), "boom");
        assert!(parse_reply(13, "{\"signals\":[]}").is_ok());
    }

    #[test]
    fn rejects_duplicate_backward_stale_and_future_quotes() {
        let now = Utc::now();
        let previous = now - chrono::Duration::seconds(3);
        assert!(accepts_quote(now, Some(previous), now));
        assert!(!accepts_quote(now, Some(previous), previous));
        assert!(!accepts_quote(
            now,
            Some(previous),
            previous - chrono::Duration::seconds(1)
        ));
        assert!(!accepts_quote(
            now,
            None,
            now - chrono::Duration::seconds(31)
        ));
        assert!(!accepts_quote(
            now,
            None,
            now + chrono::Duration::seconds(6)
        ));
    }

    #[test]
    fn session_params_default_to_a_short_paper_session() {
        let params = parse_session_params(&json!({})).unwrap();
        assert_eq!(
            params,
            SessionParams {
                broker_id: "paper".into(),
                quantity: 1.0,
                duration_secs: 1800
            }
        );
    }

    #[test]
    fn session_params_validate_broker_quantity_and_duration() {
        let ok = parse_session_params(
            &json!({"broker_id":"zerodha","quantity":3,"duration_minutes":120}),
        )
        .unwrap();
        assert_eq!(ok.broker_id, "zerodha");
        assert_eq!(ok.duration_secs, 7200);
        assert!(parse_session_params(&json!({"broker_id":"nope"})).is_err());
        assert!(parse_session_params(&json!({"quantity":-1})).is_err());
        assert!(parse_session_params(&json!({"duration_minutes":0})).is_err());
        assert!(parse_session_params(&json!({"duration_minutes":5000})).is_err());
    }

    #[test]
    fn only_unfinished_orders_count_as_working() {
        assert!(is_working(&OrderStatus::Open));
        assert!(is_working(&OrderStatus::PartiallyFilled));
        assert!(!is_working(&OrderStatus::Filled));
        assert!(!is_working(&OrderStatus::Rejected));
    }

    fn info(path: &str, started_at: &str, version: Option<u32>) -> SessionInfo {
        SessionInfo {
            path: path.into(),
            symbol: "X".into(),
            timeframe: "5m".into(),
            broker_id: "paper".into(),
            quantity: 1.0,
            started_at: started_at.into(),
            state: "running".into(),
            held: false,
            bars_processed: 0,
            orders_placed: 0,
            last_error: None,
            recent_logs: vec![],
            strategy_version: version,
            strategy_hash: version.map(|v| format!("hash{v}")),
        }
    }

    #[test]
    fn a_session_reports_the_strategy_version_it_started_with_and_never_an_older_runs() {
        register_info(info(
            "strategies/prov_a.py",
            "2030-01-01T00:00:10+00:00",
            Some(3),
        ));
        let p = session_provenance("strategies/prov_a.py", "2030-01-01T00:00:00+00:00").unwrap();
        assert_eq!((p.version, p.hash.as_str()), (3, "hash3"));
        assert!(
            session_provenance("strategies/prov_a.py", "2030-01-01T00:00:11+00:00").is_none(),
            "an older session is not this run's"
        );
        register_info(info(
            "strategies/prov_b.py",
            "2030-01-01T00:00:10+00:00",
            None,
        ));
        assert!(session_provenance("strategies/prov_b.py", "2030-01-01T00:00:00+00:00").is_none());
        let json = serde_json::to_value(info("p", "t", Some(2))).unwrap();
        assert_eq!(
            (
                json["strategy_version"].as_u64(),
                json["strategy_hash"].as_str()
            ),
            (Some(2), Some("hash2"))
        );
        assert!(serde_json::to_value(info("p", "t", None))
            .unwrap()
            .get("strategy_version")
            .is_none());
    }

    #[test]
    fn a_live_session_needs_a_known_version_but_a_paper_session_does_not() {
        let root = std::env::temp_dir().join(format!("apex-worker-prov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let paths = python_runtime::RuntimePaths::for_test(&root);
        // The file was never saved or seen by the ledger.
        assert_eq!(
            resolve_provenance("strategies/never_saved_worker.py", &paths, false).unwrap(),
            None
        );
        let err = resolve_provenance("strategies/never_saved_worker.py", &paths, true).unwrap_err();
        assert!(err.contains("not in the audit ledger"), "{err}");
        // Once the file exists on disk the ledger adopts it, so a live session gets a version.
        let file = root.join("strategies").join("seen_worker.py");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "x = 1\n").unwrap();
        let p = resolve_provenance("strategies/seen_worker.py", &paths, true)
            .unwrap()
            .unwrap();
        assert_eq!(p.hash, crate::ledger::Ledger::sha256_hex(b"x = 1\n"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
