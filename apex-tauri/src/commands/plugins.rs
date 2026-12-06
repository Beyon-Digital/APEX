//! Data plugins: the commands the interface calls, and the audit entry each change leaves. No
//! command here can place, change or cancel an order, and the copilot is given none of them.

use std::collections::{BTreeMap, HashMap};

use crate::plugins::PackagePreview;
pub(crate) use crate::plugins::{InstallRequest, PluginList, PluginView};
use crate::state::AppState;
use tauri::State;

fn record(
    state: &AppState,
    actor: &str,
    action: &str,
    id: &str,
    summary: &str,
    ok: bool,
    details: Option<String>,
) {
    crate::activity::record(state, actor, action, "system", id, summary, ok, details);
}

/// Records how a change went and hands the result on.
fn recorded<T>(
    state: &AppState,
    actor: &str,
    action: &str,
    id: &str,
    done: &str,
    result: Result<T, String>,
) -> Result<T, String> {
    match &result {
        Ok(_) => record(state, actor, action, id, done, true, None),
        Err(error) => record(
            state,
            actor,
            action,
            id,
            &format!("Refused: {done}"),
            false,
            Some(error.clone()),
        ),
    }
    result
}

/// What was granted, in words.
fn granted(view: &PluginView) -> String {
    let mut lines: Vec<String> = view
        .grant
        .network
        .iter()
        .map(|p| {
            let methods: Vec<&str> = p.methods.iter().map(|m| m.as_str()).collect();
            format!(
                "{} {}://{}:{} {}",
                methods.join(","),
                p.scheme.as_str(),
                p.host,
                p.effective_port(),
                p.paths.join(" ")
            )
        })
        .collect();
    lines.extend(
        view.grant
            .credentials
            .iter()
            .map(|(handle, hosts)| format!("credential {handle} to {}", hosts.join(" "))),
    );
    let l = &view.limits;
    lines.push(format!(
        "limits: {} bytes memory, {} ms a call, {} requests a call, {} a minute",
        l.memory_bytes, l.call_timeout_ms, l.http_requests_per_call, l.http_requests_per_minute
    ));
    lines.join("; ")
}

pub(crate) fn list_now(state: &AppState) -> PluginList {
    state.plugins.list()
}

pub(crate) async fn inspect_as(
    state: &AppState,
    package: &str,
    actor: &str,
) -> Result<PackagePreview, String> {
    let result = state.plugins.inspect(package);
    if let Err(error) = &result {
        record(
            state,
            actor,
            "plugin.install",
            "plugins",
            "A plugin file was refused",
            false,
            Some(error.clone()),
        );
    }
    result
}

pub(crate) async fn install_as(
    state: &AppState,
    request: InstallRequest,
    actor: &str,
) -> Result<PluginView, String> {
    // Only what was shown to the user, and only its identifiers, names a refusal.
    let shown: String = request
        .sha256
        .chars()
        .filter(char::is_ascii_hexdigit)
        .take(64)
        .collect();
    match state.plugins.install(&request).await {
        Err(error) => {
            record(
                state,
                actor,
                "plugin.install",
                "plugins",
                &format!("Refused to install package {shown}"),
                false,
                Some(error.clone()),
            );
            Err(error)
        }
        Ok(installed) => {
            let view = installed.view;
            if installed.newly_trusted {
                record(
                    state,
                    actor,
                    "plugin.trust",
                    &view.id,
                    &format!("Trusted a key of publisher {}", view.publisher),
                    true,
                    Some(format!("key={} {}", view.publisher_key, view.fingerprint)),
                );
            }
            let summary = match installed.previous_version {
                Some(before) => format!(
                    "Updated plugin {} from {before} to {}",
                    view.id, view.version
                ),
                None => format!("Installed plugin {} {}", view.id, view.version),
            };
            record(
                state,
                actor,
                "plugin.install",
                &view.id,
                &summary,
                true,
                Some(format!("sha256={}", view.sha256)),
            );
            record(
                state,
                actor,
                "plugin.grant",
                &view.id,
                &format!("Granted plugin {} its permissions", view.id),
                true,
                Some(granted(&view)),
            );
            Ok(view)
        }
    }
}

