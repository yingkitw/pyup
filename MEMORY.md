# MEMORY.md

Institutional knowledge for the **pyup** crate. Consult before starting any task (AGENTS.md Step 0); harvest to it after completing work (Step 4).

Last updated: 2026-08-29 (P0–P4 + audit fixes + config file + progress + fast path + conflict retry + full specifier constraints + requirements sync + rollback + post-upgrade check)

## 1. Version Comparison Patterns

### Tokenizer (`tokens` in `src/lib.rs`)
- Splits a version string into lowercase alphanumeric runs.
- Digit/alpha boundaries start a new token (e.g. `1.0.2f` → `["1","0","2","f"]`).
- Punctuation and any non-alphanumeric chars act as separators (e.g. `0.96(2010-08-29)` → `["0","96","2010","08","29"]`).
- Leading `v` becomes its own token (`v1.2` → `["v","1","2"]`) — it sorts as a non-numeric word, which is fine because both sides usually have it or it falls through to lexicographic compare.
- Epoch prefix `2!1.0` → `["2","1","0"]`. The `!` is just a separator; the epoch number competes as the first numeric token. This is a known simplification vs strict PEP 440 (which treats `!` specially), but works in practice because epochs are rare and the leading integer dominates.

### Token comparison (`cmp_token`)
- Two numeric tokens → compare as `u64`.
- Otherwise → rank via `word_rank` (dev=0, a/alpha=1, b/beta=2, c/pre/rc=3, post/rev=4), then lexicographic fallback. Unknown words get `u64::MAX` so they sort after known markers but compare among themselves alphabetically.

### Tail ordering (`tail_order`)
- Decides how a version that only exists on one side compares at that position.
- All-zeros tail → `Equal` (so `1.0` == `1.0.0.0`).
- Numeric or `post`/`rev` first token → `Greater` (longer version with extra numeric/post segment is newer).
- Any other alpha → `Less` (extra alpha suffix like `f` is treated as older — a heuristic, not strict PEP 440).

### Pre-release detection (`is_pre`)
- True if any token is `dev`, `a`, `alpha`, `b`, `beta`, `c`, `pre`, `rc`.
- **Post-releases are NOT pre-releases** — `1.0.post1` is stable. This is a deliberate PEP 440-correct choice; don't "fix" it.

### `cmp_version` overall
- Pairwise token compare with `tail_order` for the short side. Symmetric by construction (tests assert both directions via `check`).

### Known PEP 440 gaps (acceptable for pyup's use case)
- Local version segments (`+local`) are tokenized but not stripped; they sort lexicographically as words. Rarely appears in `pip list` output.
- `~=` compatible-release and `===` arbitrary-equality operators are out of scope — pyup compares concrete version strings, not specifiers.
- Epoch `!` is not parsed specially (see above).

### Upgrade-level classification (`bump_level`, added 2026-08-27)
- `Bump` enum in `lib.rs` derives `Ord` as `Patch < Minor < Major` so a target threshold compares with `b <= target`.
- `numeric_prefix(v)` extracts the first three numeric tokens (skipping non-numeric like leading `v`, pre/post markers) padded with 0 → `[major, minor, patch]`.
- `bump_level(current, latest)` returns `None` unless `cmp_version(latest, current) == Greater`; otherwise the first differing index of the numeric prefix decides Major/Minor/Patch.
- **Pre/post/local-only changes (e.g. `1.0` → `1.0.post1`, `1.0rc1` → `1.0`) classify as `Patch`** — the finest granularity — so `--target patch` still picks them up. This is deliberate; don't "tighten" it to exclude them.
- `--target` is optional (`Option<Target>`); `None` means no filtering (all upgrades). The threshold filter lives in `main.rs` where outdated packages are collected: `threshold.map(|t| bump.map(|b| b <= t).unwrap_or(false)).unwrap_or(true)`.
- **Anti-pattern**: don't compute bump level from string prefixes or split on `.`; always go through `tokens()` + `numeric_prefix` so weird versions (`v1.2`, `0.96(2010-08-29)`) work.

---

## 2. PyPI & pip Integration Patterns

