//! Where the app keeps its files, and which Python runs strategies, backtests, notebooks and ML.
//!
//! A *development* build (a debug build whose source checkout still exists) works inside the
//! checkout. Any other build is *installed*: its Python comes from the app's resource folder and its
//! files live in the operating system's app folders.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, Runtime};
use tokio::process::Command;

/// The folder in the app's resources that holds what Python needs. `bundle.resources` in
/// `tauri.conf.json` fills it: `apex-python/` with the sources and `python/<arch>/` with the
/// interpreter `scripts/fetch-python.sh` downloaded.
const BUNDLE_DIR: &str = "pyruntime";

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    /// The source checkout; only a development build has one.
    dev_root: Option<PathBuf>,
    work_root: PathBuf,
    config_dir: PathBuf,
    config_file: PathBuf,
    python_root: PathBuf,
    data_dir: PathBuf,
    models_dir: PathBuf,
    strategies_dir: PathBuf,
    resource_dir: Option<PathBuf>,
}

/// The folders [`RuntimePaths`] is laid out from. The app folders may be unavailable, which only
/// matters to an installed build.
struct Locations {
    resource_dir: Option<PathBuf>,
    dev_root: Option<PathBuf>,
    app_data_dir: Result<PathBuf, String>,
    app_config_dir: Result<PathBuf, String>,
}

impl RuntimePaths {
    pub fn resolve<R: Runtime>(app: &AppHandle<R>) -> Result<Self, String> {
        Self::from_locations(Locations {
            resource_dir: app.path().resource_dir().ok(),
            dev_root: dev_source_root(),
            app_data_dir: app
                .path()
                .app_local_data_dir()
                .or_else(|_| app.path().app_data_dir())
                .map_err(|error| format!("Failed to resolve app data directory: {error}")),
            app_config_dir: app
                .path()
                .app_config_dir()
                .map_err(|error| format!("Failed to resolve app config directory: {error}")),
        })
    }

    fn from_locations(locations: Locations) -> Result<Self, String> {
        let Locations {
            resource_dir,
            dev_root,
            app_data_dir,
            app_config_dir,
        } = locations;

        let (work_root, config_dir) = match &dev_root {
            Some(root) => (root.clone(), root.join("config")),
            None => (app_data_dir?, app_config_dir?),
        };
        let work_root = ensure_dir_exists(&work_root)?;
        let config_dir = ensure_dir_exists(&config_dir)?;
        let python_root = match &dev_root {
            Some(root) => root.join("apex-python"),
            // Missing sources do not stop the app: manual trading needs no Python, and
            // `apply_python_env` explains the problem when Python is asked for.
            None => resource_dir
                .as_deref()
                .unwrap_or(&work_root)
                .join(BUNDLE_DIR)
                .join("apex-python"),
        };

        let data_dir = ensure_dir_exists(&work_root.join("data"))?;
        let models_dir = ensure_dir_exists(&work_root.join("models"))?;
        let strategies_dir = ensure_dir_exists(&work_root.join("strategies"))?;

        Ok(Self {
            dev_root,
            config_file: config_dir.join("apex.toml"),
            config_dir,
            work_root,
            python_root,
            data_dir,
            models_dir,
            strategies_dir,
            resource_dir,
        })
    }

