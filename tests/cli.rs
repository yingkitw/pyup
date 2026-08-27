use std::cmp::Ordering;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pyup"))
        .args(args)
        .output()
        .expect("failed to run pyup binary")
}

/// Run pyup with stdin piped from `input`.
fn run_with_stdin(args: &[&str], input: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_pyup"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn pyup");
    {
        let mut stdin = child.stdin.take().expect("failed to open stdin");
        stdin
            .write_all(input.as_bytes())
            .expect("failed to write stdin");
    }
    child.wait_with_output().expect("failed to wait for pyup")
}

/// Create a throwaway venv at `dir` with exactly one outdated package: six==1.16.0.
fn make_venv_with_six(dir: PathBuf) -> PathBuf {
    let _ = std::fs::remove_dir_all(&dir);
    let st = Command::new("python3")
        .args(["-m", "venv", dir.to_str().unwrap()])
        .status()
        .expect("failed to start python3");
    assert!(st.success(), "python3 -m venv failed");
    let py = dir.join("bin").join("python");
    let st = Command::new(&py)
        .args([
            "-m",
            "pip",
            "install",
            "--quiet",
            "--disable-pip-version-check",
            "six==1.16.0",
        ])
        .status()
        .expect("failed to start venv pip");
    assert!(st.success(), "installing six==1.16.0 failed");
    py
}

/// Shared throwaway venv with exactly one outdated package: six==1.16.0.
/// NOTE: `end_to_end_upgrade_in_one_call` mutates this venv (upgrades six).
/// Tests that need six to remain at 1.16.0 must use `venv_python_target` instead.
fn venv_python() -> PathBuf {
    static VENV: OnceLock<PathBuf> = OnceLock::new();
    VENV
        .get_or_init(|| {
            make_venv_with_six(std::env::temp_dir().join(format!("pyup-it-{}", std::process::id())))
        })
        .clone()
}

/// Isolated throwaway venv for tests that must observe six==1.16.0 as outdated
/// without racing with the mutating end-to-end test.
fn venv_python_target() -> PathBuf {
    static VENV: OnceLock<PathBuf> = OnceLock::new();
    VENV
        .get_or_init(|| {
            make_venv_with_six(std::env::temp_dir().join(format!("pyup-it-target-{}", std::process::id())))
        })
        .clone()
}

/// Isolated throwaway venv for the mutating interactive test.
fn venv_python_interactive() -> PathBuf {
    static VENV: OnceLock<PathBuf> = OnceLock::new();
    VENV
        .get_or_init(|| {
            make_venv_with_six(std::env::temp_dir().join(format!("pyup-it-interactive-{}", std::process::id())))
        })
        .clone()
}

/// Create a uv-managed venv at `dir` with six==1.16.0.
/// uv venvs don't include pip, so they require `--uv` to work with pyup.
fn make_uv_venv_with_six(dir: PathBuf) -> PathBuf {
    let _ = std::fs::remove_dir_all(&dir);
    let st = Command::new("uv")
        .args(["venv", dir.to_str().unwrap()])
        .status()
        .expect("failed to run uv venv");
    assert!(st.success(), "uv venv failed");
    let py = dir.join("bin").join("python");
    let st = Command::new("uv")
        .args(["pip", "install", "--python", py.to_str().unwrap(), "six==1.16.0"])
        .status()
        .expect("failed to run uv pip install");
    assert!(st.success(), "uv pip install six==1.16.0 failed");
    py
}

/// Isolated uv-managed venv for --uv tests.
fn venv_python_uv() -> PathBuf {
    static VENV: OnceLock<PathBuf> = OnceLock::new();
    VENV
        .get_or_init(|| {
            make_uv_venv_with_six(std::env::temp_dir().join(format!("pyup-it-uv-{}", std::process::id())))
        })
        .clone()
}