### PyPI JSON API
- Endpoint: `https://pypi.org/pypi/{name}/json`
- `releases` is a `Map<String, [...files]>`. The **keys** are version strings; file metadata is irrelevant for "what's the latest".
- **Fast path** (added 2026-08-27, updated): `latest()` reads the response in 8KB chunks until `info.version` is found (up to 128KB max). This avoids downloading the full `releases` object, which can be 12MB+ for packages with many versions. `info.version` position varies by package: ~7KB (six), ~28KB (ruff), ~44KB (orjson), ~82KB (matplotlib — long description/classifiers). The original 16KB fixed buffer was too small for matplotlib/orjson/ruff, causing fallback to full parse and timeouts. Chunked reading (8KB at a time) is more efficient — stops as soon as `info.version` is found.
- Fast path fallback: if `info.version` is a pre-release and `--pre` is not set, or if `info.version` isn't in the first 128KB (extremely rare), pyup re-requests the full JSON and scans `releases` via `latest_from_json()`. The re-request is needed because the fast path consumed the response body.
- **Conflict retry** (added 2026-08-27): when the single pip install call fails (dependency conflict), pyup automatically retries packages individually, skipping the ones that conflict. This handles cases like `ibm-cos-sdk==2.16.2` requiring `jmespath<=1.0.1` while pyup also tries to upgrade `jmespath==1.1.0`. The conflicting package is skipped with a message; other packages still get upgraded.
- **Full PEP 440 specifier constraints** (updated 2026-08-29, was exact-pin only): before checking PyPI, pyup scans installed packages for all PEP 440 version specifiers (`==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`) via `importlib.metadata`. `SpecConstraint` struct (replaces `Constraint`) stores `{dep, operator, version, by}`. `satisfies_specifier(version, op, bound)` checks if a version meets a single specifier using `cmp_version`. `~=` compatible-release: `~=1.4.2` means `>=1.4.2, <1.5.0` — upper bound computed by incrementing the second-to-last numeric component. `violates_constraint()` checks all specifiers for a package. Name normalization: lowercase + replace `_` with `-` (PEP 503). Constraint fetching is non-fatal — if the Python script fails, pyup proceeds without constraints.
- **Yanked release filtering** (added 2026-08-27): `latest_from_json()` skips versions where all files are yanked (`yanked: true` on every file) or the file list is empty. Only checked during full parse. pip bypasses yank protection for exact pins (`==version`), so pyup MUST filter yanked versions itself. Verified with `django-twilio2` 0.9.0 (all files yanked).
- `latest_from_json(v, pre)` is the pure parsing function for full parse, unit-testable without network.
- Performance: default jobs increased from 16 to 32; timeout reduced from 60s to 30s. The fast path makes 32 parallel requests feasible even for heavy packages.

### HTTP client
- `ureq::Agent` built once with `timeout_connect(10s)` + `timeout(30s)` and reused across all package checks.
- Parallelism: `thread::scope` spawns one thread per chunk, results funneled through `mpsc::channel`. `jobs` is clamped to `[1, selected.len()]`; chunk size = `ceil(len/jobs)`. Default jobs = 32.

### pip subprocess
- Installed set: `{python} -m pip list --format=json` → parsed by `parse_pip_list` (array of `{name, version}`).
- Upgrade: **single** `{python} -m pip install --upgrade {name}=={latest} ...` call with all outdated specs. This is pyup's core value — never fragment into per-package calls.
- Default skips: `pip` is always skipped (lowercased) to avoid self-upgrade foot-guns. User `--skip` entries are merged in.
- Exit code: non-zero pip status → `run_pip_install()` retries packages individually via `pip_install()`, skipping conflicts. Only if a single-package install also fails does `pip_failure_msg()` report the error with the real exit code.
- `pip_install(python, uv, strategy, specs)` returns `Result<PipResult, String>` where `PipResult` is `Success | Failed(ExitStatus)`. This gives the retry loop the real exit code for error messages.
- `--upgrade-strategy` (added 2026-08-27): passes `--upgrade-strategy eager|only-if-needed` through to pip. Default is pip's `only-if-needed` (only upgrade deps if required). `eager` upgrades all deps to latest.

### uv support (`--uv`, added 2026-08-27)
- uv-managed venvs (`uv venv`) don't include pip by default → `python -m pip` fails with "No module named pip".
- `--uv` flag switches to `uv pip list --python {python} --format=json` and `uv pip install --python {python} --upgrade ...`. Same JSON shape as pip's output.
- uv's `--upgrade` behavior is more aggressive than pip's default (upgrades ALL packages, not just specified). But since pyup uses exact pins (`name==latest`), only the specified packages are affected — the `--upgrade` flag just allows the resolver to see newer versions.
- uv doesn't have `--upgrade-strategy only-if-needed` equivalent; the flag is still passed through (uv may ignore it or error — check uv compatibility if users report issues).
- CLI tests use `make_uv_venv_with_six()` and `installed_version_uv()` helpers; `uv_dry_run_and_upgrade` skips if uv is not on PATH.

