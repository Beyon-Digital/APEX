mod activity;
mod adapter_registry;
mod broker_runtime;
mod chatgpt_auth;
mod commands;
mod config;
mod dto;
mod ledger;
mod live_guard;
mod order_audit;
mod plugins;
mod quote_batches;
mod shadow;
mod state;
#[cfg(test)]
mod test_kite;
mod tracing_setup;
mod validation;
mod vault;

use commands::strategy;
use commands::vault as vault_cmd;
use commands::{
    adapters, alerts, automation, brokers, copilot, data, graph, health, live, market, ml, news,
    notebook, orderbook, orders, quant, risk, scanner, settings,
};
use tauri::Manager;
use tauri_plugin_window_state::StateFlags;

/// Turn a startup failure into a returned error. A panic inside the macOS launch callback
/// cannot unwind, so it shows up as an unexplained "abort" crash; returning an error lets
/// Tauri exit with the message, which is also written to the log and to stderr.
fn startup_error(stage: &str, detail: &str) -> Box<dyn std::error::Error> {
    let message = format!("APEX Terminal could not {stage}: {detail}");
    tracing::error!("{message}");
    eprintln!("{message}");
    message.into()
}

fn main() {
    // The window reopens at the size and place it was left. Whether it is shown or framed
    // stays with the configuration.
    let window_state = tauri_plugin_window_state::Builder::default()
        .with_state_flags(
            StateFlags::SIZE
                | StateFlags::POSITION
                | StateFlags::MAXIMIZED
                | StateFlags::FULLSCREEN,
        )
        .build();

    tauri::Builder::default()
        .plugin(window_state)
        .setup(|app| {
            // First, so that everything after it can be logged. Tauri knows the OS log folder.
            tracing_setup::init(app.path().app_log_dir().ok().as_deref());
            tracing::info!("APEX Terminal starting...");

            let app_handle = app.handle().clone();
            let runtime_paths = match commands::python_runtime::RuntimePaths::resolve(&app_handle) {
                Ok(paths) => paths,
                Err(error) => return Err(startup_error("find its folders", &error)),
            };
            let app_state_paths = runtime_paths.clone();

            let init = tauri::async_runtime::block_on(async move {
                let app_state = match state::AppState::init(app_state_paths).await {
                    Ok(state) => state,
                    Err(error) => return Err(format!("{error:#}")),
                };

                tracing::info!("App state initialized successfully");
                tracing::info!(
                    "Risk engine: max_daily_loss = {}, halted = {}",
                    app_state.risk.config().max_daily_loss,
                    app_state.risk.is_halted()
                );

                // Start real-time event push from message bus → frontend
                app_state.start_event_push(app_handle.clone());

                let _ = app_state.app.set(app_handle.clone());
                app_handle.manage(app_state);
                Ok(())
            });
            if let Err(error) = init {
                return Err(startup_error("initialize", &error));
            }

            app.manage(runtime_paths.clone());

            // Register ML model registry state
            app.manage(ml::ModelRegistry::new(&runtime_paths));

            // Background scheduler for automation rules
            automation::spawn_automation_loop(&app.handle());

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            market::get_quote,
            market::get_ohlcv,
            market::subscribe_symbols,
            market::unsubscribe_symbols,
            market::search_symbols,
            market::search_instruments,
            market::get_symbol_feeds,
            market::set_symbol_provider,
            orders::get_holdings,
            orders::place_order,
            order_audit::list_order_events,
            commands::ledger_cmds::ledger_history,
            commands::ledger_cmds::ledger_version,
            commands::ledger_cmds::ledger_objects,
            commands::ledger_cmds::ledger_restore,
            commands::ledger_cmds::ledger_verify,
            commands::ledger_cmds::ledger_status,
            orders::preview_order,
            orders::preview_close_position,
            orders::close_position,
            live::get_live_status,
            live::set_live_armed,
            live::kill_switch,
            orders::cancel_order,
            orders::modify_order,
            orders::get_positions,
            orders::get_open_orders,
            orders::get_orders,
            orders::get_account_balance,
            alerts::add_alert,
            alerts::remove_alert,
            alerts::get_alert_rules,
            risk::get_risk_status,
            risk::reset_halt,
            data::get_historical_data,
            data::get_watchlist_symbols,
            quant::compute_indicator,
            quant::get_quant_stats,
            quant::get_regression,
            news::get_news,
            news::search_news,
            news::list_news_feeds,
            scanner::run_scan,
            graph::get_graph,
            graph::compute_correlations,
            orderbook::get_order_book,
            copilot::copilot_chat,
            copilot::approve_copilot_tools,
            strategy::list_strategy_files,
            strategy::create_strategy_file,
            strategy::save_strategy_file,
            strategy::delete_strategy_file,
            commands::strategy_manage::rename_strategy_file,
            commands::strategy_manage::restore_strategy_version,
            commands::strategy_manage::strategy_record,
            strategy::run_strategy_file,
            commands::strategy_worker::stop_strategy_file,
            commands::strategy_worker::list_strategy_sessions,
            commands::strategy_worker::list_strategy_session_details,
            strategy::run_strategy_backtest,
            ml::list_ml_models,
            ml::train_ml_model,
            ml::delete_ml_model,
            ml::predict_model_signal,
            ml::get_ml_model,
            ml::update_ml_model,
            ml::model_signal_history,
            commands::ml_features::list_feature_catalog,
            commands::ml_estimators::list_algorithms,
            commands::ml_estimators::list_estimator_files,
            commands::ml_estimators::save_estimator_file,
            commands::ml_estimators::delete_estimator_file,
            commands::ml_estimators::estimator_template,
            commands::ml_recipes::list_recipes,
            commands::ml_recipes::save_recipe,
            commands::ml_recipes::delete_recipe,
            commands::ml_recipes::validate_recipe,
            commands::ml_recipes::recipe_building_blocks,
            commands::ml_datasets::build_dataset,
            commands::ml_datasets::list_datasets,
            commands::ml_datasets::preview_dataset,
            commands::ml_datasets::delete_dataset,
            commands::ml_datasets::check_expression,
            commands::ml_datasets::list_symbol_data,
            commands::ml_datasets::fetch_symbol_history,
            automation::create_automation,
            automation::list_automations,
            automation::delete_automation,
            automation::preview_enable_automation,
            automation::set_automation_enabled,
            automation::set_automation_short,
            brokers::list_broker_connections,
            brokers::set_broker_session,
            brokers::clear_broker_session,
            brokers::zerodha_login,
            brokers::zerodha_login_url,
            commands::chatgpt::chatgpt_status,
            commands::chatgpt::chatgpt_sign_in,
            commands::chatgpt::chatgpt_sign_out,
            commands::chatgpt::chatgpt_cancel_sign_in,
            commands::chatgpt::chatgpt_list_models,
            commands::chatgpt::chatgpt_set_preferences,
            commands::chatgpt::open_external_url,
            vault_cmd::vault_status,
            vault_cmd::vault_init,
            vault_cmd::vault_unlock,
            vault_cmd::vault_lock,
            vault_cmd::vault_change_passphrase,
            vault_cmd::import_env_credentials,
            adapters::list_adapter_capabilities,
            adapters::list_adapter_schemas,
            adapters::get_adapter_configs,
            adapters::save_adapter_config,
            adapters::set_adapter_enabled,
            adapters::delete_adapter_config,
            adapters::test_adapter_connection,
            commands::plugins::list_plugins,
            commands::plugins::inspect_plugin_package,
            commands::plugins::install_plugin,
            commands::plugins::set_plugin_enabled,
            commands::plugins::remove_plugin,
            commands::plugins::reset_plugin,
            commands::plugins::save_plugin_settings,
            commands::plugins::set_plugin_credential,
            commands::plugins::clear_plugin_credential,
            health::get_system_health,
            activity::list_activity,
            commands::journal::get_journal_status,
            settings::get_app_settings,
            settings::save_app_settings,
            notebook::list_notebooks,
            notebook::load_notebook,
            notebook::create_notebook,
            notebook::save_notebook,
            notebook::run_notebook_cell,
        ])
        .build(tauri::generate_context!())
        .expect("error while running APEX Terminal")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                close_journal(app);
            }
        });
}

/// Let the shadow journal write what is queued and sign it, without holding the exit up for long.
/// A journal that is not closed is checked and signed at the next start.
fn close_journal(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<state::AppState>() {
        if !state.shadow.shutdown(std::time::Duration::from_secs(2)) {
            tracing::warn!("the audit journal did not finish writing before exit");
        }
    }
}
