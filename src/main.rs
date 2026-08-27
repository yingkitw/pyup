use clap::Parser;
use pyup::{cmp_version, latest, parse_pip_list};
use std::cmp::Ordering;
use std::io::{BufRead, Write};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "pyup", version, about = "Update all outdated Python packages in one call")]
struct Args {
    /// Only update these packages (default: all outdated)
    packages: Vec<String>,

    /// Python interpreter to use
    #[arg(short, long, default_value = "python3")]
    python: String,

    /// Upgrade without asking
    #[arg(short, long)]
    yes: bool,

    /// Show what would be updated, change nothing
    #[arg(long)]
    dry_run: bool,

    /// Skip these packages (repeatable)
    #[arg(long = "skip")]
    skip: Vec<String>,

    /// Consider pre-releases as latest
    #[arg(long)]
    pre: bool,

    /// Parallel PyPI requests
    #[arg(short, long, default_value_t = 16)]
    jobs: usize,
}

fn main() {
    let args = Args::parse();
    if let Err(e) = run(&args) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

fn run(args: &Args) -> Result<(), String> {
    let installed = installed(&args.python)?;
    if installed.is_empty() {
        println!("No packages installed.");
        return Ok(());
    }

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
            args.packages.is_empty()
                || args
                    .packages
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(name))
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

    println!("Checking {} packages on PyPI...", selected.len());
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build();

    let (tx, rx) = mpsc::channel();
    let jobs = args.jobs.max(1).min(selected.len().max(1));
    let chunk = if selected.is_empty() {
        1
    } else {
        (selected.len() + jobs - 1) / jobs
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
    while let Ok((name, res)) = rx.recv() {
        match res {
            Ok(latest_v) => {
                if let Some((_, current)) = selected.iter().find(|(n, _)| *n == name) {
                    if cmp_version(&latest_v, current) == Ordering::Greater {
                        outdated.push((name, current.clone(), latest_v));
                    }
                }
            }
            Err(e) => failed.push((name, e)),
        }
    }
    outdated.sort();
    failed.sort();

    for (name, e) in &failed {
        eprintln!("warning: could not check {name}: {e}");
    }

    if outdated.is_empty() {
        println!("All packages are up to date.");
        return Ok(());
    }

    let w = outdated.iter().map(|(n, _, _)| n.len()).max().unwrap_or(0);
    println!();
    for (name, current, latest_v) in &outdated {
        println!("{name:<w$}  {current} -> \x1b[32m{latest_v}\x1b[0m", w = w);
    }
    println!("\n{} package(s) outdated.", outdated.len());

    if args.dry_run {
        return Ok(());
    }
    if !args.yes {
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
    }

    let specs: Vec<String> = outdated
        .iter()
        .map(|(name, _, latest_v)| format!("{name}=={latest_v}"))
        .collect();
    println!("Running {} -m pip install --upgrade ...", args.python);
    let status = Command::new(&args.python)
        .args(["-m", "pip", "install", "--upgrade"])
        .args(&specs)
        .status()
        .map_err(|e| format!("failed to run pip: {e}"))?;
    if !status.success() {
        return Err(format!("pip exited with {status}"));
    }
    println!("Done. Upgraded {} package(s).", outdated.len());
    Ok(())
}

fn installed(python: &str) -> Result<Vec<(String, String)>, String> {
    let out = Command::new(python)
        .args(["-m", "pip", "list", "--format=json"])
        .output()
        .map_err(|e| format!("failed to run {python}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "pip list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_pip_list(&String::from_utf8_lossy(&out.stdout))
}