### Error alias
- Library uses `Result<_, String>` (not `thiserror`). Keeps the crate dependency-light and matches the existing style. Don't introduce `thiserror` without a strong reason.

### Config file (`pyproject.toml`, added 2026-08-27)
- `parse_pyproject_config()` in `lib.rs` is a minimal TOML reader — handles only `[tool.pyup]` section with string/bool/int/string-array values. No `toml` crate dependency (stays lean).
- Supports both `upgrade-strategy` and `upgrade_strategy` keys (TOML convention is hyphens, but Python convention is underscores — accept both).
- `main.rs` uses `clap::Command` builder (not derive) to access `ArgMatches::value_source()` for detecting explicitly-set CLI flags. This is required for config merge: CLI flags override config only when explicitly provided, not when they're just defaults.
- Name collision: `clap::Command` vs `std::process::Command` — alias as `ClapCommand` in imports.
- Config loading is best-effort: missing file or parse errors silently fall back to defaults. Don't abort on config issues.
- Progress indicator (added 2026-08-27, updated): each checked package prints on its own stderr line: `[done/total] {name}  {status}`. Status is `current -> latest` (green, outdated), `up to date (version)`, `current -> latest (skip: reason)`, or `check failed` (red). This replaced the earlier `\r` in-place counter — per-line output is more readable and doesn't require terminal support. Progress goes to stderr so stdout stays clean for `--json`.

---

## 3. CLI Patterns

### clap builder (`src/main.rs`)
- Uses `clap::Command` builder (not derive) to access `ArgMatches::value_source()` for config merge. Aliased as `ClapCommand` to avoid collision with `std::process::Command`.
- Positional `packages: Vec<String>` — empty means "all outdated".
- Flags: `-p/--python` (default `python3`), `-y/--yes`, `--dry-run`, `--check`, `--json`, `-i/--interactive`, `--filter` (repeatable), `--skip` (repeatable), `--pre`, `--target` (enum), `-j/--jobs` (default 32), `--uv`, `--upgrade-strategy`.
- Confirmation `[y/N]` prompt is skipped when `--dry-run`, `--check`, `--json`, or `-y`. Only `y`/`Y` (case-insensitive, trimmed) proceeds.

### Glob filter (`--filter`, added 2026-08-27)
- `--filter` accepts repeatable wildcard patterns matched by `glob_match` in `lib.rs`. `*` = zero or more chars, `?` = exactly one char, case-insensitive.
- Implemented as a recursive char-array matcher (`glob_match_inner`) — no `glob` crate dependency, stays lean.
- A package is included if it matches any `--filter` OR any positional `packages` name; if both are empty, all packages pass (OR semantics).
- **Anti-pattern**: don't reach for the `glob` crate for this simple use case — `*`/`?` wildcards are ~20 lines of code.

### Interactive selection (`--interactive`, added 2026-08-27)
- `-i/--interactive` replaces the all-or-nothing `[y/N]` prompt with a per-package `[y/n/a/q]` loop in `interactive_select()`.
- `y` = include, `n` = skip, `a` = include all remaining (sets `all = true` flag), `q` = break (stop selecting). Empty/unknown input = skip (same as `n`).
- Selected packages are collected into `Vec<&(String, String, String)>` and upgraded in a **single** `pip install` call — preserves the one-call promise.
- Empty selection → `Nothing selected.` + exit 0.
- `interactive_select` takes `w` (column width) so prompts align with the table.
- **Anti-pattern**: don't issue a separate `pip install` per selected package. Always collect first, then one call.
- `--interactive` is incompatible with `--dry-run`/`--check`/`--json` — those exit before the prompt path. No explicit conflict check needed; the early-return guards handle it.

### Output formatting
- Outdated list: aligned name column (`{name:<w$}`), ` {current} -> {green(latest)}` (green ANSI for the new version, via `green()` helper that respects `NO_COLOR`).
- `outdated.sort()` and `failed.sort()` for deterministic output (package names are the first tuple element).
- Summary: `{n} package(s) outdated.` then `Done. Upgraded {n} package(s).` after pip.
- **Progress goes to stderr** (`eprintln!("Checking N packages on PyPI...")`), not stdout. This keeps stdout clean for `--json` piping. Changed 2026-08-27 for P2; was previously `println!`.