pub(crate) async fn set_enabled_as(
    state: &AppState,
    id: &str,
    enabled: bool,
    actor: &str,
) -> Result<PluginView, String> {
    let (action, done) = if enabled {
        ("plugin.enable", format!("Enabled plugin {id}"))
    } else {
        ("plugin.disable", format!("Disabled plugin {id}"))
    };
    let result = state.plugins.set_enabled(id, enabled).await;
    recorded(state, actor, action, id, &done, result)
}

pub(crate) async fn remove_as(state: &AppState, id: &str, actor: &str) -> Result<(), String> {
    let result = state.plugins.remove(id).await.map(drop);
    let done = format!("Removed plugin {id}");
    recorded(state, actor, "plugin.remove", id, &done, result)
}

pub(crate) async fn reset_as(
    state: &AppState,
    id: &str,
    actor: &str,
) -> Result<PluginView, String> {
    let result = state.plugins.reset(id).await;
    let done = format!("Reset plugin {id} after faults");
    recorded(state, actor, "plugin.reset", id, &done, result)
}

pub(crate) async fn save_settings_as(
    state: &AppState,
    id: &str,
    poll_seconds: u32,
    settings: &BTreeMap<String, String>,
    actor: &str,
) -> Result<PluginView, String> {
    let result = state
        .plugins
        .save_settings(id, poll_seconds, settings)
        .await;
    // Names only: a value typed into the wrong box must not end up in the trail.
    let names: Vec<&str> = settings.keys().map(String::as_str).collect();
    let done = format!(
        "Saved settings of plugin {id}: every {poll_seconds} s, {}",
        if names.is_empty() {
            "no settings".to_string()
        } else {
            names.join(",")
        }
    );
    recorded(state, actor, "plugin.settings", id, &done, result)
}

pub(crate) async fn set_credential_as(
    state: &AppState,
    id: &str,
    handle: &str,
    values: &HashMap<String, String>,
    actor: &str,
) -> Result<(), String> {
    let result = state.plugins.set_credential(id, handle, values).await;
    let done = format!("Stored credential {} of plugin {id}", plain(handle));
    // No message here repeats a value: each names a field or a rule.
    recorded(state, actor, "plugin.credential", id, &done, result).map(drop)
}

pub(crate) async fn clear_credential_as(
    state: &AppState,
    id: &str,
    handle: &str,
    actor: &str,
) -> Result<(), String> {
    let result = state.plugins.clear_credential(id, handle).await;
    let done = format!("Removed credential {} of plugin {id}", plain(handle));
    recorded(state, actor, "plugin.credential", id, &done, result)
}

/// A handle name as far as it can be one.
fn plain(handle: &str) -> String {
    handle
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(32)
        .collect()
}

#[tauri::command]
pub async fn list_plugins(state: State<'_, AppState>) -> Result<PluginList, String> {
    Ok(list_now(&state))
}

/// What a package file is and asks for. Installs nothing and trusts nobody.
#[tauri::command]
pub async fn inspect_plugin_package(
    package: String,
    state: State<'_, AppState>,
) -> Result<PackagePreview, String> {
    inspect_as(&state, &package, "user").await
}

#[tauri::command]
pub async fn install_plugin(
    request: InstallRequest,
    state: State<'_, AppState>,
) -> Result<PluginView, String> {
    install_as(&state, request, "user").await
}

#[tauri::command]
pub async fn set_plugin_enabled(
    plugin_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<PluginView, String> {
    set_enabled_as(&state, &plugin_id, enabled, "user").await
}

#[tauri::command]
pub async fn remove_plugin(plugin_id: String, state: State<'_, AppState>) -> Result<(), String> {
    remove_as(&state, &plugin_id, "user").await
}

#[tauri::command]
pub async fn reset_plugin(
    plugin_id: String,
    state: State<'_, AppState>,
) -> Result<PluginView, String> {
    reset_as(&state, &plugin_id, "user").await
}

#[tauri::command]
pub async fn save_plugin_settings(
    plugin_id: String,
    poll_seconds: u32,
    settings: BTreeMap<String, String>,
    state: State<'_, AppState>,
) -> Result<PluginView, String> {
    save_settings_as(&state, &plugin_id, poll_seconds, &settings, "user").await
}

#[tauri::command]
pub async fn set_plugin_credential(
    plugin_id: String,
    handle: String,
    values: HashMap<String, String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    set_credential_as(&state, &plugin_id, &handle, &values, "user").await
}

#[tauri::command]
pub async fn clear_plugin_credential(
    plugin_id: String,
    handle: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    clear_credential_as(&state, &plugin_id, &handle, "user").await
}
