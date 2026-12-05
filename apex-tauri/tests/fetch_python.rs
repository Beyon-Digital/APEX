//! `scripts/fetch-python.sh`, run against archives made here and served from `file://`. Nothing is
//! downloaded from the network.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};

const VERSION: &str = "3.12.0";
const RELEASE: &str = "20990101";
const ARM_MAC: &str = "aarch64-apple-darwin";
const INTEL_MAC: &str = "x86_64-apple-darwin";
const LINUX: &str = "x86_64-unknown-linux-gnu";
const WINDOWS: &str = "x86_64-pc-windows-msvc";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repository root")
        .to_path_buf()
}

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("apex-fetch-{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("releases").join(RELEASE)).expect("create fixtures");
        Self { root }
    }

    fn dest(&self) -> PathBuf {
        self.root.join("dest")
    }

    /// Pack `python/` holding `files` (and `links` as symbolic links) like a release archive, and
    /// return its checksum.
    fn archive(&self, triple: &str, files: &[(&str, &str)], links: &[(&str, &str)]) -> String {
        let staging = self.root.join(format!("staging-{triple}"));
        for (path, content) in files {
            let file = staging.join("python").join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
            fs::write(file, content).expect("write file");
        }
        for (link, target) in links {
            std::os::unix::fs::symlink(target, staging.join("python").join(link)).expect("link");
        }
        let name = format!("cpython-{VERSION}+{RELEASE}-{triple}-install_only_stripped.tar.gz");
        let archive = self.root.join("releases").join(RELEASE).join(name);
        let status = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&staging)
            .arg("python")
            .status()
            .expect("run tar");
        assert!(status.success());
        hex::encode(Sha256::digest(fs::read(archive).expect("read archive")))
    }

    /// A plausible Unix interpreter archive, with the links the real ones have.
    fn unix_archive(&self, triple: &str) -> String {
        self.archive(
            triple,
            &[
                ("bin/python3.12", triple),
                ("lib/python3.12/os.py", "# os"),
                ("share/terminfo/x/xterm", "terminfo"),
            ],
            &[("bin/python3", "python3.12")],
        )
    }

    fn fetch(&self, target: &str, pins: &[(&str, &str)]) -> Output {
        let mut text = format!("# test pins\nPYTHON_VERSION={VERSION}\nPBS_RELEASE={RELEASE}\n");
        for (triple, checksum) in pins {
            text.push_str(&format!("{triple}={checksum}\n"));
        }
        let pins_file = self.root.join("pins");
        fs::write(&pins_file, text).expect("write pins");
        Command::new("bash")
            .arg(repo().join("scripts/fetch-python.sh"))
            .args(["--target", target])
            .arg("--dest")
            .arg(self.dest())
            .arg("--pins")
            .arg(pins_file)
            .arg("--base-url")
            .arg(format!("file://{}", self.root.join("releases").display()))
            .output()
            .expect("run fetch-python.sh")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_success(output: &Output) {
    assert!(output.status.success(), "{}", stderr(output));
}

fn assert_failure(output: &Output, message: &str) {
    assert!(!output.status.success(), "the script should have failed");
    assert!(stderr(output).contains(message), "{}", stderr(output));
}

#[test]
fn it_refuses_to_run_until_every_checksum_is_filled_in() {
    let sandbox = Sandbox::new("unpinned");
    let arm = sandbox.unix_archive(ARM_MAC);
    sandbox.unix_archive(INTEL_MAC);

    for missing in ["", "TODO", &arm[..40]] {
        let output = sandbox.fetch(
            "universal-apple-darwin",
            &[(ARM_MAC, &arm), (INTEL_MAC, missing)],
        );
        assert_failure(
            &output,
            &format!("No SHA-256 checksum is pinned for {INTEL_MAC}"),
        );
        assert!(!sandbox.dest().exists(), "nothing may be installed");
    }
}

#[test]
fn an_archive_that_does_not_match_its_checksum_changes_nothing() {
    let sandbox = Sandbox::new("mismatch");
    sandbox.unix_archive(LINUX);
    let earlier = sandbox.dest().join("x86_64/bin/python3");
    fs::create_dir_all(earlier.parent().expect("parent")).expect("create folder");
    fs::write(&earlier, "earlier").expect("write earlier interpreter");

    let output = sandbox.fetch(LINUX, &[(LINUX, &"0".repeat(64))]);

    assert_failure(&output, "Checksum mismatch");
    assert_eq!(fs::read_to_string(earlier).expect("still there"), "earlier");
}

#[test]
fn a_verified_archive_is_laid_out_by_architecture_without_links() {
    let sandbox = Sandbox::new("layout");
    let checksum = sandbox.unix_archive(LINUX);
    fs::create_dir_all(sandbox.dest().join("aarch64")).expect("an earlier target");
    fs::write(sandbox.dest().join(".gitkeep"), "keep").expect("placeholder");

    assert_success(&sandbox.fetch(LINUX, &[(LINUX, &checksum)]));

    let python = sandbox.dest().join("x86_64/bin/python3");
    assert!(fs::symlink_metadata(&python)
        .expect("interpreter")
        .is_file());
    assert_eq!(fs::read_to_string(python).expect("read"), LINUX);
    assert!(sandbox.dest().join("x86_64/lib/python3.12/os.py").is_file());
    assert!(!sandbox.dest().join("x86_64/share/terminfo").exists());
    assert!(
        !sandbox.dest().join("aarch64").exists(),
        "an interpreter for another target must not ship"
    );
    assert!(sandbox.dest().join(".gitkeep").is_file());
}

#[test]
fn the_universal_mac_app_gets_an_interpreter_for_each_half() {
    let sandbox = Sandbox::new("universal");
    let arm = sandbox.unix_archive(ARM_MAC);
    let intel = sandbox.unix_archive(INTEL_MAC);

    assert_success(&sandbox.fetch(
        "universal-apple-darwin",
        &[(ARM_MAC, &arm), (INTEL_MAC, &intel)],
    ));

    for (arch, triple) in [("aarch64", ARM_MAC), ("x86_64", INTEL_MAC)] {
        let python = sandbox.dest().join(arch).join("bin/python3");
        assert_eq!(fs::read_to_string(python).expect("read"), triple);
    }
}

#[test]
fn the_windows_interpreter_sits_at_the_top_of_its_folder() {
    let sandbox = Sandbox::new("windows");
    let checksum = sandbox.archive(WINDOWS, &[("python.exe", "exe")], &[]);

    assert_success(&sandbox.fetch(WINDOWS, &[(WINDOWS, &checksum)]));

    assert!(sandbox.dest().join("x86_64/python.exe").is_file());
}

#[test]
fn an_archive_without_an_interpreter_is_refused() {
    let sandbox = Sandbox::new("empty");
    let checksum = sandbox.archive(LINUX, &[("lib/readme", "no interpreter")], &[]);

    let output = sandbox.fetch(LINUX, &[(LINUX, &checksum)]);

    assert_failure(&output, "has no interpreter");
    assert!(!sandbox.dest().join("x86_64").exists());
}

#[test]
fn an_unknown_target_is_refused() {
    let sandbox = Sandbox::new("target");
    assert_failure(
        &sandbox.fetch("riscv64gc-unknown-linux-gnu", &[]),
        "Unsupported target",
    );
}

#[test]
fn the_release_workflow_fetches_a_pinned_interpreter_for_every_target() {
    let pins = fs::read_to_string(repo().join("scripts/python-runtime.pins")).expect("pins");
    for triple in [ARM_MAC, INTEL_MAC, LINUX, WINDOWS] {
        let checksum = pins
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{triple}=")))
            .unwrap_or_else(|| panic!("{triple} is not pinned"));
        assert_eq!(checksum.len(), 64, "{triple}");
        assert!(
            checksum
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{triple}"
        );
    }

    let workflow = fs::read_to_string(repo().join(".github/workflows/release.yml")).expect("yml");
    assert!(workflow.contains("scripts/fetch-python.sh --target"));
    for target in ["universal-apple-darwin", LINUX, WINDOWS] {
        assert!(
            workflow.contains(&format!("python_target: {target}")),
            "{target}"
        );
    }
}
