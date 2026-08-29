use clap::{ArgAction, Command as ClapCommand, ValueEnum};
use pyup::{bump_level, cmp_version, glob_match, latest, parse_constraints, parse_pip_list, parse_pyproject_config, parse_snapshot, serialize_snapshot, update_requirements_pins, violates_constraint, Bump, PyupConfig};
use std::cmp::Ordering;
use std::io::{BufRead, IsTerminal, Write};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Returns true if ANSI color codes should be emitted.
/// Disabled when NO_COLOR env var is set (https://no-color.org/) or stderr is not a terminal.
fn use_color() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal()
}

/// Wrap text in green ANSI codes if color is enabled.
fn green(text: &str) -> String {
    if use_color() {
        format!("\x1b[32m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Wrap text in red ANSI codes if color is enabled.
fn red(text: &str) -> String {
    if use_color() {
        format!("\x1b[31m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Maximum bump level to apply. `patch` only allows patch (or finer) upgrades,
/// `minor` allows minor + patch, `major` allows everything.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, ValueEnum)]
enum Target {
    Patch,
    Minor,
    Major,
}

impl Target {
    fn threshold(self) -> Bump {
        match self {
            Target::Patch => Bump::Patch,
            Target::Minor => Bump::Minor,
            Target::Major => Bump::Major,
        }
    }
}

/// Build the clap Command for pyup.
fn build_command() -> ClapCommand {
    ClapCommand::new("pyup")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Update all outdated Python packages in one call")
        .arg(clap::Arg::new("packages").num_args(0..).help("Only update these packages (default: all outdated)"))
        .arg(clap::Arg::new("python").short('p').long("python").default_value("python3").help("Python interpreter to use"))
        .arg(clap::Arg::new("yes").short('y').long("yes").action(ArgAction::SetTrue).help("Upgrade without asking"))
        .arg(clap::Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).help("Show what would be updated, change nothing"))
        .arg(clap::Arg::new("check").long("check").action(ArgAction::SetTrue).help("CI gate: like --dry-run but exit non-zero when any package is outdated"))
        .arg(clap::Arg::new("skip").long("skip").num_args(1..).action(ArgAction::Append).help("Skip these packages (repeatable)"))
        .arg(clap::Arg::new("pre").long("pre").action(ArgAction::SetTrue).help("Consider pre-releases as latest"))
        .arg(clap::Arg::new("json").long("json").action(ArgAction::SetTrue).help("Emit machine-readable JSON (implies --dry-run)"))
        .arg(clap::Arg::new("interactive").short('i').long("interactive").action(ArgAction::SetTrue).help("Interactively select which outdated packages to upgrade [y/n/a/q]"))
        .arg(clap::Arg::new("filter").long("filter").num_args(1..).action(ArgAction::Append).value_name("GLOB").help("Only check packages matching this wildcard pattern (repeatable, case-insensitive)"))
        .arg(clap::Arg::new("uv").long("uv").action(ArgAction::SetTrue).help("Use `uv pip` instead of `python -m pip` (for uv-managed venvs without pip)"))
        .arg(clap::Arg::new("upgrade-strategy").long("upgrade-strategy").value_name("STRATEGY").help("Dependency upgrade strategy: only-if-needed (default) or eager"))
        .arg(clap::Arg::new("target").long("target").value_parser(clap::value_parser!(Target)).help("Maximum upgrade level to apply [possible values: patch, minor, major]"))
        .arg(clap::Arg::new("jobs").short('j').long("jobs").default_value("32").help("Parallel PyPI requests"))
        .arg(clap::Arg::new("save").long("save").value_name("FILE").help("Update == pins in this requirements file after upgrade (e.g. requirements.txt)"))
        .arg(clap::Arg::new("rollback").long("rollback").action(ArgAction::SetTrue).help("Restore packages to pre-upgrade versions from the last snapshot"))
        .arg(clap::Arg::new("no-check").long("no-check").action(ArgAction::SetTrue).help("Skip post-upgrade 'pip check' consistency verification"))
}

/// Merged CLI args + config defaults. CLI flags take priority over config.
struct Args {
    packages: Vec<String>,
    python: String,
    yes: bool,
    dry_run: bool,
    check: bool,
    skip: Vec<String>,
    pre: bool,
    json: bool,
    interactive: bool,
    filter: Vec<String>,
    uv: bool,
    upgrade_strategy: Option<String>,
    target: Option<Target>,
    jobs: usize,
    save: Option<String>,
    rollback: bool,
    no_check: bool,
}

fn main() {
    let matches = build_command().get_matches();
    // Load config from pyproject.toml in CWD (best-effort, silently ignored if missing).
    let cfg = std::fs::read_to_string("pyproject.toml")
        .map(|s| parse_pyproject_config(&s))
        .unwrap_or_default();
    let args = merge_args(&matches, &cfg);
    if let Err(e) = run(&args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

/// Merge CLI matches with config defaults. CLI explicitly-provided values win.
fn merge_args(m: &clap::ArgMatches, cfg: &PyupConfig) -> Args {
    let set = |name: &str| m.value_source(name) == Some(clap::parser::ValueSource::CommandLine);

    let python = if set("python") {
        m.get_one::<String>("python").cloned().unwrap_or_else(|| "python3".to_string())
    } else {
        cfg.python.clone().unwrap_or_else(|| "python3".to_string())
    };

    let skip: Vec<String> = if set("skip") {
        m.get_many::<String>("skip").unwrap_or_default().cloned().collect()
    } else {
        cfg.skip.clone()
    };

    let filter: Vec<String> = if set("filter") {
        m.get_many::<String>("filter").unwrap_or_default().cloned().collect()
    } else {
        cfg.filter.clone()
    };

    let pre = if set("pre") {
        m.get_flag("pre")
    } else {
        cfg.pre.unwrap_or(false)
    };

    let target = if set("target") {
        m.get_one::<Target>("target").copied()
    } else {
        cfg.target.as_deref().and_then(|s| match s {
            "patch" => Some(Target::Patch),
            "minor" => Some(Target::Minor),
            "major" => Some(Target::Major),
            _ => None,
        })
    };

    let jobs = if set("jobs") {
        m.get_one::<usize>("jobs").copied().unwrap_or(32)
    } else {
        cfg.jobs.unwrap_or(32)
    };

    let upgrade_strategy = if set("upgrade-strategy") {
        m.get_one::<String>("upgrade-strategy").cloned()
    } else {
        cfg.upgrade_strategy.clone()
    };

    Args {
        packages: m.get_many::<String>("packages").unwrap_or_default().cloned().collect(),
        python,
        yes: m.get_flag("yes"),
        dry_run: m.get_flag("dry-run"),
        check: m.get_flag("check"),
        skip,
        pre,
        json: m.get_flag("json"),
        interactive: m.get_flag("interactive"),
        filter,
        uv: m.get_flag("uv"),
        upgrade_strategy,
        target,
        jobs,
        save: m.get_one::<String>("save").cloned(),
        rollback: m.get_flag("rollback"),
        no_check: m.get_flag("no-check"),
    }
}

fn run(args: &Args) -> Result<(), String> {
    // --rollback: restore packages to pre-upgrade versions from the last snapshot.
    if args.rollback {
        return run_rollback(args);
    }

    let installed = installed(&args.python, args.uv)?;
    if installed.is_empty() {
        println!("No packages installed.");
        return Ok(());
    }

    // Fetch exact-pin constraints from the local environment.
    // This prevents upgrading a package beyond what another installed package pins it to
    // (e.g. pydantic pins pydantic-core==2.46.4, so pyup must not upgrade pydantic-core to 2.48.0).
    let constraints = fetch_constraints(&args.python).unwrap_or_default();

    let default_skips = ["pip"];
    let skipped: Vec<String> = args
        .skip
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .chain(default_skips.iter().map(|s| s.to_string()))
        .collect();

    let selected: Vec<(String, String)> = installed
        .into_iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            if !skipped.contains(&lower) {
                true
            } else {
                eprintln!("skip {name}");
                false
            }
        })
        .filter(|(name, _)| {
            let by_name = args.packages.iter().any(|p| p.eq_ignore_ascii_case(name));
            let by_filter = args.filter.iter().any(|f| glob_match(f, name));
            args.packages.is_empty() && args.filter.is_empty() || by_name || by_filter
        })
        .collect();

    for want in &args.packages {
        if !selected
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(want))
        {
            eprintln!("warning: {want} is not installed");
        }
    }

    let total = selected.len();
    eprintln!("Checking {total} packages on PyPI...");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build();

    let (tx, rx) = mpsc::channel();
    let jobs = args.jobs.max(1).min(selected.len().max(1));
    let chunk = if selected.is_empty() {
        1
    } else {
        selected.len().div_ceil(jobs)
    };
    thread::scope(|s| {
        for batch in selected.chunks(chunk) {
            let tx = tx.clone();
            let agent = &agent;
            let pre = args.pre;
            s.spawn(move || {
                for (name, _) in batch {
                    let res = latest(agent, name, pre);
                    let _ = tx.send((name.clone(), res));
                }
            });
        }
    });
    drop(tx);

    let mut outdated = Vec::new();
    let mut failed = Vec::new();
    let threshold = args.target.map(Target::threshold);
    let mut done = 0usize;
    let w = selected.iter().map(|(n, _)| n.len()).max().unwrap_or(0);
    while let Ok((name, res)) = rx.recv() {
        done += 1;
        match &res {
            Ok(latest_v) => {
                let current = selected.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone()).unwrap_or_default();
                if cmp_version(latest_v, &current) == Ordering::Greater {
                    // Check if upgrading to latest_v would violate an exact pin from another package.
                    if let Some(by) = violates_constraint(&name, latest_v, &constraints) {
                        eprintln!("  [{done}/{total}] {name:<w$}  {current} -> {latest_v} (skip: pinned =={latest_v} by {by})", w = w);
                        continue;
                    }
                    let bump = bump_level(&current, latest_v);
                    let within_target = threshold
                        .map(|t| bump.map(|b| b <= t).unwrap_or(false))
                        .unwrap_or(true);
                    if within_target {
                        outdated.push((name.clone(), current.clone(), latest_v.clone()));
                        eprintln!("  [{done}/{total}] {name:<w$}  {current} -> {}", green(latest_v), w = w);
                    } else {
                        eprintln!("  [{done}/{total}] {name:<w$}  {current} -> {latest_v} (skip: beyond --target)", w = w);
                    }
                } else {
                    eprintln!("  [{done}/{total}] {name:<w$}  up to date ({current})", w = w);
                }
            }
            Err(_) => {
                eprintln!("  [{done}/{total}] {name:<w$}  {}", red("check failed"), w = w);
            }
        }
        if let Err(e) = res {
            failed.push((name, e));
        }
    }
    outdated.sort();
    failed.sort();

    for (name, e) in &failed {
        eprintln!("warning: could not check {name}: {e}");
    }

    if args.json {
        let arr: Vec<serde_json::Value> = outdated
            .iter()
            .map(|(name, current, latest_v)| {
                serde_json::json!({"name": name, "current": current, "latest": latest_v})
            })
            .collect();
        println!("{}", serde_json::to_string(&arr).unwrap());
        if args.check && !outdated.is_empty() {
            return Err(format!("{} package(s) outdated", outdated.len()));
        }
        return Ok(());
    }

    if outdated.is_empty() {
        println!("All packages are up to date.");
        return Ok(());
    }

    let w = outdated.iter().map(|(n, _, _)| n.len()).max().unwrap_or(0);
    println!();
    for (name, current, latest_v) in &outdated {
        println!("{name:<w$}  {current} -> {}", green(latest_v), w = w);
    }
    println!("\n{} package(s) outdated.", outdated.len());

    if args.dry_run || args.check {
        if args.check && !outdated.is_empty() {
            return Err(format!("{} package(s) outdated", outdated.len()));
        }
        return Ok(());
    }

    let selected: Vec<&(String, String, String)> = if args.interactive {
        interactive_select(&outdated, w)?
    } else if args.yes {
        outdated.iter().collect()
    } else {
        print!("Upgrade? [y/N] ");
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if !line.trim().eq_ignore_ascii_case("y") {
            return Ok(());
        }
        outdated.iter().collect()
    };

    if selected.is_empty() {
        println!("Nothing selected.");
        return Ok(());
    }

    let specs: Vec<String> = selected
        .iter()
        .map(|(name, _, latest_v)| format!("{name}=={latest_v}"))
        .collect();
    let strategy_args: Vec<String> = match &args.upgrade_strategy {
        Some(s) => vec!["--upgrade-strategy".to_string(), s.clone()],
        None => vec![],
    };

    // Save a snapshot of pre-upgrade versions for --rollback.
    let snapshot: Vec<(String, String)> = selected
        .iter()
        .map(|(name, current, _)| (name.clone(), current.clone()))
        .collect();
    let _ = save_snapshot(&snapshot); // non-fatal if snapshot can't be saved

    // Try installing all packages in one call (pyup's core promise).
    let upgraded = run_pip_install(&args.python, args.uv, &strategy_args, &specs)?;
    println!("Done. Upgraded {} package(s).", upgraded);

    // Update requirements file if --save was specified.
    if let Some(path) = &args.save {
        let upgrades: Vec<(String, String, String)> = selected
            .iter()
            .map(|(name, current, latest_v)| (name.clone(), current.clone(), latest_v.clone()))
            .collect();
        save_requirements(path, &upgrades)?;
    }

    // Post-upgrade consistency check (pip check / uv pip check).
    if !args.no_check {
        run_post_upgrade_check(&args.python, args.uv);
    }

    Ok(())
}

/// Run pip/uv install with all specs. If it fails (likely a dependency conflict),
/// automatically retry packages individually, skipping the ones that conflict.
/// Returns the count of successfully upgraded packages.
fn run_pip_install(
    python: &str,
    use_uv: bool,
    strategy_args: &[String],
    specs: &[String],
) -> Result<usize, String> {
    // First try: all packages in one call.
    match pip_install(python, use_uv, strategy_args, specs)? {
        PipResult::Success => return Ok(specs.len()),
        PipResult::Failed(status) => {
            // Single package — no point retrying.
            if specs.len() <= 1 {
                return Err(pip_failure_msg(status, specs, use_uv));
            }
            // Multi-package failure — retry individually.
            eprintln!("\npip failed with all packages — retrying individually (skipping conflicts)...");
        }
    }

    // Retry: install packages one at a time, skipping failures.
    let mut upgraded = 0;
    for spec in specs {
        match pip_install(python, use_uv, strategy_args, std::slice::from_ref(spec))? {
            PipResult::Success => upgraded += 1,
            PipResult::Failed(_) => {
                let name = spec.split("==").next().unwrap_or(spec);
                eprintln!("  skip {name} (dependency conflict)");
            }
        }
    }
    Ok(upgraded)
}

/// Result of a single pip/uv install attempt.
enum PipResult {
    Success,
    Failed(std::process::ExitStatus),
}

/// Run a single pip/uv install command. Returns the exit status on failure.
fn pip_install(
    python: &str,
    use_uv: bool,
    strategy_args: &[String],
    specs: &[String],
) -> Result<PipResult, String> {
    let status = if use_uv {
        Command::new("uv")
            .args(["pip", "install", "--python", python, "--upgrade"])
            .args(strategy_args)
            .args(specs)
            .status()
            .map_err(|e| format!("failed to run uv: {e}"))?
    } else {
        Command::new(python)
            .args(["-m", "pip", "install", "--upgrade"])
            .args(strategy_args)
            .args(specs)
            .status()
            .map_err(|e| format!("failed to run pip: {e}"))?
    };
    if status.success() {
        Ok(PipResult::Success)
    } else {
        Ok(PipResult::Failed(status))
    }
}

/// Build a helpful error message for a failed pip/uv install.
/// Suggests staged upgrades when the resolver likely hit a conflict.
fn pip_failure_msg(status: std::process::ExitStatus, specs: &[String], use_uv: bool) -> String {
    let tool = if use_uv { "uv pip" } else { "pip" };
    if specs.len() > 1 {
        format!(
            "{tool} exited with {status}. This may be a dependency conflict — try upgrading in smaller batches: `pyup <pkg1> <pkg2>` or use --interactive to select packages one at a time."
        )
    } else {
        format!("{tool} exited with {status}. Check the output above for details.")
    }
}

/// Prompt per outdated package: [y]es, [n]o, [a]ll, [q]uit.
/// Returns the selected subset. `a` selects all remaining; `q` selects nothing more.
fn interactive_select(
    outdated: &[(String, String, String)],
    w: usize,
) -> Result<Vec<&(String, String, String)>, String> {
    let mut chosen: Vec<&(String, String, String)> = Vec::new();
    let mut all = false;
    let stdin = std::io::stdin();
    for entry in outdated {
        let (name, current, latest_v) = entry;
        if all {
            chosen.push(entry);
            continue;
        }
        print!("{name:<w$}  {current} -> {}  [y/n/a/q]? ", green(latest_v), w = w);
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        stdin.lock().read_line(&mut line).map_err(|e| e.to_string())?;
        match line.trim().to_ascii_lowercase().chars().next() {
            Some('y') => chosen.push(entry),
            Some('a') => {
                all = true;
                chosen.push(entry);
            }
            Some('q') => break,
            _ => {} // n or empty -> skip
        }
    }
    Ok(chosen)
}

fn installed(python: &str, use_uv: bool) -> Result<Vec<(String, String)>, String> {
    let out = if use_uv {
        Command::new("uv")
            .args(["pip", "list", "--python", python, "--format=json"])
            .output()
            .map_err(|e| format!("failed to run uv: {e}"))?
    } else {
        Command::new(python)
            .args(["-m", "pip", "list", "--format=json"])
            .output()
            .map_err(|e| format!("failed to run {python}: {e}"))?
    };
    if !out.status.success() {
        return Err(format!(
            "pip list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_pip_list(&String::from_utf8_lossy(&out.stdout))
}

/// Fetch dependency constraints from the local Python environment.
/// Uses `importlib.metadata` to scan all installed packages for version specifiers
/// (`==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`) in their requirements.
/// Returns a list of constraints; failures are non-fatal (returns empty vec).
fn fetch_constraints(python: &str) -> Result<Vec<pyup::SpecConstraint>, String> {
    let script = r#"
import importlib.metadata, json, re
norm = lambda s: s.lower().replace('_', '-')
constraints = []
# Match: package_name OP version  (OP is one of ==, !=, >=, <=, >, <, ~=)
spec_re = re.compile(r'^([A-Za-z0-9_.-]+)\s*(==|!=|>=|<=|~=|>|<)\s*([A-Za-z0-9_.!+*-]+)$')
for dist in importlib.metadata.distributions():
    name = dist.metadata['Name']
    if not name:
        continue
    for r in (dist.requires or []):
        r = r.split(';')[0].strip()
        m = spec_re.match(r)
        if m:
            constraints.append({'dep': norm(m.group(1)), 'op': m.group(2), 'version': m.group(3), 'by': name})
print(json.dumps(constraints))
"#;
    let out = Command::new(python)
        .arg("-c")
        .arg(script)
        .output()
        .map_err(|e| format!("failed to run {python}: {e}"))?;
    if !out.status.success() {
        return Ok(Vec::new()); // non-fatal
    }
    parse_constraints(&String::from_utf8_lossy(&out.stdout))
}

/// Run `pip check` (or `uv pip check`) after upgrade to verify environment consistency.
/// If issues are found, prints them and suggests `--rollback`.
/// Non-fatal: only informs, never changes the exit code.
fn run_post_upgrade_check(python: &str, uv: bool) {
    let mut cmd = if uv {
        let mut c = Command::new("uv");
        c.arg("pip").arg("check");
        c
    } else {
        let mut c = Command::new(python);
        c.arg("-m").arg("pip").arg("check");
        c
    };
    let out = cmd.output();
    let out = match out {
        Ok(o) => o,
        Err(_) => return, // non-fatal
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.success() {
        if !stdout.trim().is_empty() {
            eprintln!("{stdout}");
        }
    } else {
        eprintln!("Warning: environment consistency issues detected:");
        if !stdout.trim().is_empty() {
            eprintln!("{stdout}");
        }
        if !stderr.trim().is_empty() {
            eprintln!("{stderr}");
        }
        eprintln!("Run `pyup --rollback` to restore pre-upgrade versions if needed.");
    }
}

/// Read a requirements file, update `==` pins for upgraded packages, write it back.
/// Preserves comments, blank lines, option lines (`-r`, `-e`, `--index-url`, etc.),
/// and non-`==` specifiers. Only `name==old_version` lines for upgraded packages change.
fn save_requirements(path: &str, upgrades: &[(String, String, String)]) -> Result<(), String> {
    let content = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read {path}: {e}"))?;
    let (new_content, changed) = update_requirements_pins(&content, upgrades);
    if changed == 0 {
        eprintln!("--save: no pins to update in {path}");
        return Ok(());
    }
    std::fs::write(path, &new_content)
        .map_err(|e| format!("failed to write {path}: {e}"))?;
    println!("Updated {changed} pin(s) in {path}.");
    Ok(())
}

/// Path to the snapshot file (`.pyup-snapshot.json` in CWD).
fn snapshot_path() -> std::path::PathBuf {
    std::path::PathBuf::from(".pyup-snapshot.json")
}

/// Save a pre-upgrade snapshot to `.pyup-snapshot.json` in CWD.
/// Non-fatal: if the file can't be written, the upgrade still proceeds.
fn save_snapshot(upgrades: &[(String, String)]) -> Result<(), String> {
    if upgrades.is_empty() {
        return Ok(());
    }
    let json = serialize_snapshot(upgrades);
    std::fs::write(snapshot_path(), &json)
        .map_err(|e| format!("failed to write snapshot: {e}"))?;
    eprintln!("Snapshot saved ({} package(s) — use --rollback to restore).", upgrades.len());
    Ok(())
}

/// Load a snapshot from `.pyup-snapshot.json` in CWD.
fn load_snapshot() -> Result<Vec<(String, String)>, String> {
    let path = snapshot_path();
    let content = std::fs::read_to_string(&path)
        .map_err(|e| format!("no snapshot found ({}): {e}", path.display()))?;
    parse_snapshot(&content)
}

/// Restore packages to pre-upgrade versions from the snapshot, then delete it.
fn run_rollback(args: &Args) -> Result<(), String> {
    let snapshot = load_snapshot()?;
    if snapshot.is_empty() {
        println!("Snapshot is empty — nothing to roll back.");
        return Ok(());
    }

    let specs: Vec<String> = snapshot
        .iter()
        .map(|(name, version)| format!("{name}=={version}"))
        .collect();
    let strategy_args: Vec<String> = match &args.upgrade_strategy {
        Some(s) => vec!["--upgrade-strategy".to_string(), s.clone()],
        None => vec![],
    };

    println!("Rolling back {} package(s) to pre-upgrade versions...", snapshot.len());
    let upgraded = run_pip_install(&args.python, args.uv, &strategy_args, &specs)?;
    println!("Done. Rolled back {} package(s).", upgraded);

    // Delete the snapshot after successful rollback.
    let _ = std::fs::remove_file(snapshot_path());
    eprintln!("Snapshot deleted.");
    Ok(())
}
