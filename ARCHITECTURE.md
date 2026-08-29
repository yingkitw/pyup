# ARCHITECTURE.md

Module relationships, data flow, and design decisions for **pyup**.

Last updated: 2026-08-27

## Overview

pyup is a two-file Rust binary: a library crate (`src/lib.rs`) holding all testable logic, and a thin CLI (`src/main.rs`) that wires the library to `clap`, pip, and the user. The design keeps I/O at the edges so the core (version comparison, pip-list parsing) is pure and unit-testable without network or a Python install.

## Module map

```
src/lib.rs   ── pure logic ──────────────────────────────────────
  parse_pip_list(json) -> Vec<(name, version)>
  parse_constraints(json) -> Vec<SpecConstraint>
  satisfies_specifier(version, op, bound) -> bool
  violates_constraint(name, latest, constraints) -> Option<by>
  update_requirements_pins(content, upgrades) -> (String, count)
  serialize_snapshot(upgrades) -> JSON string
  parse_snapshot(json) -> Vec<(name, version)>
  parse_pyproject_config(toml) -> PyupConfig
  latest(agent, name, pre) -> latest version string (network)
  latest_fast_path(resp, pre) -> version (streaming, up to 128KB)
  extract_info_version(prefix, pre) -> Option<version>
  latest_from_json(v, pre) -> latest version string (pure, testable)
  tokens(v) -> Vec<String>
  is_pre(v) -> bool
  glob_match(pattern, name) -> bool
  cmp_version(a, b) -> Ordering
  bump_level(current, latest) -> Option<Bump>
  Bump enum: Patch < Minor < Major
  SpecConstraint struct: dep, operator, version, by
  PyupConfig struct: python, skip, pre, target, jobs, upgrade_strategy, filter
src/main.rs  ── I/O + orchestration ────────────────────────────
  build_command(): clap Command builder (14 flags)
  merge_args(matches, cfg): CLI + config merge (CLI wins)
  run(args): installed → constraints → filter → parallel fetch → diff → output → confirm → pip/uv call
  installed(python, use_uv): shells out to pip/uv list --format=json
  fetch_constraints(python): runs importlib.metadata script for all PEP 440 specifiers
  save_requirements(path, upgrades): updates == pins in requirements file
  save_snapshot(upgrades): writes .pyup-snapshot.json before upgrade
  load_snapshot(): reads .pyup-snapshot.json for --rollback
  run_rollback(args): restores pre-upgrade versions from snapshot
  run_post_upgrade_check(python, uv): runs pip check after upgrade
  run_pip_install(python, uv, strategy, specs): single call + conflict retry
  pip_install(python, uv, strategy, specs): one pip/uv install call
  interactive_select(outdated, w): per-package [y/n/a/q] prompt
  pip_failure_msg(status, specs, use_uv): helpful error for failed installs
```

## Data flow

```
                ┌──────────────────────────┐
   python -m    │ parse_pip_list           │
   pip list  ──▶│ (serde_json)             │──▶ Vec<(name, version)>
   --format=json└──────────────────────────┘    (or: uv pip list --python {py} --format=json)
                        │
                        ▼  filter: skip-list + positional PACKAGES + --filter globs (case-insensitive)
                        │
                ┌──────────────────────────┐
                │ thread::scope + mpsc     │   per package:
                │ parallel PyPI fetch      │──▶ latest(agent, name, pre)
                │ (jobs workers, chunked)  │       GET pypi.org/pypi/{name}/json
                └──────────────────────────┘       → fast path: read 8KB chunks until info.version
                        │                           (up to 128KB; ~7KB six, ~28KB ruff, ~82KB matplotlib)
                        │                           → fallback: full parse releases (pre-release filter)
                        │                           → constraint check: skip if specifier violated by another pkg
                        │                           (skip pre unless --pre, skip yanked/empty)
                        ▼  cmp_version(latest, current) == Greater  →  outdated
                        │  bump_level(current, latest) <= --target threshold (if set)
                        │
                ┌──────────────────────────┐
                │ sort outdated + failed   │
                │ output:                  │
                │  --json → JSON array     │
                │  else → table (ANSI grn) │
                └──────────────────────────┘
                        │
                        ▼  --dry-run / --check → exit (0 or 1 if --check & outdated)
                        ▼  --interactive → per-package [y/n/a/q] prompt
                        ▼  else → [y/N] confirm (unless -y)
                        │
                ┌──────────────────────────┐
                │ SINGLE pip/uv install    │
                │ --upgrade name==latest … │
                │ [--upgrade-strategy S]   │
                └──────────────────────────┘
                        │
                        ▼  if pip fails (dependency conflict):
                ┌──────────────────────────┐
                │ retry individually       │
                │ skip conflicting pkgs    │
                └──────────────────────────┘
                        │
                        ▼  if --save <FILE>:
                ┌──────────────────────────┐
                │ save_requirements()      │
                │ update == pins in file   │
                │ preserve comments/opts   │
                └──────────────────────────┘
                        │
                        ▼  snapshot saved before upgrade:
                ┌──────────────────────────┐
                │ .pyup-snapshot.json      │
                │ {name: old_version}      │
                └──────────────────────────┘
                        │
                        ▼  pyup --rollback:
                ┌──────────────────────────┐
                │ run_rollback()           │
                │ load snapshot             │
                │ single pip install        │
                │ name==old_version ...    │
                │ delete snapshot           │
                └──────────────────────────┘
```