### JSON output (`--json`, added 2026-08-27)
- `--json` implies `--dry-run` (no upgrade, no prompt). Emits a single `serde_json::to_string` array of `{"name","current","latest"}` objects to stdout. Empty outdated → `[]`.
- Combines with `--check`: JSON still printed, then non-zero exit if outdated. The `--json` branch returns before the human table.
- Built with `serde_json::json!` macro (no extra derive deps needed) → `Vec<serde_json::Value>`.
- **Anti-pattern**: don't put progress/warnings on stdout when `--json` is active — it breaks JSON parsing. All progress and warnings go to stderr unconditionally (not just in `--json` mode), which is the correct Unix convention anyway.
- **Gotcha learned**: the "Checking N packages..." `println!` broke `--json` parsing because it appeared before the JSON on stdout. Fix: move progress to stderr. Always test `--json` output by parsing stdout as JSON, not just eyeballing it.

### Exit codes & CI gate (`--check`, added 2026-08-27)
- `--dry-run` always exits 0 (pure preview). **Do not overload it with a non-zero exit** — that would break existing users who script against `--dry-run`.
- `--check` is the dedicated CI gate: same output as `--dry-run` (prints the outdated list, never installs) but exits 1 when `!outdated.is_empty()`, 0 otherwise. Implemented as `return Err(format!("{n} package(s) outdated"))` so it flows through the existing `main()` error path (`eprintln!("error: {e}")` + exit 1).
- The early-return guard is `if args.dry_run || args.check { ... }` — `--check` shares the dry-run path but adds the non-zero branch inside.
- **Anti-pattern**: don't add a separate `--check` code path that re-runs the fetch/diff; reuse the same `outdated` vec built by the normal flow.

### Skip / filter logic
- Skips are lowercased and matched against lowercased package names.
- `packages` filter is case-insensitive (`eq_ignore_ascii_case`).
- Unknown requested packages → `warning: {want} is not installed` on stderr (not fatal).

---

## 4. Testing Patterns

### Hermetic unit tests (`src/lib.rs` `mod tests`)
- `cmp_version`, `tokens`, `is_pre`, `parse_pip_list` — pure functions, no network, fast.
- `check(a, b, expect)` asserts both `cmp(a,b)` and the reversed `cmp(b,a)` to catch asymmetry bugs. **Always use `check` for new ordering cases**, not bare `assert_eq!`.
- Categories covered: numeric ordering, pre/post release sorting, date-based versions, odd formats.

### Network tests
- Marked `#[ignore = "requires network"]` so `cargo test` stays hermetic.
- `fetches_latest_from_pypi` uses `six` (stable, never pre-release) as the canonical fixture.

### CLI tests (`tests/cli.rs`)
- Throwaway venv in `std::env::temp_dir().join("pyup-it-{pid}")`, created once via `OnceLock`.
- Canonical outdated fixture: `six==1.16.0` (six is always outdated, stable, tiny).
- Always pass `--skip setuptools` for venv tests — setuptools/pip ship with the venv and would otherwise show as outdated and pollute assertions.
- `installed_version` helper parses `pip show {pkg}` `Version:` line for post-upgrade verification.
- `end_to_end_upgrade_in_one_call` is the regression guard for pyup's core promise: a single pip call upgrades everything.

### Gotchas
- CLI tests require `python3` on PATH and network for the upgrade step. They will fail in offline CI — that's accepted, not a bug.
- The shared venv (`venv_python()`) is reused across tests in the same process via `OnceLock`; `end_to_end_upgrade_in_one_call` **mutates** it by upgrading six to latest. Any new test that needs six to remain at `1.16.0` MUST use the isolated `venv_python_target()` (separate temp dir `pyup-it-target-{pid}`), not the shared venv — otherwise test ordering determines pass/fail. Learned 2026-08-27: `target_patch_excludes_minor_bumps` first failed because end_to_end ran first and upgraded six.
- `cargo test` runs tests in parallel within a binary; never have two tests mutate the same venv. The shared `venv_python()` is safe only because `end_to_end` is its sole mutator and the other tests are read-only w.r.t. six's version.
- Venv creation logic was extracted into `make_venv_with_six(dir)` so both cached wrappers share it without duplication.