    /// Paths rooted in one directory, for tests that need storage without a Tauri app.
    #[cfg(test)]
    pub fn for_test(root: &Path) -> Self {
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).expect("create test data dir");
        Self {
            dev_root: Some(root.to_path_buf()),
            work_root: root.to_path_buf(),
            config_dir: root.join("config"),
            config_file: root.join("config").join("apex.toml"),
            python_root: root.join("apex-python"),
            data_dir,
            models_dir: root.join("models"),
            strategies_dir: root.join("strategies"),
            resource_dir: None,
        }
    }

    pub fn work_root(&self) -> &Path {
        &self.work_root
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn config_file(&self) -> &Path {
        &self.config_file
    }

    pub fn python_root(&self) -> &Path {
        &self.python_root
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    pub fn strategies_dir(&self) -> &Path {
        &self.strategies_dir
    }

    pub fn resource_dir(&self) -> Option<&Path> {
        self.resource_dir.as_deref()
    }

    /// True for an installed build, which runs from its resources and the OS app folders.
    pub fn is_bundled(&self) -> bool {
        self.dev_root.is_none()
    }

    /// Where this build's own interpreter is, whether or not it is there.
    fn bundled_interpreter(&self) -> Option<PathBuf> {
        let root = self
            .resource_dir
            .as_deref()?
            .join(BUNDLE_DIR)
            .join("python")
            .join(std::env::consts::ARCH);
        Some(if cfg!(windows) {
            root.join("python.exe")
        } else {
            root.join("bin").join("python3")
        })
    }

    pub fn resolve_user_relative_path<P: AsRef<Path>>(&self, path: P) -> PathBuf {
        let path = path.as_ref();
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.work_root.join(path)
        }
    }

    /// Inverse of [`resolve_user_relative_path`]: the path as the trainer and strategy files
    /// should name it (relative to `work_root`, e.g. `data/exports/X.csv`).
    pub fn to_user_relative_path<P: AsRef<Path>>(&self, path: P) -> String {
        let path = path.as_ref();
        path.strip_prefix(&self.work_root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string()
    }
}

/// The checkout this binary was built from, in a debug build where it still exists.
#[cfg(debug_assertions)]
fn dev_source_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .filter(|root| root.join("apex-python").is_dir())
        .map(Path::to_path_buf)
}

/// A release build has no checkout: no path of the machine that built it takes part in the lookup.
#[cfg(not(debug_assertions))]
fn dev_source_root() -> Option<PathBuf> {
    None
}

/// The checkout, for tests that run the project's real Python code.
#[cfg(test)]
pub fn repo_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "Unable to determine repository root".to_string())
}

/// Keep the current folder (the work folder) off Python's import path, so a file the user or the
/// Copilot can write there is not imported, by its own name or in place of a shipped module. Call
/// after [`apply_python_env`] and before `-m` or `-c`. An interpreter too old to know `-P` (before
/// 3.11) refuses to start rather than ignore it.
pub fn import_only_shipped(command: &mut Command) {
    command.arg("-P");
    let set = command
        .as_std()
        .get_envs()
        .find(|(name, _)| *name == "PYTHONPATH")
        .and_then(|(_, value)| value.map(OsString::from));
    // A relative (or empty) PYTHONPATH entry would put the current folder straight back.
    if let Some(set) = set {
        let absolute = std::env::split_paths(&set).filter(|path| path.is_absolute());
        if let Ok(joined) = std::env::join_paths(absolute) {
            command.env("PYTHONPATH", joined);
        }
    }
}

/// Give a Python process the project's sources. The interpreter shipped with the app is also kept
/// apart from the user's own Python settings (an AppImage launcher, for one, sets `PYTHONHOME`),
/// and an installed build never lets Python write byte-code into the application itself.
pub fn apply_python_env(
    command: &mut Command,
    runtime_paths: &RuntimePaths,
    python: &Path,
) -> Result<(), String> {
    let python_path = build_python_path(runtime_paths)?;
    if runtime_paths.bundled_interpreter().as_deref() == Some(python) {
        command
            .env("PYTHONPATH", runtime_paths.python_root())
            .env("PYTHONNOUSERSITE", "1")
            .env_remove("PYTHONHOME");
    } else {
        command.env("PYTHONPATH", python_path);
    }
    if runtime_paths.is_bundled() {
        command.env(
            "PYTHONPYCACHEPREFIX",
            runtime_paths.work_root().join("pycache"),
        );
    }
    Ok(())
}

fn build_python_path(runtime_paths: &RuntimePaths) -> Result<OsString, String> {
    let sources = runtime_paths.python_root();
    if runtime_paths.is_bundled() && !sources.join("apex_sdk").is_dir() {
        return Err(format!(
            "The Python sources (apex_sdk) are missing from this installation: expected them in {}. Reinstall APEX Terminal.",
            sources.display()
        ));
    }

    let mut paths = vec![sources.to_path_buf()];
    if let Some(existing) = std::env::var_os("PYTHONPATH") {
        paths.extend(std::env::split_paths(&existing));
    }

    std::env::join_paths(paths).map_err(|e| format!("Failed to build PYTHONPATH: {e}"))
}

