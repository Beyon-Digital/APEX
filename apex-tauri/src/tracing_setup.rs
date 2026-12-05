//! Structured tracing initialisation for the APEX Terminal.
//!
//! Configures `tracing-subscriber` with two output layers:
//!
//! 1. **Console** — human-readable, colour-enabled, for interactive use.
//! 2. **JSON file** — newline-delimited JSON for offline analysis and
//!    optional Jaeger / Grafana / Datadog ingestion.
//!
//! The JSON log is appended to `apex_trace.ndjson` in the operating system's log folder for the
//! app (macOS `~/Library/Logs/io.apex.terminal`, Windows `%LOCALAPPDATA%\io.apex.terminal\logs`,
//! Linux `~/.local/share/io.apex.terminal/logs`). It is not rotated.
//!
//! # Environment variables
//!
//! * `APEX_LOG` — override the default `apex=info` filter (e.g. `apex=debug`)
//! * `APEX_JSON_TRACE` — set to `1` or `true` to enable the JSON file layer

use std::fs;
use std::io;
use std::path::Path;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

const TRACE_FILE: &str = "apex_trace.ndjson";

/// Open the JSON trace file for appending in `log_dir`, creating the folder. A relative folder is
/// refused: an installed app's current directory is arbitrary and usually read-only.
fn open_trace_file(log_dir: Option<&Path>) -> Result<fs::File, String> {
    let log_dir = log_dir.ok_or("the operating system's log folder is unknown")?;
    if !log_dir.is_absolute() {
        return Err(format!(
            "the log folder {} is not an absolute path",
            log_dir.display()
        ));
    }
    let path = log_dir.join(TRACE_FILE);
    fs::create_dir_all(log_dir)
        .and_then(|()| fs::OpenOptions::new().create(true).append(true).open(&path))
        .map_err(|error| format!("could not open {}: {error}", path.display()))
}

/// Initialise the global tracing subscriber. `log_dir` is the operating system's log folder for
/// the app.
///
/// Call this **once** at application startup, before any other `tracing` macros.
pub fn init(log_dir: Option<&Path>) {
    // Base env filter — defaults to `apex=info` unless overridden.
    let default_filter = "apex=info";
    let env_filter =
        EnvFilter::try_from_env("APEX_LOG").unwrap_or_else(|_| EnvFilter::new(default_filter));

    // Always present: pretty console layer.
    let console_layer = fmt::layer().with_target(true).with_ansi(true);

    // Optionally: structured JSON layer writing to the trace file.
    let json_enabled = std::env::var("APEX_JSON_TRACE")
        .map(|v| v == "1" || v.to_lowercase() == "true")
        .unwrap_or(false);

    let json_layer = json_enabled
        .then(|| open_trace_file(log_dir))
        .and_then(|opened| {
            // The subscriber does not exist yet, so the reason can only go to stderr.
            opened
                .inspect_err(|error| eprintln!("APEX JSON trace is off: {error}"))
                .ok()
        })
        .map(|file| {
            fmt::layer()
                .json()
                .with_writer(move || -> Box<dyn io::Write + Send> {
                    match file.try_clone() {
                        Ok(file) => Box::new(file),
                        Err(_) => Box::new(io::sink()),
                    }
                })
                .with_target(true)
                .with_span_list(true)
                .with_current_span(true)
        });

    tracing_subscriber::registry()
        .with(env_filter)
        .with(console_layer)
        .with(json_layer)
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_trace_file_is_opened_in_the_given_log_folder_and_appended_to() {
        let root = std::env::temp_dir().join(format!("apex-trace-{}", uuid::Uuid::new_v4()));
        let folder = root.join("Logs").join("io.apex.terminal");

        let mut first = open_trace_file(Some(&folder)).expect("open the trace file");
        writeln!(first, "one").expect("write");
        let mut second = open_trace_file(Some(&folder)).expect("open it again");
        writeln!(second, "two").expect("write");

        assert_eq!(
            fs::read_to_string(folder.join("apex_trace.ndjson")).expect("read"),
            "one\ntwo\n"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn nothing_is_ever_written_relative_to_the_current_directory() {
        let folder = format!("apex-relative-logs-{}", uuid::Uuid::new_v4());
        let error = open_trace_file(Some(Path::new(&folder))).expect_err("relative folder");
        assert!(error.contains(&folder), "{error}");
        assert!(!Path::new(&folder).exists());

        let error = open_trace_file(None).expect_err("no folder known");
        assert!(error.contains("log folder"), "{error}");
    }
}
