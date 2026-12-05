//! What can be done to a strategy as a whole: rename it, read everything recorded about it across
//! the names it has had, and bring an older version (under any of those names) back into it.
//! Deleting lives with the other file commands in [`super::strategy`].

use super::python_runtime::RuntimePaths;
use super::strategy::{self, StrategyFileDto};
use super::strategy_worker;
use super::versioned_files;
use crate::activity::ActivityDto;
use crate::ledger::{Kind, Ledger, VersionRecord};
use crate::state::AppState;
use serde::Serialize;
use std::path::Path;
use tauri::{command, State};

/// Longest strategy name, without `.py`.
const MAX_NAME: usize = 64;
/// Most activity entries read for one strategy.
const MAX_EVENTS: usize = 1000;
/// What the activity log records that the strategy page shows.
const RECORDED: [&str; 6] = [
    "strategy.backtest",
    "strategy.start",
    "strategy.stop",
    "strategy.rename",
    "strategy.delete",
    "strategy.restore",
];

/// One thing the activity log holds about a strategy.
#[derive(Debug, Clone, Serialize)]
pub struct StrategyEventDto {
    pub id: String,
    pub ts: String,
    pub actor: String,
    pub action: String,
    pub ok: bool,
    pub summary: String,
    pub details: Option<String>,
    /// The name the strategy had when this was recorded.
    pub strategy_id: String,
    /// The version and content hash that ran, where the entry says.
    pub version: Option<u32>,
    pub hash: Option<String>,
    /// For a session: the broker, and "paper" or "live".
    pub broker_id: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StrategyRecordDto {
    pub path: String,
    /// Every version, newest first, following the strategy back through its earlier names.
    pub versions: Vec<VersionRecord>,
    /// Backtests, session starts and stops, renames, deletes and restores, newest first.
    pub events: Vec<StrategyEventDto>,
    /// There was more in the activity log than was read.
    pub truncated: bool,
}

/// A new name for a strategy file: letters, digits, `_` and `-`, ending in `.py`. A name is never a
/// path, so it cannot leave the folder the strategy is in.
pub(crate) fn validate_strategy_file_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let stem = name.strip_suffix(".py").unwrap_or(name);
    if stem.is_empty() {
        return Err("Enter a name".into());
    }
    if stem.chars().count() > MAX_NAME {
        return Err(format!("A name has at most {MAX_NAME} characters"));
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if stem.starts_with('-') || !stem.chars().all(plain) {
        return Err(
            "Use letters, digits, _ and - only, not starting with -; folders cannot be named here"
                .into(),
        );
    }
    Ok(format!("{stem}.py"))
}

/// Rename a strategy within its folder. Returns the file under its new name and the version it was
/// at under the old one.
pub(crate) fn rename_strategy_inner(
    ledger: &Ledger,
    paths: &RuntimePaths,
    path: &str,
    new_name: &str,
    actor: &str,
) -> Result<(StrategyFileDto, u32), String> {
    let name = validate_strategy_file_name(new_name)?;
    let old = strategy::normalize_strategy_path(path, paths)?;
    let old_id = strategy::strategy_id(paths, &old);
    strategy::ensure_inside_root(paths, &old)?;
    if !old.is_file() {
        return Err(format!("Strategy file not found: {old_id}"));
    }
    let parent = old_id
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("strategies");
    let wanted = format!("{parent}/{name}");
    if wanted == old_id {
        return Err("The strategy already has that name".into());
    }
    let new = strategy::normalize_strategy_path(&wanted, paths)?;
    // A file system that ignores letter case sees both spellings as one file.
    if new == old {
        return Err("The new name differs only in letter case; choose another name".into());
    }
    strategy::ensure_inside_root(paths, &new)?;
    let new_id = strategy::strategy_id(paths, &new);
    let record = strategy_worker::while_not_running(paths, &[&old_id, &new_id], "rename", || {
        versioned_files::rename(ledger, Kind::Strategy, &old_id, &old, &new_id, &new, actor)
    })?;
    let content = std::fs::read_to_string(&new)
        .map_err(|e| format!("Renamed, but {new_id} could not be read: {e}"))?;
    let from_version = crate::ledger::rename_source(&record)
        .map(|(_, version)| version)
        .unwrap_or_default();
    Ok((
        StrategyFileDto {
            name: strategy::strategy_name(&new)?,
            path: new_id,
            content,
        },
        from_version,
    ))
}

/// Bring a version from anywhere in a strategy's history, including under an earlier name, back as
/// its newest version.
pub(crate) fn restore_strategy_version_inner(
    ledger: &Ledger,
    paths: &RuntimePaths,
    path: &str,
    from_path: &str,
    version: u32,
    actor: &str,
) -> Result<VersionRecord, String> {
    let full = strategy::normalize_strategy_path(path, paths)?;
    let id = strategy::strategy_id(paths, &full);
    strategy::ensure_inside_root(paths, &full)?;
    if !full.is_file() {
        return Err(format!("Strategy file not found: {id}"));
    }
    let part_of_history = versioned_files::lineage(ledger, Kind::Strategy, &id)
        .iter()
        .any(|s| s.id == from_path && s.records.iter().any(|r| r.version == version));
    if !part_of_history {
        return Err(format!(
            "Version {version} of {from_path} is not part of the history of {id}"
        ));
    }
    if from_path == id {
        return versioned_files::restore(ledger, Kind::Strategy, &id, &full, version, actor);
    }
    let bytes = ledger.content(Kind::Strategy, from_path, version)?;
    versioned_files::save_noted(
        ledger,
        Kind::Strategy,
        &id,
        &full,
        &bytes,
        actor,
        &format!("Restored version {version} of {from_path}"),
    )
}

fn token(details: Option<&str>, key: &str) -> Option<String> {
    details?
        .split_whitespace()
        .find_map(|word| word.strip_prefix(key)?.strip_prefix('=').map(String::from))
}

fn event_of(entry: ActivityDto, id: String) -> StrategyEventDto {
    let broker_id = strategy_worker::broker_in_summary(&entry.action, &entry.summary);
    let mode = broker_id
        .as_deref()
        .map(|b| if b == "paper" { "paper" } else { "live" }.to_string());
    StrategyEventDto {
        version: token(entry.details.as_deref(), "strategy_version").and_then(|v| v.parse().ok()),
        hash: token(entry.details.as_deref(), "strategy_hash"),
        id: entry.id,
        ts: entry.ts,
        actor: entry.actor,
        action: entry.action,
        ok: entry.ok,
        summary: entry.summary,
        details: entry.details,
        strategy_id: id,
        broker_id,
        mode,
    }
}

fn instant(ts: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(ts)
        .map(|t| t.timestamp_millis())
        .unwrap_or_default()
}

/// Everything recorded about one strategy: its versions and what the activity log says was done
/// with it, under each name for the time it had that name.
pub(crate) fn strategy_record_inner(
    ledger: &Ledger,
    legacy_dir: &Path,
    paths: &RuntimePaths,
    path: &str,
) -> Result<StrategyRecordDto, String> {
    let full = strategy::normalize_strategy_path(path, paths)?;
    let id = strategy::strategy_id(paths, &full);
    let segments = versioned_files::lineage(ledger, Kind::Strategy, &id);
    let names: Vec<&str> = segments
        .iter()
        .map(|s| s.id.as_str())
        .chain([id.as_str()])
        .collect();
    // A session started by the Copilot is logged under the path it was given.
    let canonical = super::copilot_tools::audit::strategy_target;
    let read = crate::activity::read_where(Some(ledger), legacy_dir, MAX_EVENTS, &|entry| {
        entry.kind == "strategy"
            && RECORDED.contains(&entry.action)
            && names.contains(&canonical(entry.target_id).as_str())
    });
    let truncated = read.len() >= MAX_EVENTS;
    let events = read
        .into_iter()
        .filter_map(|entry| {
            let target = canonical(&entry.target_id);
            let at = instant(&entry.ts);
            let had_the_name = segments.is_empty() && target == id
                || segments.iter().any(|s| {
                    s.id == target
                        && s.since.as_deref().is_none_or(|since| at >= instant(since))
                        && s.until.as_deref().is_none_or(|until| at <= instant(until))
                });
            had_the_name.then(|| event_of(entry, target))
        })
        .collect();
    let versions = segments.into_iter().flat_map(|s| s.records).collect();
    Ok(StrategyRecordDto {
        path: id,
        versions,
        events,
        truncated,
    })
}

#[command]
pub async fn rename_strategy_file(
    path: String,
    new_name: String,
    runtime_paths: State<'_, RuntimePaths>,
    state: State<'_, AppState>,
) -> Result<StrategyFileDto, String> {
    let result = versioned_files::ledger().and_then(|ledger| {
        rename_strategy_inner(ledger, runtime_paths.inner(), &path, &new_name, "user")
    });
    let from = super::copilot_tools::audit::strategy_target(&path);
    match &result {
        Ok((file, version)) => crate::activity::record(
            state.inner(),
            "user",
            "strategy.rename",
            "strategy",
            &file.path,
            &format!("Renamed {from} to {}", file.path),
            true,
            Some(format!(
                "from={from} to={} from_version={version}",
                file.path
            )),
        ),
        Err(error) => crate::activity::record(
            state.inner(),
            "user",
            "strategy.rename",
            "strategy",
            &from,
            &format!("Could not rename {from}"),
            false,
            Some(format!("{error} (asked for {})", new_name.trim())),
        ),
    }
    result.map(|(file, _)| file)
}

#[command]
pub async fn restore_strategy_version(
    path: String,
    from_path: String,
    version: u32,
    runtime_paths: State<'_, RuntimePaths>,
    state: State<'_, AppState>,
) -> Result<VersionRecord, String> {
    let result = versioned_files::ledger().and_then(|ledger| {
        restore_strategy_version_inner(
            ledger,
            runtime_paths.inner(),
            &path,
            &from_path,
            version,
            "user",
        )
    });
    let target = super::copilot_tools::audit::strategy_target(&path);
    let (summary, details) = match &result {
        Ok(record) => (
            format!(
                "Restored {target} to version {version} of {from_path} (saved as new version {}; nothing was erased)",
                record.version
            ),
            Some(format!(
                "restored_from={version} new_version={} hash={}",
                record.version,
                record.content_hash.as_deref().unwrap_or("")
            )),
        ),
        Err(error) => (
            format!("Restoring version {version} of {from_path} into {target} failed"),
            Some(error.clone()),
        ),
    };
    crate::activity::record(
        state.inner(),
        "user",
        "strategy.restore",
        "strategy",
        &target,
        &summary,
        result.is_ok(),
        details,
    );
    result
}

#[command]
pub async fn strategy_record(
    path: String,
    runtime_paths: State<'_, RuntimePaths>,
) -> Result<StrategyRecordDto, String> {
    strategy_record_inner(
        versioned_files::ledger()?,
        runtime_paths.data_dir(),
        runtime_paths.inner(),
        &path,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::strategy::{
        create_strategy_file_inner, delete_strategy_file_inner, list_strategy_files_with,
        save_strategy_file_inner,
    };
    use crate::commands::versioned_files::testutil::{open, tmp, versions, Tmp};
    use std::fs;

    fn setup(name: &str) -> (Tmp, RuntimePaths, Ledger) {
        let root = tmp(name);
        let paths = RuntimePaths::for_test(&root.0);
        let ledger = open(&root);
        (root, paths, ledger)
    }

    fn make(l: &Ledger, paths: &RuntimePaths, path: &str, body: &str) {
        create_strategy_file_inner(l, path, Some(body.into()), paths, "user").unwrap();
    }

    fn rename(l: &Ledger, paths: &RuntimePaths, path: &str, to: &str) -> Result<String, String> {
        rename_strategy_inner(l, paths, path, to, "user").map(|(f, _)| f.path)
    }

    /// (name, version, action) of every record of a strategy's history, newest first.
    fn history(
        l: &Ledger,
        paths: &RuntimePaths,
        root: &Tmp,
        path: &str,
    ) -> Vec<(String, u32, String)> {
        strategy_record_inner(l, &root.0, paths, path)
            .unwrap()
            .versions
            .into_iter()
            .map(|r| (r.object_id, r.version, r.action))
            .collect()
    }

    fn row(id: &str, version: u32, action: &str) -> (String, u32, String) {
        (id.into(), version, action.into())
    }

    /// Ledger timestamps have millisecond resolution; a name's time ends where the next begins.
    fn tick() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    fn log(l: &Ledger, action: &str, target: &str, summary: &str, ok: bool, details: Option<&str>) {
        tick();
        crate::activity::append_to(
            l,
            &ActivityDto {
                id: uuid::Uuid::new_v4().to_string(),
                ts: chrono::Utc::now().to_rfc3339(),
                actor: "user".into(),
                action: action.into(),
                kind: "strategy".into(),
                target_id: target.into(),
                summary: summary.into(),
                ok,
                details: details.map(String::from),
            },
        )
        .unwrap();
        tick();
    }

    #[test]
    fn a_new_name_is_a_plain_file_name() {
        assert_eq!(
            validate_strategy_file_name(" mom_2-a ").unwrap(),
            "mom_2-a.py"
        );
        assert_eq!(validate_strategy_file_name("Mom.py").unwrap(), "Mom.py");
        for bad in [
            "",
            "   ",
            ".py",
            "..",
            "../evil",
            "../evil.py",
            "sub/mom.py",
            "sub\\mom.py",
            "/tmp/mom.py",
            "C:mom.py",
            ".hidden",
            "-flag",
            "a.b.py",
            "mom.txt",
            "mom.PY",
            "two words",
            "nul\0byte",
            "new\nline",
            "caf\u{e9}",
        ] {
            assert!(validate_strategy_file_name(bad).is_err(), "{bad:?}");
        }
        assert!(validate_strategy_file_name(&"a".repeat(64)).is_ok());
        assert!(validate_strategy_file_name(&"a".repeat(65)).is_err());
    }

    #[test]
    fn a_rename_moves_the_file_and_keeps_every_version() {
        let (root, paths, l) = setup("rename");
        make(&l, &paths, "sub/mom.py", "v1\n");
        save_strategy_file_inner(&l, "sub/mom.py", "v2\n".into(), &paths, "user").unwrap();

        let (file, from_version) =
            rename_strategy_inner(&l, &paths, "strategies/sub/mom.py", "trend", "user").unwrap();
        assert_eq!(
            (
                file.path.as_str(),
                file.name.as_str(),
                file.content.as_str()
            ),
            ("strategies/sub/trend.py", "trend.py", "v2\n")
        );
        assert_eq!(from_version, 2);
        assert!(!root.0.join("strategies/sub/mom.py").exists());
        assert_eq!(
            fs::read_to_string(root.0.join("strategies/sub/trend.py")).unwrap(),
            "v2\n"
        );
        assert_eq!(
            history(&l, &paths, &root, "strategies/sub/trend.py"),
            [
                row("strategies/sub/trend.py", 1, "rename"),
                row("strategies/sub/mom.py", 2, "update"),
                row("strategies/sub/mom.py", 1, "create"),
            ]
        );
        // The old name is a delete marker that says where the strategy went, not a deleted strategy.
        let objects = l.objects(Kind::Strategy, true);
        let old = objects
            .iter()
            .find(|o| o.object_id == "strategies/sub/mom.py")
            .unwrap();
        assert!(old.deleted);
        assert_eq!(old.renamed_to.as_deref(), Some("strategies/sub/trend.py"));
        // Nothing for the next look to record as an outside change.
        let summary = versioned_files::reconcile_all(&l, &paths);
        assert!(!summary.changed(), "{summary:?}");
    }

    #[test]
    fn a_refused_rename_changes_nothing() {
        let (root, paths, l) = setup("rename-refused");
        make(&l, &paths, "mom.py", "mine\n");
        make(&l, &paths, "other.py", "theirs\n");
        make(&l, &paths, "gone.py", "old\n");
        delete_strategy_file_inner(&l, "gone.py", &paths, "user").unwrap();
        fs::create_dir_all(root.0.join("strategies/folder.py")).unwrap();
        let before = l.status().records;

        for (path, to, why) in [
            ("mom.py", "other", "already exists"),
            ("mom.py", "gone", "deleted strategy"),
            ("mom.py", "mom.py", "already has that name"),
            ("mom.py", "../escape", "letters"),
            ("mom.py", "sub/escape", "letters"),
            ("../../mom.py", "x", "traversal"),
            ("missing.py", "x", "not found"),
            ("folder.py", "x", "not found"),
        ] {
            let error = rename(&l, &paths, path, to).unwrap_err();
            assert!(error.contains(why), "{path} -> {to}: {error}");
        }
        assert!(
            rename(&l, &paths, "mom.py", "MOM").is_err()
                || !root.0.join("strategies/mom.py").exists()
        );
        if root.0.join("strategies/mom.py").exists() {
            assert_eq!(l.status().records, before, "nothing was recorded");
            assert_eq!(
                fs::read_to_string(root.0.join("strategies/mom.py")).unwrap(),
                "mine\n"
            );
        }
        assert_eq!(
            fs::read_to_string(root.0.join("strategies/other.py")).unwrap(),
            "theirs\n"
        );
        assert!(!root.0.join("escape.py").exists());
    }

    #[test]
    fn renaming_back_and_reusing_a_name_keep_each_history_its_own() {
        let (root, paths, l) = setup("rename-back");
        make(&l, &paths, "a.py", "one\n");
        rename(&l, &paths, "a.py", "b").unwrap();
        save_strategy_file_inner(&l, "b.py", "two\n".into(), &paths, "user").unwrap();
        rename(&l, &paths, "b.py", "a").unwrap();
        assert_eq!(
            history(&l, &paths, &root, "a.py"),
            [
                row("strategies/a.py", 3, "rename"),
                row("strategies/b.py", 2, "update"),
                row("strategies/b.py", 1, "rename"),
                row("strategies/a.py", 1, "create"),
            ]
        );

        // The strategy moves on and a new one takes the name it left.
        rename(&l, &paths, "a.py", "c").unwrap();
        make(&l, &paths, "a.py", "unrelated\n");
        assert_eq!(
            history(&l, &paths, &root, "a.py"),
            [row("strategies/a.py", 5, "create")]
        );
        assert_eq!(history(&l, &paths, &root, "c.py").len(), 5);
    }

    #[test]
    fn an_older_version_from_an_earlier_name_comes_back_into_the_strategy() {
        let (root, paths, l) = setup("restore-lineage");
        make(&l, &paths, "a.py", "one\n");
        save_strategy_file_inner(&l, "a.py", "two\n".into(), &paths, "user").unwrap();
        rename(&l, &paths, "a.py", "b").unwrap();
        make(&l, &paths, "other.py", "other\n");

        let record =
            restore_strategy_version_inner(&l, &paths, "b.py", "strategies/a.py", 1, "user")
                .unwrap();
        assert_eq!(record.object_id, "strategies/b.py");
        assert_eq!(record.summary, "Restored version 1 of strategies/a.py");
        assert_eq!(
            fs::read_to_string(root.0.join("strategies/b.py")).unwrap(),
            "one\n"
        );
        assert!(
            !root.0.join("strategies/a.py").exists(),
            "the old name stays gone"
        );

        // A version of its own name is an ordinary restore.
        let own = restore_strategy_version_inner(&l, &paths, "b.py", "strategies/b.py", 1, "user")
            .unwrap();
        assert_eq!(
            (own.action.as_str(), own.restored_from),
            ("restore", Some(1))
        );

        for (from, version) in [
            ("strategies/other.py", 1),
            ("strategies/a.py", 3),
            ("strategies/a.py", 9),
        ] {
            assert!(
                restore_strategy_version_inner(&l, &paths, "b.py", from, version, "user")
                    .unwrap_err()
                    .contains("not part of the history")
            );
        }
    }

    #[test]
    fn a_running_strategy_cannot_be_deleted_or_renamed() {
        let (root, paths, l) = setup("running");
        make(&l, &paths, "busy_mom.py", "x\n");
        for key in ["strategies/busy_mom.py", "busy_mom.py"] {
            let session = strategy_worker::pretend_running(key);
            let error = delete_strategy_file_inner(&l, "busy_mom.py", &paths, "user").unwrap_err();
            assert!(error.contains("running session"), "{key}: {error}");
            assert!(error.contains("Stop it"), "{error}");
            let error = rename(&l, &paths, "strategies/busy_mom.py", "calm").unwrap_err();
            assert!(error.contains("running session"), "{key}: {error}");
            assert!(root.0.join("strategies/busy_mom.py").exists());
            assert_eq!(
                versions(&l, Kind::Strategy, "strategies/busy_mom.py").len(),
                1
            );
            drop(session);
        }
        assert!(delete_strategy_file_inner(&l, "busy_mom.py", &paths, "user").unwrap());
    }

    #[test]
    fn a_deleted_strategy_comes_back_with_its_history() {
        let (root, paths, l) = setup("delete-restore");
        make(&l, &paths, "keep.py", "v1\n");
        save_strategy_file_inner(&l, "keep.py", "v2\n".into(), &paths, "user").unwrap();
        delete_strategy_file_inner(&l, "keep.py", &paths, "user").unwrap();
        assert!(l.objects(Kind::Strategy, true)[0].renamed_to.is_none());

        strategy::restore_strategy(&l, &paths, "strategies/keep.py", 2, "user").unwrap();
        assert_eq!(
            fs::read_to_string(root.0.join("strategies/keep.py")).unwrap(),
            "v2\n"
        );
        assert_eq!(history(&l, &paths, &root, "keep.py").len(), 4);
    }

    #[test]
    fn deleting_every_strategy_does_not_bring_the_starter_back() {
        let (_root, paths, l) = setup("starter");
        let seeded = list_strategy_files_with(&paths, Some(&l)).unwrap();
        assert_eq!(seeded.len(), 1, "a first run gets a starter strategy");
        delete_strategy_file_inner(&l, &seeded[0].path, &paths, "user").unwrap();
        assert!(list_strategy_files_with(&paths, Some(&l))
            .unwrap()
            .is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_strategy_folder_cannot_be_renamed_or_deleted_through() {
        let (root, paths, l) = setup("links");
        let outside = root.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(root.0.join("strategies")).unwrap();
        fs::write(outside.join("victim.py"), "keep me\n").unwrap();
        std::os::unix::fs::symlink(&outside, root.0.join("strategies/link")).unwrap();
        std::os::unix::fs::symlink(
            outside.join("victim.py"),
            root.0.join("strategies/alias.py"),
        )
        .unwrap();
        for path in ["link/victim.py", "alias.py"] {
            assert!(delete_strategy_file_inner(&l, path, &paths, "user")
                .unwrap_err()
                .contains("link"));
            assert!(rename(&l, &paths, path, "stolen")
                .unwrap_err()
                .contains("link"));
        }
        assert!(
            create_strategy_file_inner(&l, "link/new.py", None, &paths, "user")
                .unwrap_err()
                .contains("link")
        );
        assert_eq!(
            fs::read_to_string(outside.join("victim.py")).unwrap(),
            "keep me\n"
        );
        assert!(!outside.join("new.py").exists() && !outside.join("stolen.py").exists());
    }

    #[test]
    fn the_record_follows_the_strategy_through_its_names_and_no_further() {
        let (root, paths, l) = setup("record");
        make(&l, &paths, "a.py", "one\n");
        let hash = Ledger::sha256_hex(b"one\n");
        log(
            &l,
            "strategy.backtest",
            "strategies/a.py",
            "Backtested strategies/a.py on X: return 1.00%, Sharpe 1.00, 2 trades",
            true,
            Some(&format!("strategy_version=1 strategy_hash={hash}")),
        );
        // The Copilot logs a session under the path it was given.
        log(
            &l,
            "strategy.start",
            "a.py",
            &strategy_worker::started_summary("a.py", "RELIANCE.NS", "1m", "paper", 2.0),
            true,
            None,
        );
        log(
            &l,
            "strategy.save",
            "strategies/a.py",
            "Saved strategies/a.py",
            true,
            None,
        );
        tick();
        rename(&l, &paths, "a.py", "b").unwrap();
        log(
            &l,
            "strategy.start",
            "strategies/b.py",
            &strategy_worker::started_summary("strategies/b.py", "TCS.NS", "5m", "zerodha", 1.0),
            true,
            Some("strategy_version=1 strategy_hash=abc"),
        );
        // A different strategy now takes the old name: what it does is not this one's.
        make(&l, &paths, "a.py", "another\n");
        log(
            &l,
            "strategy.backtest",
            "strategies/a.py",
            "Backtested another",
            true,
            None,
        );

        let record = strategy_record_inner(&l, &root.0, &paths, "b.py").unwrap();
        assert_eq!(record.path, "strategies/b.py");
        assert!(!record.truncated);
        let seen: Vec<_> = record
            .events
            .iter()
            .map(|e| {
                (
                    e.action.as_str(),
                    e.strategy_id.as_str(),
                    e.mode.as_deref(),
                    e.broker_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "strategy.start",
                    "strategies/b.py",
                    Some("live"),
                    Some("zerodha")
                ),
                (
                    "strategy.start",
                    "strategies/a.py",
                    Some("paper"),
                    Some("paper")
                ),
                ("strategy.backtest", "strategies/a.py", None, None),
            ]
        );
        assert_eq!(record.events[2].version, Some(1));
        assert_eq!(record.events[2].hash.as_deref(), Some(hash.as_str()));

        let newcomer = strategy_record_inner(&l, &root.0, &paths, "a.py").unwrap();
        assert_eq!(newcomer.events.len(), 1);
        assert_eq!(newcomer.events[0].summary, "Backtested another");
    }
}