/// Get installed version of `pkg` using uv pip show (for uv venvs without pip).
fn installed_version_uv(py: &PathBuf, pkg: &str) -> String {
    let out = Command::new("uv")
        .args(["pip", "show", "--python", py.to_str().unwrap(), pkg])
        .output()
        .expect("failed to run uv pip show");
    assert!(out.status.success(), "uv pip show {pkg} failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.starts_with("Version:"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
        .expect("no Version line in uv pip show output")
}

fn installed_version(py: &PathBuf, pkg: &str) -> String {
    let out = Command::new(py)
        .args(["-m", "pip", "show", pkg])
        .output()
        .expect("failed to run pip show");
    assert!(out.status.success(), "pip show {pkg} failed");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|l| l.starts_with("Version:"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
        .expect("no Version line in pip show output")
}

#[test]
fn help_and_version() {
    let out = run(&["--help"]);
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Usage: pyup"), "{s}");
    assert!(s.contains("--dry-run"));
    assert!(s.contains("--check"));
    assert!(s.contains("--skip"));
    assert!(s.contains("--pre"));
    assert!(s.contains("--uv"));
    assert!(s.contains("--upgrade-strategy"));

    let out = run(&["--version"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("0.1.0"));
}

#[test]
fn fails_cleanly_on_missing_python() {
    let out = run(&["-p", "/definitely/not/a/python", "--dry-run"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("error:"));
}

#[test]
fn skip_flag_excludes_package() {
    let py = venv_python();
    let out = run(&[
        "-p",
        py.to_str().unwrap(),
        "--skip",
        "six",
        "--skip",
        "setuptools",
        "--dry-run",
    ]);
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("All packages are up to date."), "{s}");
    assert!(!s.contains("-> "), "nothing should be listed outdated: {s}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("skip six"));
}

#[test]
fn warns_on_unknown_package() {
    let py = venv_python();
    let out = run(&[
        "-p",
        py.to_str().unwrap(),
        "definitely-not-a-real-pkg",
        "--dry-run",
    ]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not installed"));
    assert!(String::from_utf8_lossy(&out.stdout).contains("All packages are up to date."));
}

#[test]
fn json_output_shape() {
    let py = venv_python_target();
    let py = py.to_str().unwrap();

    // --json emits a parseable JSON array with {name, current, latest} objects.
    let out = run(&["-p", py, "--skip", "setuptools", "--json"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let arr: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout))
            .expect("stdout should be a JSON array");
    let six = arr
        .iter()
        .find(|o| o["name"] == "six")
        .expect("six should be in JSON output");
    assert_eq!(six["current"], "1.16.0");
    assert!(six["latest"].is_string());

    // empty case: --json with everything skipped -> "[]"
    let out = run(&["-p", py, "--skip", "setuptools", "--skip", "six", "--json"]);
    assert!(out.status.success());
    let arr: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert!(arr.is_empty());

    // --json --check: still emits JSON but exits 1 when outdated.
    let out = run(&["-p", py, "--skip", "setuptools", "--json", "--check"]);
    assert_eq!(out.status.code(), Some(1));
    let arr: Vec<serde_json::Value> =
        serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert!(arr.iter().any(|o| o["name"] == "six"));
}

#[test]
fn check_exits_nonzero_when_outdated() {
    let py = venv_python_target();
    let py = py.to_str().unwrap();

    // six is outdated -> --check exits 1 and still prints the outdated list.
    let out = run(&["-p", py, "--skip", "setuptools", "--check"]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("six"), "--check should still list six: {s}");
    assert!(s.contains("package(s) outdated"), "{s}");

    // nothing outdated (skip six too) -> --check exits 0.
    let out = run(&["-p", py, "--skip", "setuptools", "--skip", "six", "--check"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("All packages are up to date."));
}

#[test]
fn target_patch_excludes_minor_bumps() {
    let py = venv_python_target();
    let py = py.to_str().unwrap();

    // six 1.16.0 -> 1.17.x is a minor bump: excluded by --target patch, included by --target minor/major.
    let patch = run(&["-p", py, "--skip", "setuptools", "--target", "patch", "--dry-run"]);
    assert!(patch.status.success(), "stderr: {}", String::from_utf8_lossy(&patch.stderr));
    let s = String::from_utf8_lossy(&patch.stdout);
    assert!(!s.contains("six"), "--target patch should exclude six: {s}");

    let minor = run(&["-p", py, "--skip", "setuptools", "--target", "minor", "--dry-run"]);
    assert!(minor.status.success(), "stderr: {}", String::from_utf8_lossy(&minor.stderr));
    let s = String::from_utf8_lossy(&minor.stdout);
    assert!(s.contains("six"), "--target minor should include six: {s}");

    let major = run(&["-p", py, "--skip", "setuptools", "--target", "major", "--dry-run"]);
    assert!(major.status.success(), "stderr: {}", String::from_utf8_lossy(&major.stderr));
    let s = String::from_utf8_lossy(&major.stdout);
    assert!(s.contains("six"), "--target major should include six: {s}");
}

#[test]
fn filter_glob_selects_matching() {
    let py = venv_python_target();
    let py = py.to_str().unwrap();

    // --filter "s*" matches six -> listed as outdated.
    let out = run(&["-p", py, "--skip", "setuptools", "--filter", "s*", "--dry-run"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("six"), "--filter s* should include six: {s}");

    // --filter "x*" matches nothing -> all up to date.
    let out = run(&["-p", py, "--skip", "setuptools", "--filter", "x*", "--dry-run"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("All packages are up to date."));

    // --filter is case-insensitive.
    let out = run(&["-p", py, "--skip", "setuptools", "--filter", "SIX", "--dry-run"]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("six"));
}

#[test]
fn interactive_skip_then_upgrade() {
    let py = venv_python_interactive();
    let py_str = py.to_str().unwrap();

    // --interactive with "n" -> skip six, nothing upgraded, six stays 1.16.0.
    let out = run_with_stdin(
        &["-p", py_str, "--skip", "setuptools", "--interactive"],
        "n\n",
    );
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("Nothing selected."));
    assert_eq!(installed_version(&venv_python_interactive(), "six"), "1.16.0");

    // --interactive with "y" -> upgrade six in the single pip call.
    let out = run_with_stdin(
        &["-p", py_str, "--skip", "setuptools", "--interactive"],
        "y\n",
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Done. Upgraded 1 package(s)"), "{s}");
    let ver = installed_version(&venv_python_interactive(), "six");
    assert_eq!(
        pyup::cmp_version(&ver, "1.16.0"),
        Ordering::Greater,
        "six should be newer than 1.16.0, got {ver}"
    );
}

#[test]
fn uv_dry_run_and_upgrade() {
    // Skip if uv is not installed.
    if Command::new("uv").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
        eprintln!("skipping uv test: uv not found");
        return;
    }
    let py = venv_python_uv();
    let py_str = py.to_str().unwrap();

    // --uv dry-run: reports six as outdated.
    let out = run(&["-p", py_str, "--uv", "--skip", "setuptools", "--dry-run"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("six"), "--uv dry-run should list six: {s}");

    // --uv real upgrade: single uv pip call upgrades six.
    let out = run(&["-p", py_str, "--uv", "--skip", "setuptools", "-y"]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Done. Upgraded 1 package(s)"), "{s}");

    let ver = installed_version_uv(&venv_python_uv(), "six");
    assert_eq!(
        pyup::cmp_version(&ver, "1.16.0"),
        Ordering::Greater,
        "six should be newer than 1.16.0, got {ver}"
    );
}

#[test]
fn upgrade_strategy_flag_accepted() {
    // --upgrade-strategy is passed through to pip; just verify the flag is accepted
    // and doesn't break the dry-run path.
    let py = venv_python_target();
    let py = py.to_str().unwrap();
    let out = run(&[
        "-p", py, "--skip", "setuptools",
        "--upgrade-strategy", "only-if-needed",
        "--dry-run",
    ]);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn end_to_end_upgrade_in_one_call() {
    let py = venv_python();
    let py = py.to_str().unwrap();

    // dry-run: reports six as outdated, changes nothing
    let out = run(&["-p", py, "--skip", "setuptools", "--dry-run"]);
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(
        s.lines().any(|l| l.starts_with("six") && l.contains("->")),
        "expected six listed as outdated: {s}"
    );
    assert_eq!(installed_version(&venv_python(), "six"), "1.16.0");

    // real run: single pip call upgrades six
    let out = run(&["-p", py, "--skip", "setuptools", "-y"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("Done. Upgraded 1 package(s)"), "{s}");

    let ver = installed_version(&venv_python(), "six");
    assert_eq!(
        pyup::cmp_version(&ver, "1.16.0"),
        Ordering::Greater,
        "six should be newer than 1.16.0, got {ver}"
    );
}