/// The interpreter to run. `primary_env` and `fallback_envs` name the variables a user can set.
pub fn resolve_python_executable(
    runtime_paths: &RuntimePaths,
    primary_env: &str,
    fallback_envs: &[&str],
) -> Result<PathBuf, String> {
    let configured = std::iter::once(primary_env)
        .chain(fallback_envs.iter().copied())
        .map(|env_name| (env_name, std::env::var(env_name).ok()))
        .collect::<Vec<_>>();
    let borrowed = configured
        .iter()
        .map(|(env_name, value)| (*env_name, value.as_deref()))
        .collect::<Vec<_>>();

    resolve_configured(runtime_paths, &borrowed)
}

pub fn enrich_python_error(message: &str, env_vars: &[&str]) -> String {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if trimmed.contains("ModuleNotFoundError") || trimmed.contains("No module named") {
        let env_list = env_vars.join(" or ");
        return format!(
            "{trimmed}. APEX's bundled Python does not include the ML packages yet: install the `apex-python` dependencies into a Python 3.11 or newer environment and set {env_list} to the full path of its interpreter."
        );
    }

    trimmed.to_string()
}

/// Pick the interpreter, in this order:
///
/// 1. a configured *path* (or command other than a bare `python`/`python3`): the user chose it;
/// 2. in a development build, the checkout's virtualenv;
/// 3. the interpreter shipped in the app's resources;
/// 4. a configured bare `python`/`python3`, found on `PATH`;
/// 5. in a development build, `python`/`python3` on `PATH`. An installed build stops with an error.
fn resolve_configured(
    runtime_paths: &RuntimePaths,
    configured: &[(&str, Option<&str>)],
) -> Result<PathBuf, String> {
    let chosen = configured.iter().find_map(|(env_name, value)| {
        let raw = value.map(str::trim).filter(|value| !value.is_empty())?;
        Some((*env_name, raw))
    });

    if let Some((env_name, raw)) = chosen.filter(|(_, raw)| !is_generic_python_command(raw)) {
        let command = resolve_command_path(runtime_paths.work_root(), raw);
        if looks_like_path(raw) && !command.exists() {
            return Err(format!(
                "Configured {env_name} does not exist: {}",
                command.display()
            ));
        }
        return Ok(command);
    }

    let virtualenv = runtime_paths
        .dev_root
        .as_deref()
        .and_then(|root| first_existing_path(&python_executable_candidates(root)));
    if let Some(found) = virtualenv {
        return Ok(found);
    }

    let bundled = runtime_paths.bundled_interpreter();
    if let Some(found) = bundled.as_ref().filter(|path| path.is_file()) {
        return Ok(found.clone());
    }

    if let Some((_, raw)) = chosen {
        return Ok(PathBuf::from(raw));
    }
    if !runtime_paths.is_bundled() {
        return Ok(PathBuf::from(default_python_command()));
    }

    let expected = bundled.map_or_else(
        || "its resource folder".to_string(),
        |path| path.display().to_string(),
    );
    let variable = configured
        .first()
        .map_or("APEX_STRATEGY_PYTHON_PATH", |(env_name, _)| env_name);
    Err(format!(
        "No Python interpreter is available. APEX Terminal should include one at {expected}, but it is not there. Reinstall APEX Terminal, or set {variable} to the full path of a Python 3.11 or newer interpreter."
    ))
}

fn python_executable_candidates(repo_root: &Path) -> Vec<PathBuf> {
    let python_root = repo_root.join("apex-python");
    [
        python_root.join(".venv"),
        repo_root.join(".venv"),
        python_root.join("venv"),
        repo_root.join("venv"),
    ]
    .into_iter()
    .map(|venv_root| venv_python_path(&venv_root))
    .collect()
}

fn venv_python_path(venv_root: &Path) -> PathBuf {
    if cfg!(windows) {
        venv_root.join("Scripts").join("python.exe")
    } else {
        venv_root.join("bin").join("python")
    }
}