---

## 5. Dependency & Build Patterns

- Intentionally minimal deps: `clap` (builder, not derive), `serde_json`, `ureq` (json feature). No `tokio`, no `reqwest`, no `thiserror`, no `anyhow`.
- Test count: 31 unit tests (1 ignored — network) + 16 CLI tests = 47 total.
- **Post-upgrade `pip check`** (added 2026-08-29): after every upgrade (not dry-run/check/json/rollback), pyup runs `pip check` (or `uv pip check` with `--uv`) to verify environment consistency. `run_post_upgrade_check()` in `main.rs` — non-fatal, only informs. If issues found, suggests `--rollback`. `--no-check` disables. Output goes to stderr. Competitive intelligence: pipu automatically runs `pipu check` after upgrades.
- **CLI test venv isolation** (learned 2026-08-29): each mutating CLI test MUST have its own isolated venv via `OnceLock<PathBuf>`. Sharing venvs between mutating tests causes failures when tests run in parallel. Pattern: `fn venv_python_<test_name>() -> PathBuf { static VENV: OnceLock<PathBuf> = OnceLock::new(); VENV.get_or_init(|| make_venv_with_six(temp_dir.join(format!("pyup-it-<name>-{}", pid())))).clone() }`. Currently 7 isolated venvs: shared (read-only), target, interactive, save, rollback, check, nocheck.
- **CLI test parallelism** (learned 2026-08-29): with 16 CLI tests all making PyPI API calls, running `cargo test` with default thread count (usually 10+) causes network contention and flaky failures. Fix: `cargo test -- --test-threads=4` limits parallel PyPI requests. Tests pass reliably with 4 threads.
- **Requirements file sync `--save`** (added 2026-08-29): `update_requirements_pins(content, upgrades)` in `lib.rs` is a pure function that updates `==` pins in requirements file content. Replaces the version string in-place in the original line, preserving leading whitespace and trailing comments. Skips comments (`#`), blank lines, option lines (`-r`, `-e`, `--index-url`), and non-`==` specifiers. PEP 503 name normalization (lowercase + `_` → `-`). `save_requirements()` in `main.rs` handles file I/O. `--save` is ignored in dry-run/check/json mode (those exit before upgrade). Competitive intelligence: pipu has `--update-requirements`, pipupgrade has `--requirements`.
- **Rollback `--rollback`** (added 2026-08-29): before every upgrade, pyup saves a snapshot of `{name: old_version}` for upgraded packages to `.pyup-snapshot.json` in CWD. `pyup --rollback` reads it, reinstalls old versions in a single pip call, then deletes the snapshot. `serialize_snapshot()`/`parse_snapshot()` are pure functions in `lib.rs`. `save_snapshot()`/`load_snapshot()`/`run_rollback()` handle I/O in `main.rs`. Snapshot is non-fatal (upgrade proceeds even if snapshot can't be written). `--rollback` bypasses the normal check/upgrade flow entirely. Competitive intelligence: pipu has `pipu rollback`.
- Release profile: `lto = true`, `strip = true` for a small static binary.
- Edition 2021 (global rules say 2024, but Cargo.toml is 2021 — bump only if there's a concrete reason).
- `Cargo.lock` is committed (binary crates should commit it for reproducible builds). Removed from `.gitignore` on 2026-08-27.
- `AGENTS.md` and `MEMORY.md` are tracked in git (removed from `.gitignore` on 2026-08-27) — they are project documentation that contributors need.
- **NO_COLOR support** (added 2026-08-27): `use_color()` checks `NO_COLOR` env var and `stderr.is_terminal()` (via `std::io::IsTerminal`). `green()` and `red()` helpers wrap text in ANSI codes only when color is enabled. All 4 color output sites use these helpers instead of hardcoded `\x1b[32m`/`\x1b[31m`.
- **`extract_info_version` hardening** (added 2026-08-27): searches for `"info"` first, then `"version"` within the info section. Prevents matching `"version"` in classifiers or description fields. Two new unit tests cover this.
- **`pip_install` return type** (changed 2026-08-27): returns `PipResult` enum (`Success` | `Failed(ExitStatus)`) instead of `bool`, so `pip_failure_msg` gets the real exit code instead of `ExitStatus::default()` (which was always 0 on Unix).
