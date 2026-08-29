# TODO.md

Feature roadmap and backlog for **pyup**. Driven by the AGENTS.md development loop and competitive intelligence (Step 7).

Last updated: 2026-08-29

## In Progress

_None — prioritized backlog (P0–P4) and audit fixes are all complete._

## Done

- Initial release: parallel PyPI check + single `pip install --upgrade` call, PEP 440-ish comparator, `--dry-run`, `--skip`, `--pre`, `-j/--jobs`, confirmation prompt.
- **P0 — Upgrade-type filter (`--target patch|minor|major`)** (2026-08-27): `bump_level` classifier in `lib.rs`; `--target` clap flag filters outdated list via `Bump` ordering `Patch < Minor < Major`; unit + CLI tests.
- **P1 — CI-friendly exit code (`--check`)** (2026-08-27): `--check` behaves like `--dry-run` but exits 1 when outdated packages are found. CLI test covers both cases.
- **P2 — `--json` output** (2026-08-27): JSON array of `{name, current, latest}` to stdout; implies `--dry-run`; combines with `--check`. Progress moved to stderr.
- **P3 — Interactive per-package selection (`--interactive`)** (2026-08-27): `[y/n/a/q]` per-package prompt; selections collected into single pip call. CLI test with piped stdin.
- **P4 — Package name filter (`--filter <glob>`)** (2026-08-27): repeatable `*`/`?` wildcards, case-insensitive, via `glob_match` in `lib.rs`. Unit + CLI tests.
- **Audit — Yanked release filter** (2026-08-27): `latest()` skips all-yanked and empty-file releases. `latest_from_json()` extracted for unit testing. Verified with `django-twilio2`.
- **Audit — uv support (`--uv`)** (2026-08-27): `--uv` switches to `uv pip` commands for uv-managed venvs without pip. CLI test with real uv venv.
- **Audit — `--upgrade-strategy`** (2026-08-27): passes `eager|only-if-needed` through to pip/uv.
- **Audit — Better pip conflict errors** (2026-08-27): `pip_failure_msg()` suggests staged upgrades for multi-package failures.
- **Config file (`pyproject.toml`)** (2026-08-27): reads `[tool.pyup]` for default flag values (`python`, `skip`, `filter`, `pre`, `target`, `jobs`, `upgrade-strategy`). Minimal TOML parser in `lib.rs` (`parse_pyproject_config`) — no `toml` crate dependency. CLI flags override config via `merge_args()` using `value_source()`. Unit tests for config parsing (with/without section, underscore key variant). Switched from `clap` derive to `Command` builder to detect explicitly-set flags.
- **Progress indicator** (2026-08-27): per-package progress on stderr — each checked package prints `[done/total] {name} {status}` as it completes. Outdated shown in green, errors in red, constraint skips with reason. Keeps stdout clean for `--json`.
- **Streaming fast path** (2026-08-27): `latest()` reads PyPI JSON response in 8KB chunks until `info.version` is found (up to 128KB), avoiding downloading the full `releases` object (12MB+ for heavy packages like `pydantic_core`, `matplotlib`). Measured: `pydantic_core` went from 60s+ timeout to 2s. Default `--jobs` increased from 16 to 32; timeout reduced from 60s to 30s.
- **Conflict retry** (2026-08-27): when the single `pip install` call fails (dependency conflict), pyup automatically retries packages individually, skipping the ones that conflict. `run_pip_install()` + `pip_install()` helpers. Successfully upgraded packages are counted; conflicting packages are reported as skipped.
- **Exact-pin constraints** (2026-08-27): before checking PyPI, pyup scans installed packages for `==X.Y.Z` requirements via `importlib.metadata`. `violates_constraint()` skips upgrades that would break dependent packages (e.g. `pydantic` pins `pydantic-core==2.46.4`). PEP 503 name normalization. Non-fatal — proceeds without constraints if script fails.
- **Requirements file sync (`--save`)** (2026-08-29): `--save <FILE>` updates `==` pins in a requirements file after upgrade. `update_requirements_pins()` in `lib.rs` is a pure function that replaces version strings in-place, preserving comments, blank lines, option lines (`-r`, `-e`, `--index-url`), and non-`==` specifiers. PEP 503 name normalization. 5 unit tests + 1 CLI test. Competitive intelligence: pipu has `--update-requirements`, pipupgrade has `--requirements`.
- **Audit fixes** (2026-08-29): fixed 10 issues from codebase audit — stale test assertions, stale doc comments, `extract_info_version` hardening (search for `"info"` first), `Cargo.lock` committed, `AGENTS.md`/`MEMORY.md` un-ignored, clippy fixes (`div_ceil`, `from_ref`), `pip_install` returns `PipResult` enum with real `ExitStatus`, `NO_COLOR`/pipe detection via `use_color()`/`green()`/`red()` helpers, example timeout fix.
- **Pre-upgrade snapshot + `--rollback`** (2026-08-29): every upgrade saves a snapshot of pre-upgrade versions to `.pyup-snapshot.json` in CWD. `pyup --rollback` reads it and reinstalls old versions in a single pip call, then deletes the snapshot. `serialize_snapshot()`/`parse_snapshot()` pure functions in `lib.rs`. 3 unit tests + 1 CLI test. Competitive intelligence: pipu has `pipu rollback`.
- **Full PEP 440 specifier constraints** (2026-08-29): expanded constraint detection from exact `==` pins to all PEP 440 operators (`==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`). `satisfies_specifier()` pure function in `lib.rs` checks if a version meets a specifier; `~=` compatible-release computes upper bound by incrementing second-to-last numeric component. `SpecConstraint` struct replaces `Constraint`. Python script updated to extract all specifiers. 4 new unit tests. Competitive intelligence: pipupgrade and pipu both respect dependency specifiers.
- **Post-upgrade `pip check`** (2026-08-29): after every upgrade, pyup runs `pip check` (or `uv pip check` with `--uv`) to verify environment consistency. If issues are found, suggests `--rollback`. Non-fatal — only informs, never changes exit code. `--no-check` disables it. `run_post_upgrade_check()` in `main.rs`. 2 CLI tests. Competitive intelligence: pipu automatically runs `pipu check` after upgrades.

## Brainstorming (not yet prioritized)

- **Pipfile / pyproject.toml / Pipfile.lock support**: `pipupgrade` and `pip-upgrader` handle these. Out of scope for the "installed packages" model unless paired with requirements.txt rewriting.
- **Multiple Python environments in one run**: `pipupgrade` discovers and upgrades across envs. Adds significant complexity.
- **`--why` / dependency context**: `uv-outdated` shows which packages constrain an upgrade. Requires full dependency graph — heavy. (Partially addressed: constraint skips now show the constraining package name.)
- **Self-update**: pyup upgrading itself (currently `pip` is skipped; pyup itself would need special handling).

## Completed competitive intelligence (2026-08-27)

Surveyed: `pip-review`, `pip-tools`, `pipupgrade`, `pip-upgrader`, `pip-check-updates (pcu)`, `pipu-cli`, `uv-outdated`, `pip-outdated`. Findings seeded the backlog and brainstorming above. pyup's differentiator remains: **Rust binary, one `pip install` call, minimal deps, fast parallel checks**. Prioritize features that preserve this.
