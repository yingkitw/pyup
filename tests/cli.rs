use std::cmp::Ordering;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pyup"))
        .args(args)
        .output()
        .expect("failed to run pyup binary")
}

/// A throwaway venv with exactly one outdated package: six==1.16.0.
fn venv_python() -> PathBuf {
    static VENV: OnceLock<PathBuf> = OnceLock::new();
    VENV
        .get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("pyup-it-{}", std::process::id()));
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
        })
        .clone()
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
    assert!(s.contains("--skip"));
    assert!(s.contains("--pre"));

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
    assert!(s.contains("Upgraded 1 package(s)"), "{s}");

    let ver = installed_version(&venv_python(), "six");
    assert_eq!(
        pyup::cmp_version(&ver, "1.16.0"),
        Ordering::Greater,
        "six should be newer than 1.16.0, got {ver}"
    );
}