## Key design decisions

### Library/CLI split
All logic that can be tested without I/O lives in `lib.rs`: version tokenization, comparison, pre-release detection, pip-list JSON parsing, pyproject.toml config parsing. `main.rs` only orchestrates subprocess calls, HTTP, threading, and user interaction. This is why `tests/cli.rs` can lean on `pyup::cmp_version` for assertions.

### Config file (`pyproject.toml`)
pyup reads `[tool.pyup]` from `pyproject.toml` in the CWD for default flag values. The config is parsed by `parse_pyproject_config()` in `lib.rs` — a minimal TOML reader that handles only the `[tool.pyup]` section (string, bool, int, string-array values). No `toml` crate dependency. CLI flags override config via `merge_args()`, which uses `clap::ArgMatches::value_source()` to detect explicitly-provided flags.

### One pip call (with conflict retry)
The single `pip install --upgrade` with all specs concatenated is pyup's defining feature. It is faster than per-package installs and matches the "update everything in one call" promise. Every new feature must preserve this — interactive selection (`--interactive`) collects choices first, then issues one call. If the single call fails (dependency conflict), `run_pip_install()` automatically retries packages individually via `pip_install()`, skipping the ones that conflict. This handles cases like `ibm-cos-sdk` requiring `jmespath<=1.0.1` while pyup also tries to upgrade `jmespath`.

### Dependency specifier constraints
Before checking PyPI, `fetch_constraints()` runs a Python script using `importlib.metadata` to scan all installed packages for PEP 440 version specifiers (`==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`). `satisfies_specifier()` checks if a candidate version meets a single specifier. `violates_constraint()` checks each package against all constraints — if upgrading would violate any specifier imposed by another installed package, pyup skips it. This prevents breaking dependent packages (e.g. `pydantic 2.13.4` pins `pydantic-core==2.46.4`; `ibm-cos-sdk` requires `jmespath>=0.10.0,<=1.0.1`). The `~=` compatible-release operator computes the upper bound by incrementing the second-to-last numeric component. Name normalization follows PEP 503 (lowercase + `_` → `-`). Constraint fetching is non-fatal.

### PEP 440-ish comparator
A full PEP 440 parser was rejected as disproportionate for comparing concrete version strings from `pip list` and PyPI. The tokenizer + `word_rank` + `tail_order` approach handles the vast majority of real-world versions correctly (see `MEMORY.md` §1 for known gaps). The comparator is symmetric-by-construction and tested in both directions.

### `Result<_, String>` error alias
No `thiserror` / `anyhow`. Errors are user-facing messages; the crate stays dependency-light (`clap`, `serde_json`, `ureq` only).

### Parallel fetch via std threads
`thread::scope` + `mpsc::channel` with chunked batches avoids a tokio/reqwest dependency. `jobs` is clamped to `[1, selected.len()]`; chunk size is `ceil(len/jobs)`. The `ureq::Agent` is shared by reference across threads (it's `Sync`).

### Default skip of `pip`
`pip` is always lowercased and added to the skip list to prevent self-upgrade foot-guns. User `--skip` entries merge with this default.

### Testing strategy
- **Hermetic unit tests** (`lib.rs` `mod tests`): pure functions, no network. `check(a, b, expect)` asserts both directions. Covers `cmp_version`, `tokens`, `is_pre`, `parse_pip_list`, `glob_match`, `bump_level`, `latest_from_json` (yanked/empty filtering), `constraint_violation_detected`, `satisfies_specifier` (exact, comparison, compatible-release), `constraint_violation_range_specifiers`, `fast_path_extracts_version_from_prefix`, `fast_path_ignores_version_outside_info`, `fast_path_returns_none_for_prerelease_without_pre_flag`, `update_requirements_pins` (basic, comments/options, name normalization, no-match, already-up-to-date), `serialize_snapshot`/`parse_snapshot` (roundtrip, empty, bad JSON), config parsing. 31 unit tests (1 ignored — network). 16 CLI tests (each uses an isolated venv to avoid parallel mutation conflicts).
- **Network tests**: marked `#[ignore = "requires network"]` so `cargo test` is hermetic.
- **CLI tests** (`tests/cli.rs`): real throwaway venvs with `six==1.16.0` as the canonical outdated fixture. Four isolated venvs avoid test-ordering races:
  - `venv_python()` — shared, mutated by `end_to_end_upgrade_in_one_call`
  - `venv_python_target()` — isolated, read-only (for `--target`, `--check`, `--json`, `--filter` tests)
  - `venv_python_interactive()` — isolated, mutated by `interactive_skip_then_upgrade`
  - `venv_python_uv()` — uv-managed venv (no pip), for `--uv` tests; skips if uv not installed
- `end_to_end_upgrade_in_one_call` is the regression guard for the one-call promise. Always `--skip setuptools` in venv tests to avoid noise from venv-bundled packages.

## Dependency stance

| Crate | Why |
|-------|-----|
| `clap` (builder) | CLI parsing (builder, not derive — needed for `value_source()` config merge) |
| `serde_json` | parse `pip list --format=json` and PyPI JSON |
| `ureq` (json) | minimal blocking HTTP client (no async runtime) |

No `tokio`, `reqwest`, `thiserror`, `anyhow`, `num-traits`. Release profile uses `lto` + `strip` for a small binary. Adding a dependency requires justifying it against this baseline.
