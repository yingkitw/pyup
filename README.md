# pyup — Upgrade All Outdated Python Packages in One Call

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](https://github.com/yingkitw/pyup)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-orange.svg)](https://www.rust-lang.org/)
[![crates.io](https://img.shields.io/crates/v/pyup.svg)](https://crates.io/crates/pyup)

**pyup** is a fast, lightweight command-line tool written in Rust that checks every installed Python package against PyPI in parallel and upgrades all outdated packages with a **single `pip install` call**. It is an alternative to `pip-review`, `pipupgrade`, `pipu`, and `uv-outdated` — but faster, simpler, and with zero Python dependencies.

## Why pyup?

- **One pip call**: All outdated packages are upgraded in a single `pip install --upgrade pkg1==latest pkg2==latest ...` — faster than per-package installs and respects pip's dependency resolver as a unit.
- **Fast parallel checks**: Checks up to 32 packages against PyPI simultaneously. Uses a streaming fast path that reads only the first ~8KB of each PyPI response instead of downloading 12MB+ release metadata for heavy packages like `pydantic-core` or `matplotlib`.
- **Dependency-safe**: Reads dependency specifiers (`==`, `>=`, `<=`, `>`, `<`, `~=`, `!=`) from your installed packages (via `importlib.metadata`) and skips upgrades that would violate any constraint. If pip hits a dependency conflict during upgrade, pyup automatically retries packages individually and skips the conflicting ones.
- **No Python dependencies**: pyup is a standalone Rust binary. It calls your existing `pip` or `uv` — no need to install anything into your Python environment.
- **uv support**: Works with uv-managed virtual environments that don't include pip (`--uv` flag).
- **CI-friendly**: `--check` exits non-zero when packages are outdated. `--json` outputs machine-readable results. Both work great in GitHub Actions, GitLab CI, and other pipelines.
- **Requirements file sync**: `--save requirements.txt` updates `==` pins in your requirements file after upgrade, preserving comments, blank lines, and option lines.
- **Rollback**: Every upgrade automatically saves a snapshot of pre-upgrade versions. Use `pyup --rollback` to restore them in a single pip call if something breaks.
- **Post-upgrade verification**: After upgrading, pyup runs `pip check` to verify environment consistency. If issues are found, it suggests `--rollback`. Disable with `--no-check`.
- **Config file**: Persist default settings in `[tool.pyup]` in `pyproject.toml`.
- **Small binary**: Minimal dependencies (clap, serde_json, ureq). Release build uses LTO + strip for a compact binary.

## Install

```bash
cargo install pyup
```

Or build from source:

```bash
git clone https://github.com/yingkitw/pyup.git
cd pyup
cargo install --path .
```

Requires a Python interpreter with `pip` on the system (defaults to `python3`). For uv-managed venvs that don't include pip, use `--uv`.

## Quick start

```bash
# Check what's outdated and interactively upgrade
pyup

# Just show outdated packages, don't change anything
pyup --dry-run

# CI gate: exit 1 if anything is outdated
pyup --check

# JSON output for scripts and CI
pyup --json

# Upgrade everything without prompting
pyup -y

# Use with uv instead of pip
pyup --uv
```

## Usage

```bash
# Check and interactively upgrade everything outdated
pyup

# Only check, change nothing
pyup --dry-run

# CI gate: exit non-zero if anything is outdated
pyup --check

# Machine-readable JSON output (implies --dry-run)
pyup --json

# CI gate with JSON output
pyup --json --check

# Interactively pick which packages to upgrade [y/n/a/q]
pyup --interactive

# Only check packages matching a wildcard pattern
pyup --filter "s*"

# Use uv instead of pip (for uv-managed venvs without pip)
pyup --uv

# Upgrade and update == pins in requirements.txt
pyup --save requirements.txt

# Roll back to pre-upgrade versions if something breaks
pyup --rollback

# Skip the post-upgrade pip check
pyup --no-check

# Upgrade dependencies eagerly (not just when required)
pyup --upgrade-strategy eager

# Upgrade without prompting
pyup -y

# Only consider specific packages
pyup requests numpy

# Skip packages (repeatable)
pyup --skip pip --skip setuptools

# Consider pre-releases as the latest version
pyup --pre

# Only apply patch-level upgrades (skip minor/major jumps)
pyup --target patch

# Apply patch + minor upgrades, skip majors
pyup --target minor

# Use a different interpreter
pyup -p /path/to/python

# Limit parallel PyPI requests
pyup -j 8
```

## Config file

pyup reads `[tool.pyup]` from `pyproject.toml` in the current directory for default values. CLI flags override config.

```toml
[tool.pyup]
skip = ["setuptools", "wheel"]
jobs = 32
target = "minor"
```

Supported keys: `python`, `skip` (array), `filter` (array), `pre` (bool), `target`, `jobs`, `upgrade-strategy`.

## CLI reference

| Flag | Description |
|------|-------------|
| `[PACKAGES]...` | Only update these packages (default: all outdated) |
| `-p, --python <PATH>` | Python interpreter to use (default `python3`) |
| `-y, --yes` | Upgrade without asking |
| `--dry-run` | Show what would be updated, change nothing (always exits 0) |
| `--check` | CI gate: like `--dry-run` but exits 1 when anything is outdated |
| `--json` | Emit JSON array of `{name, current, latest}` (implies `--dry-run`) |
| `-i, --interactive` | Prompt per package: `[y]es, [n]o, [a]ll, [q]uit` |
| `--filter <GLOB>` | Only check packages matching wildcard (repeatable, `*`/`?`, case-insensitive) |
| `--uv` | Use `uv pip` instead of `python -m pip` (for uv-managed venvs) |
| `--upgrade-strategy <S>` | `eager` or `only-if-needed` (default), passed to pip |
| `--skip <NAME>` | Skip these packages (repeatable); `pip` is always skipped |
| `--pre` | Consider pre-releases as latest |
| `--target <patch\|minor\|major>` | Maximum upgrade level to apply (default: all) |
| `-j, --jobs <N>` | Parallel PyPI requests (default 32) |
| `--save <FILE>` | Update `==` pins in this requirements file after upgrade (preserves comments, blank lines, option lines) |
| `--rollback` | Restore packages to pre-upgrade versions from the last snapshot (saved automatically before each upgrade) |
| `--no-check` | Skip post-upgrade `pip check` consistency verification |
| `-h, --help` | Print help |
| `-V, --version` | Print version |

## How it works

1. Runs `{python} -m pip list --format=json` (or `uv pip list --python {python} --format=json` with `--uv`) to get installed packages and versions.
2. Scans installed packages for dependency specifiers (`==`, `>=`, `<=`, `>`, `<`, `~=`, `!=` via `importlib.metadata`). Packages constrained by other installed packages won't be upgraded beyond their specifier.
3. Fetches each package's latest version from `https://pypi.org/pypi/{name}/json` in parallel (default 32 workers). Uses a streaming fast path that reads in 8KB chunks until `info.version` is found (up to 128KB), avoiding downloading the full `releases` object (12MB+ for heavy packages). Falls back to full parse only when pre-release filtering is needed.
4. Compares versions with a PEP 440-ish comparator. With `--target`, only upgrades within the requested bump level (patch/minor/major) are kept. Packages pinned by other installed packages are skipped.
5. Prints each package as it's checked: `current -> latest` (green) for outdated, `up to date (version)` for current, `check failed` (red) for errors, or `skip: {op}{version} by {pkg}` for constraint-blocked upgrades.
6. After confirmation (or per-package with `--interactive`), runs a single `pip install --upgrade name==latest ...` for all selected outdated packages. If pip fails with a dependency conflict, automatically retries packages individually, skipping the ones that conflict.
7. If `--save <FILE>` is specified, updates `==` pins in the requirements file to match the upgraded versions. Preserves comments, blank lines, `-r`/`-e`/`--index-url` lines, and non-`==` specifiers.
8. A snapshot of pre-upgrade versions is saved to `.pyup-snapshot.json` before every upgrade. Use `pyup --rollback` to restore them in a single pip call. The snapshot is deleted after a successful rollback.
9. After upgrading, pyup runs `pip check` (or `uv pip check` with `--uv`) to verify environment consistency. If issues are found, it suggests `--rollback`. Disable with `--no-check`.

`pip` is always skipped to avoid self-upgrade foot-guns. Packages pinned by other installed packages (e.g. `pydantic` pins `pydantic-core==2.46.4`) are skipped to avoid breaking dependencies.

## Comparison with alternatives

| Feature | pyup | pip-review | pipupgrade | pipu | uv-outdated |
|---------|------|------------|------------|------|-------------|
| Language | Rust | Python | Python | Python | Rust/Python |
| Single pip call | Yes | No (per-pkg) | No | No | No |
| Parallel PyPI checks | Yes (32) | Yes | Yes | Yes | Yes |
| Streaming fast path | Yes | No | No | No | No |
| uv support | Yes | No | No | No | Yes |
| Dependency constraints | Yes | No | No | Partial | No |
| Config file | `pyproject.toml` | No | No | `pyproject.toml` | No |
| `--target` (patch/minor/major) | Yes | No | No | No | No |
| CI mode (`--check`, `--json`) | Yes | No | No | No | No |
| Requirements file sync | Yes | No | Yes | Yes | No |
| Rollback | Yes | No | No | Yes | No |
| Post-upgrade `pip check` | Yes | No | No | Yes | No |
| Interactive selection | Yes | Yes | No | Yes | No |
| Python dependencies | None | Yes | Yes | Yes | Yes |

## Examples

The `examples/` directory contains small library-API demos:

```bash
cargo run --example compare 1.10 1.9      # prints "1.10 > 1.9"
cargo run --example latest six            # prints "six: <latest>"
cargo run --example latest --pre six      # include pre-releases
```

## FAQ

**How is pyup different from `pip-review`?**
`pip-review` checks and upgrades packages one at a time. pyup collects all outdated packages and upgrades them in a single `pip install` call, which is faster and lets pip's resolver see all constraints at once. pyup is also a Rust binary with no Python dependencies, while pip-review requires installation into your Python environment.

**How is pyup different from `pip list --outdated`?**
`pip list --outdated` only shows outdated packages — it doesn't upgrade them. pyup checks, displays, and upgrades in one command. pyup also uses a streaming fast path that avoids downloading large PyPI metadata, making it much faster for packages with many releases.

**Does pyup work with uv?**
Yes. Use `--uv` to use `uv pip` commands instead of `python -m pip`. This is required for uv-managed virtual environments that don't include pip.

**Will pyup break my dependencies?**
pyup reads dependency specifiers from your installed packages before upgrading. If package A requires `package-B>=1.0,<2.0`, pyup will not upgrade package-B to a version that violates that specifier. It supports all PEP 440 operators: `==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`. Additionally, if pip reports a dependency conflict during upgrade, pyup retries packages individually and skips the conflicting ones.

**Can I use pyup in CI/CD?**
Yes. Use `pyup --check` to fail the build when packages are outdated, or `pyup --json --check` for machine-readable output. Both exit with code 1 when outdated packages are found.

**Can I persist pyup settings?**
Yes. Add a `[tool.pyup]` section to your `pyproject.toml` with default values for `skip`, `jobs`, `target`, `filter`, `pre`, `upgrade-strategy`, and `python`. CLI flags override config values.

**Can pyup update my requirements.txt after upgrading?**
Yes. Use `pyup --save requirements.txt` to update `==` pins in your requirements file to match the newly installed versions. Comments, blank lines, `-r`/`-e`/`--index-url` lines, and non-`==` specifiers (`>=`, `<=`, `~=`) are preserved unchanged.

**What if an upgrade breaks something?**
Every upgrade automatically saves a snapshot of pre-upgrade versions to `.pyup-snapshot.json` in the current directory. Run `pyup --rollback` to restore all packages to their pre-upgrade versions in a single pip call. The snapshot is deleted after a successful rollback.

## Architecture

See `ARCHITECTURE.md` for module relationships and `SPEC.md` for the version-comparison semantics and pip/PyPI contract.

## Development

```bash
cargo test            # unit tests + CLI tests (venv-backed, needs python3 + network)
cargo test --examples
cargo clippy
```

CLI tests create throwaway venvs in the temp dir with `six==1.16.0` as the canonical outdated fixture. `--uv` tests require `uv` on PATH (skipped otherwise).

## License

Apache-2.0