fn first_existing_path(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates
        .iter()
        .find(|candidate| candidate.exists())
        .cloned()
}

fn resolve_command_path(base: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else if looks_like_path(raw) {
        base.join(path)
    } else {
        path
    }
}

fn looks_like_path(raw: &str) -> bool {
    raw.starts_with('.') || raw.contains('/') || raw.contains('\\')
}

fn is_generic_python_command(raw: &str) -> bool {
    matches!(
        raw.to_ascii_lowercase().as_str(),
        "python" | "python3" | "python.exe" | "python3.exe"
    )
}

fn default_python_command() -> &'static str {
    if cfg!(windows) {
        "python"
    } else {
        "python3"
    }
}

fn ensure_dir_exists(path: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(path).map_err(|error| {
        format!(
            "Failed to create runtime directory {}: {error}",
            path.display()
        )
    })?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "apex-python-runtime-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn prefers_local_virtualenv_for_generic_python_placeholder() {
        let root = test_root("generic-placeholder");
        let expected = root.join("apex-python").join(if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        });
        fs::create_dir_all(expected.parent().expect("virtualenv parent"))
            .expect("create virtualenv directory");
        fs::write(&expected, "#!/usr/bin/env python\n").expect("write fake interpreter");

        let resolved = resolve_configured(
            &RuntimePaths::for_test(&root),
            &[("APEX_TEST_PYTHON_PATH", Some("python3"))],
        )
        .expect("resolve interpreter");

        assert_eq!(resolved, expected);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn normalizes_repo_relative_interpreter_paths() {
        let root = test_root("relative-path");
        let expected = root.join("apex-python").join(if cfg!(windows) {
            ".venv/Scripts/python.exe"
        } else {
            ".venv/bin/python"
        });
        fs::create_dir_all(expected.parent().expect("interpreter parent"))
            .expect("create interpreter directory");
        fs::write(&expected, "#!/usr/bin/env python\n").expect("write fake interpreter");

        let resolved = resolve_configured(
            &RuntimePaths::for_test(&root),
            &[(
                "APEX_TEST_PYTHON_PATH",
                Some("apex-python/.venv/bin/python"),
            )],
        )
        .expect("resolve interpreter");

        assert_eq!(resolved, expected);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_missing_configured_interpreter_paths() {
        let root = test_root("missing-path");
        fs::create_dir_all(&root).expect("create root directory");

        let error = resolve_configured(
            &RuntimePaths::for_test(&root),
            &[(
                "APEX_TEST_PYTHON_PATH",
                Some("apex-python/.venv/bin/python"),
            )],
        )
        .expect_err("expected missing interpreter error");

        assert!(error.contains("APEX_TEST_PYTHON_PATH"));
        assert!(error.contains("apex-python/.venv/bin/python"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn exported_paths_resolve_back_to_the_same_file() {
        let root = test_root("user-relative");
        let paths = RuntimePaths::for_test(&root);
        let file = paths.data_dir().join("exports").join("AAPL_1d.csv");
        let rel = paths.to_user_relative_path(&file);
        assert_eq!(rel, "data/exports/AAPL_1d.csv");
        assert_eq!(paths.resolve_user_relative_path(&rel), file);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn falls_back_to_default_python_when_no_env_or_virtualenv_exists() {
        let root = test_root("default-python");
        fs::create_dir_all(&root).expect("create root directory");

        let resolved = resolve_configured(&RuntimePaths::for_test(&root), &[])
            .expect("resolve fallback interpreter");

        assert_eq!(resolved, PathBuf::from(default_python_command()));

        let _ = fs::remove_dir_all(root);
    }

    // ── Installed builds ──

    /// A resource folder and OS app folders as an installed build sees them: no source checkout.
    struct Installed {
        root: PathBuf,
    }

    impl Installed {
        fn new(label: &str) -> Self {
            let root = test_root(label);
            fs::create_dir_all(root.join("resources")).expect("create resources");
            Self { root }
        }

        fn resources(&self) -> PathBuf {
            self.root.join("resources")
        }

        fn with_sources(self) -> Self {
            fs::create_dir_all(self.resources().join("pyruntime/apex-python/apex_sdk"))
                .expect("create sources");
            self
        }

        fn with_interpreter(self) -> Self {
            touch(&bundled_in(&self.resources()));
            self
        }

        fn paths(&self) -> RuntimePaths {
            RuntimePaths::from_locations(Locations {
                resource_dir: Some(self.resources()),
                dev_root: None,
                app_data_dir: Ok(self.root.join("app-data")),
                app_config_dir: Ok(self.root.join("app-config")),
            })
            .expect("installed runtime paths")
        }
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn bundled_in(resources: &Path) -> PathBuf {
        resources
            .join("pyruntime")
            .join("python")
            .join(std::env::consts::ARCH)
            .join(if cfg!(windows) {
                "python.exe"
            } else {
                "bin/python3"
            })
    }

    fn touch(file: &Path) {
        fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
        fs::write(file, "").expect("write file");
    }

    #[test]
    fn an_installed_build_runs_from_its_resources_and_the_os_app_folders() {
        let app = Installed::new("installed")
            .with_sources()
            .with_interpreter();
        let paths = app.paths();

        assert!(paths.is_bundled());
        assert_eq!(
            paths.python_root(),
            app.resources().join("pyruntime/apex-python")
        );
        assert_eq!(paths.work_root(), app.root.join("app-data"));
        assert_eq!(paths.config_file(), app.root.join("app-config/apex.toml"));
        assert!(paths.data_dir().is_dir());
        assert_eq!(
            resolve_configured(&paths, &[]).expect("bundled interpreter"),
            bundled_in(&app.resources())
        );
    }

    #[test]
    fn the_bare_name_python3_does_not_displace_the_bundled_interpreter() {
        let app = Installed::new("generic-bundled")
            .with_sources()
            .with_interpreter();
        let resolved =
            resolve_configured(&app.paths(), &[("APEX_ML_PYTHON_PATH", Some("python3"))])
                .expect("bundled interpreter");
        assert_eq!(resolved, bundled_in(&app.resources()));
    }

    #[test]
    fn a_configured_interpreter_path_wins_over_the_bundled_one() {
        let app = Installed::new("configured-wins")
            .with_sources()
            .with_interpreter();
        let own = app.root.join("ml-env").join("python");
        touch(&own);
        let own_text = own.to_string_lossy().to_string();
        let resolved = resolve_configured(
            &app.paths(),
            &[
                ("APEX_ML_PYTHON_PATH", Some("  ")),
                ("APEX_STRATEGY_PYTHON_PATH", Some(own_text.as_str())),
            ],
        )
        .expect("configured interpreter");
        assert_eq!(resolved, own);
    }

    #[test]
    fn a_relative_interpreter_path_in_an_installed_build_is_read_from_the_work_folder() {
        let app = Installed::new("relative-installed").with_sources();
        let paths = app.paths();
        let own = paths.work_root().join("env/bin/python");
        touch(&own);
        let resolved =
            resolve_configured(&paths, &[("APEX_ML_PYTHON_PATH", Some("env/bin/python"))])
                .expect("configured interpreter");
        assert_eq!(resolved, own);
    }

    #[test]
    fn an_installed_build_with_no_interpreter_says_what_is_missing_and_what_to_do() {
        let app = Installed::new("no-interpreter").with_sources();
        let error = resolve_configured(&app.paths(), &[("APEX_STRATEGY_PYTHON_PATH", None)])
            .expect_err("there is nothing to run");
        let expected = bundled_in(&app.resources());
        assert!(error.contains(&expected.display().to_string()), "{error}");
        assert!(error.contains("APEX_STRATEGY_PYTHON_PATH"), "{error}");
        assert!(error.contains("3.11"), "{error}");
        assert!(error.contains("Reinstall"), "{error}");
    }

    #[test]
    fn without_a_bundle_an_installed_build_uses_python_from_path_only_when_asked_to() {
        let app = Installed::new("asked-for-path").with_sources();
        let resolved =
            resolve_configured(&app.paths(), &[("APEX_ML_PYTHON_PATH", Some("python3"))])
                .expect("the user asked for python3");
        assert_eq!(resolved, PathBuf::from("python3"));
    }

    #[test]
    fn an_installed_build_without_python_sources_still_starts_and_explains_when_python_is_used() {
        let app = Installed::new("no-sources").with_interpreter();
        let paths = app.paths();
        let error = build_python_path(&paths).expect_err("sources are missing");
        assert!(error.contains("apex_sdk"), "{error}");
        assert!(error.contains("Reinstall"), "{error}");
    }

    // ── Development builds ──

    /// A checkout, plus the copy of the bundle resources `cargo build` leaves next to the binary.
    fn checkout(label: &str) -> PathBuf {
        let root = test_root(label);
        fs::create_dir_all(root.join("repo/apex-python/apex_sdk")).expect("create checkout");
        fs::create_dir_all(root.join("target/pyruntime/apex-python/apex_sdk"))
            .expect("create resource copy");
        touch(&bundled_in(&root.join("target")));
        root
    }

    fn development(root: &Path) -> RuntimePaths {
        RuntimePaths::from_locations(Locations {
            resource_dir: Some(root.join("target")),
            dev_root: Some(root.join("repo")),
            app_data_dir: Err("not used in development".into()),
            app_config_dir: Err("not used in development".into()),
        })
        .expect("development runtime paths")
    }

    #[test]
    fn a_development_build_prefers_the_checkout_and_its_virtualenv_to_the_copied_resources() {
        let root = checkout("dev-venv");
        let repo = root.join("repo");
        let venv = venv_python_path(&repo.join("apex-python/.venv"));
        touch(&venv);
        let paths = development(&root);

        assert!(!paths.is_bundled());
        assert_eq!(paths.python_root(), repo.join("apex-python"));
        assert_eq!(paths.work_root(), repo);
        assert_eq!(resolve_configured(&paths, &[]).expect("venv"), venv);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_development_build_without_a_virtualenv_uses_the_bundled_interpreter() {
        let root = checkout("dev-bundled");
        let resolved = resolve_configured(&development(&root), &[]).expect("bundle");
        assert_eq!(resolved, bundled_in(&root.join("target")));
        let _ = fs::remove_dir_all(root);
    }

    // ── The environment Python is started with ──

    fn env_of(command: &tokio::process::Command, name: &str) -> Option<Option<OsString>> {
        command
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.map(OsString::from))
    }

    #[test]
    fn an_isolated_run_drops_the_entries_that_lead_back_to_the_current_folder() {
        let sources = std::env::temp_dir().join("apex-python");
        let mut command = tokio::process::Command::new("unused");
        let set = std::env::join_paths([sources.as_path(), Path::new("."), Path::new("")])
            .expect("a path list");
        command.env("PYTHONPATH", set);

        import_only_shipped(&mut command);

        assert_eq!(
            env_of(&command, "PYTHONPATH"),
            Some(Some(sources.into_os_string())),
            "only the absolute entry"
        );
        assert!(command.as_std().get_args().any(|arg| arg == "-P"));
    }

    #[test]
    fn the_bundled_interpreter_is_isolated_and_never_writes_into_the_application() {
        let app = Installed::new("env-bundled")
            .with_sources()
            .with_interpreter();
        let paths = app.paths();
        let mut command = tokio::process::Command::new("unused");
        apply_python_env(&mut command, &paths, &bundled_in(&app.resources())).expect("environment");

        assert_eq!(
            env_of(&command, "PYTHONPATH"),
            Some(Some(paths.python_root().as_os_str().to_os_string())),
            "only the bundled sources"
        );
        assert_eq!(env_of(&command, "PYTHONHOME"), Some(None), "removed");
        assert_eq!(env_of(&command, "PYTHONNOUSERSITE"), Some(Some("1".into())));
        assert_eq!(
            env_of(&command, "PYTHONPYCACHEPREFIX"),
            Some(Some(paths.work_root().join("pycache").into_os_string()))
        );
    }

    #[test]
    fn a_development_interpreter_keeps_the_users_environment() {
        let root = test_root("env-dev");
        fs::create_dir_all(root.join("apex-python")).expect("create sources");
        let paths = RuntimePaths::for_test(&root);
        let mut command = tokio::process::Command::new("unused");
        apply_python_env(&mut command, &paths, Path::new("python3")).expect("environment");

        assert_eq!(
            env_of(&command, "PYTHONPATH"),
            Some(Some(build_python_path(&paths).expect("python path")))
        );
        assert_eq!(env_of(&command, "PYTHONHOME"), None);
        assert_eq!(env_of(&command, "PYTHONPYCACHEPREFIX"), None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_package_is_explained_without_assuming_a_source_checkout() {
        let text = enrich_python_error(
            "ModuleNotFoundError: No module named 'sklearn'",
            &["APEX_ML_PYTHON_PATH"],
        );
        assert!(text.contains("APEX_ML_PYTHON_PATH"), "{text}");
        assert!(
            text.contains("bundled Python does not include the ML packages"),
            "{text}"
        );
    }

    // ── What the installer contains ──

    /// Lay the bundle resources of tauri.conf.json out in `into`, with Tauri's own path rules.
    fn assemble_resources(into: &Path) -> Vec<PathBuf> {
        let package = Path::new(env!("CARGO_MANIFEST_DIR"));
        let config: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(package.join("tauri.conf.json")).expect("read tauri.conf.json"),
        )
        .expect("parse tauri.conf.json");
        let map: std::collections::HashMap<String, String> = config["bundle"]["resources"]
            .as_object()
            .expect("bundle.resources maps each source to a fixed place")
            .iter()
            .map(|(source, target)| {
                (
                    package.join(source).to_string_lossy().to_string(),
                    target.as_str().expect("target path").to_string(),
                )
            })
            .collect();
        tauri_utils::resources::ResourcePaths::from_map(&map, true)
            .iter()
            .map(|resource| {
                let resource = resource.expect("every bundled resource exists");
                let destination = into.join(resource.target());
                fs::create_dir_all(destination.parent().expect("parent")).expect("create folder");
                fs::copy(resource.path(), &destination).expect("copy resource");
                resource.target().to_path_buf()
            })
            .collect()
    }

    fn collect_python_files(directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).expect("read package") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "__pycache__") {
                    collect_python_files(&path, found);
                }
            } else if path.extension().is_some_and(|ext| ext == "py") {
                found.push(path);
            }
        }
    }

    #[test]
    fn the_installer_puts_the_python_sources_and_interpreter_where_the_app_looks() {
        let app = Installed::new("assembled");
        let targets = assemble_resources(&app.resources());
        let sources = repo_root().expect("checkout").join("apex-python");

        let mut expected = Vec::new();
        for package in ["apex_sdk", "runtime", "ml"] {
            collect_python_files(&sources.join(package), &mut expected);
        }
        assert!(!expected.is_empty());
        for file in expected {
            let relative = file.strip_prefix(&sources).expect("inside apex-python");
            assert!(
                app.resources()
                    .join("pyruntime/apex-python")
                    .join(relative)
                    .is_file(),
                "{} is not bundled",
                relative.display()
            );
        }
        // The fetch script fills apex-tauri/resources/python; whatever is there lands here.
        assert!(
            targets.contains(&PathBuf::from("pyruntime/python/.gitkeep")),
            "{targets:?}"
        );
        for target in &targets {
            let text = target.to_string_lossy();
            assert!(!text.contains("_up_"), "{text}");
            assert!(!text.contains("__pycache__"), "{text}");
            assert!(!text.contains(".venv"), "{text}");
        }
        assert!(build_python_path(&app.paths()).is_ok());
    }

    /// The strategy runner needs only the standard library and the bundled sources, which is what
    /// an installed build has. Skipped when there is no `python3` to try it with.
    #[test]
    fn the_bundled_sources_load_the_strategy_runner_with_no_installed_packages() {
        let app = Installed::new("bare-python");
        assemble_resources(&app.resources());
        let output = std::process::Command::new(default_python_command())
            .env("PYTHONPATH", app.resources().join("pyruntime/apex-python"))
            .args(["-S", "-B", "-c", "import apex_sdk, runtime.event_bridge"])
            .current_dir(&app.root)
            .output();
        match output {
            Ok(output) => assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) => eprintln!("skipping: could not start python: {error}"),
        }
    }
}
