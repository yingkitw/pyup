# SPEC.md

Interface specification for **pyup** — the CLI flags, version-comparison semantics, and the pip/PyPI integration contract.

Last updated: 2026-08-27

## CLI

```
pyup [PACKAGES]... [OPTIONS]
```

### Positional

- `PACKAGES` (zero or more): restrict the operation to these package names. Matched case-insensitively against installed names. Unknown names produce a `warning: {name} is not installed` on stderr and are not fatal.

### Config file (`pyproject.toml`)

pyup reads `[tool.pyup]` from `pyproject.toml` in the current directory for default values. CLI flags override config. Supported keys:

| Key | Type | Maps to |
|-----|------|---------|
| `python` | string | `-p, --python` |
| `skip` | string array | `--skip` (repeatable) |
| `filter` | string array | `--filter` (repeatable) |
| `pre` | bool | `--pre` |
| `target` | string (`patch`/`minor`/`major`) | `--target` |
| `jobs` | integer | `-j, --jobs` |
| `upgrade-strategy` | string | `--upgrade-strategy` |

Example:
```toml
[tool.pyup]
skip = ["setuptools", "wheel"]
jobs = 32
target = "minor"
```

If `pyproject.toml` is missing or has no `[tool.pyup]` section, all config values default to their CLI defaults. Config parse errors are silently ignored (best-effort).

### Options

| Flag | Type | Default | Description |
|------|------|---------|-------------|
| `-p, --python` | path | `python3` | Python interpreter used to run `pip`. |
| `-y, --yes` | flag | off | Skip the `[y/N]` confirmation and upgrade directly. |
| `--dry-run` | flag | off | Print the outdated list and exit; never invoke `pip install`. Always exits 0. |
| `--check` | flag | off | CI gate: like `--dry-run` (prints the outdated list, never installs) but exits 1 when any package is outdated, 0 when all are up to date. |
| `--json` | flag | off | Emit a JSON array of `{"name","current","latest"}` objects to stdout (implies `--dry-run`; no upgrade, no prompt). Combine with `--check` for a CI gate that still outputs JSON. Progress and warnings go to stderr. |
| `-i, --interactive` | flag | off | Prompt per outdated package: `[y]es, [n]o, [a]ll, [q]uit`. Selected packages are still upgraded in a single `pip install` call. |
| `--filter` | glob (repeatable) | — | Only check packages whose names match this wildcard (`*` = any chars, `?` = one char, case-insensitive). A package is included if it matches any `--filter` pattern OR any positional `PACKAGES` name. |
| `--uv` | flag | off | Use `uv pip` instead of `python -m pip`. Required for uv-managed venvs that don't include pip. |
| `--upgrade-strategy` | `eager` or `only-if-needed` | `only-if-needed` | Passed through to pip. `eager` upgrades all dependencies to latest; `only-if-needed` only upgrades dependencies if required by the upgraded packages. |
| `--skip` | string (repeatable) | — | Package names to exclude (case-insensitive). Merged with the always-skipped `pip`. |
| `--pre` | flag | off | Consider pre-releases (dev/a/b/c/rc) as candidates for "latest". |
| `--target` | enum | all | Maximum upgrade level to apply: `patch`, `minor`, or `major`. `patch` allows only patch (or finer) bumps; `minor` allows minor + patch; `major` allows everything. Omit to allow all upgrades. |
| `-j, --jobs` | usize | 32 | Parallel PyPI requests. Clamped to `[1, selected.len()]`. |
| `--save` | path | — | After a successful upgrade, update `==` pins in this file to match the upgraded versions. Preserves comments, blank lines, `-r`/`-e`/`--index-url` lines, and non-`==` specifiers. Only `name==old_version` lines for upgraded packages are changed. |
| `--rollback` | flag | off | Restore packages to pre-upgrade versions from `.pyup-snapshot.json` in CWD. Reads the snapshot, reinstalls old versions in a single `pip install` call, then deletes the snapshot. Exits before the normal check/upgrade flow. |
| `--no-check` | flag | off | Skip the post-upgrade `pip check` (or `uv pip check`) consistency verification. By default, pyup runs `pip check` after every upgrade and reports any issues, suggesting `--rollback` if problems are found. |
| `-h, --help` | | | Print help. |
| `-V, --version` | | | Print version. |

### Exit codes

- `0`: success. Includes `--dry-run` (always 0) and `--check` when all packages are up to date.
- `1`: any error (pip list failed, pip upgrade failed, bad input), **or** `--check` found at least one outdated package.

### Output

- **stderr**: per-package progress as each PyPI check completes:
  ```
  Checking N packages on PyPI...
    [1/N] {name}  {current} -> {latest}          # outdated (green)
    [2/N] {name}  up to date ({current})          # current
    [3/N] {name}  {current} -> {latest} (skip: ...)  # skipped (constraint/target)
    [4/N] {name}  check failed                    # error (red)
  ```
  Also: skips (`skip {name}`), warnings (`warning: {name} is not installed`, `warning: could not check {name}: {error}`).
- **stdout** (human mode): the outdated table, aligned by the longest name:
  ```
  {name:<w}  {current} -> \x1b[32m{latest}\x1b[0m
  ```
  followed by `{n} package(s) outdated.` When upgrading: `Running {python} -m pip install --upgrade ...` (or `Running uv pip install --python {python} --upgrade ...` with `--uv`) then `Done. Upgraded {n} package(s).`. When nothing is outdated: `All packages are up to date.` When interactive selection yields nothing: `Nothing selected.`
- **stdout** (`--json` mode): a single JSON array of `{"name","current","latest"}` objects (empty array `[]` when nothing is outdated). No table, no summary, no prompt. Progress and warnings remain on stderr so stdout stays clean for piping.

### Confirmation

Without `--dry-run`, `--check`, `--json`, `-y`, or `--interactive`, pyup prints `Upgrade? [y/N] ` and reads one line from stdin. Only `y`/`Y` (trimmed, case-insensitive) proceeds; anything else exits 0 without upgrading. With `--interactive`, the per-package `[y/n/a/q]` prompt replaces the global confirmation (see above).

### Interactive selection (`--interactive`)

With `-i/--interactive`, pyup prompts per outdated package:
```
{name}  {current} -> {latest}  [y/n/a/q]?
```
- `y` — upgrade this package
- `n` — skip this package
- `a` — upgrade this and all remaining packages
- `q` — stop selecting (upgrade nothing more)

Selected packages are collected and upgraded in a **single** `pip install --upgrade` call. If nothing is selected, pyup prints `Nothing selected.` and exits 0. `--interactive` is incompatible with `--dry-run`, `--check`, and `--json` (those flags exit before the prompt).

## Version comparison semantics

pyup compares concrete version strings (not PEP 440 specifiers) using a tokenizer + comparator that approximates PEP 440.

### Tokenization (`tokens`)
- A version string is split into runs of alphanumeric characters.
- A new token starts at every digit↔alpha boundary (`1.0.2f` → `["1","0","2","f"]`).
- All non-alphanumeric characters are separators (`0.96(2010-08-29)` → `["0","96","2010","08","29"]`).
- Tokens are lowercased.

### Token comparison (`cmp_token`)
- Both numeric → compare as `u64`.
- Otherwise → rank by release-marker significance, then lexicographic:
  - `dev` = 0
  - `a` / `alpha` = 1
  - `b` / `beta` = 2
  - `c` / `pre` / `rc` = 3
  - `post` / `rev` = 4
  - unknown words = `u64::MAX` (sort after known markers, compare among themselves alphabetically).

### Tail ordering (`tail_order`)
When one version has more tokens than the other at a position:
- All remaining tokens are `0` → `Equal` (so `1.0` == `1.0.0.0`).
- First remaining token is numeric, or `post`/`rev` → `Greater` (the longer version is newer).
- Otherwise → `Less` (extra alpha suffix treated as older — a heuristic).

### Pre-release detection (`is_pre`)
- True if any token is `dev`, `a`, `alpha`, `b`, `beta`, `c`, `pre`, or `rc`.
- **Post-releases are NOT pre-releases** (`1.0.post1` is stable).

### Known simplifications vs strict PEP 440
- Epoch `!` is not parsed specially; the epoch number competes as the first numeric token.
- Local version segments (`+local`) are tokenized but not stripped; they sort as words.
- `~=` / `===` specifiers are out of scope (pyup compares concrete versions, not specifiers).

### Upgrade-level classification (`bump_level`)
Given a `current` and `latest` where `latest > current`, the bump is classified by the first differing component of the `[major, minor, patch]` numeric prefix (each padded with 0):

- major differs → `Major`
- minor differs → `Minor`
- patch differs (or only pre/post/local-only change) → `Patch`

`--target <level>` keeps an outdated package only when `bump <= target` (using `Bump` ordering `Patch < Minor < Major`). So `--target patch` excludes minor/major jumps; `--target minor` excludes major; `--target major` allows everything. Pre/post-only changes (e.g. `1.0` → `1.0.post1`) are `Patch` and pass all targets.

## PyPI integration contract

- Endpoint: `GET https://pypi.org/pypi/{name}/json`
- **Fast path** (default): reads the response in 8KB chunks until `info.version` is found (up to 128KB max). This avoids downloading the full `releases` object, which can be 12MB+ for packages with many versions. `info.version` position varies by package: ~7KB (six), ~28KB (ruff), ~44KB (orjson), ~82KB (matplotlib — long description/classifiers in the info object).
- **Full parse** (fallback): only when `info.version` is not in the first 128KB (extremely rare) or when it's a pre-release and `--pre` is not set (need `releases` to find latest stable). pyup re-requests the full JSON and scans `releases`.
- **Yanked releases**: versions where all files have `yanked: true`, or the file list is empty, are skipped (only checked during full parse). This prevents pyup from recommending uninstallable versions.
- HTTP client: `ureq::Agent` with 10s connect timeout, 30s read timeout, reused across all checks.
- Failures (network, non-200, malformed JSON, no releases) are reported as `warning: could not check {name}: {error}` on stderr; the package is excluded from the outdated list. pyup does not abort on a single fetch failure.

## pip integration contract

- Installed set: `{python} -m pip list --format=json` → JSON array of `{"name","version"}`. With `--uv`: `uv pip list --python {python} --format=json` (same JSON shape).
- Upgrade: a single `{python} -m pip install --upgrade [--upgrade-strategy S] {name}=={latest} ...` with all outdated specs concatenated. With `--uv`: `uv pip install --python {python} --upgrade [--upgrade-strategy S] {name}=={latest} ...`.
- **Conflict retry**: if the single pip call fails (dependency conflict), pyup automatically retries packages individually, skipping the ones that conflict. Successfully upgraded packages are counted; conflicting packages are reported as skipped.
- **Dependency specifier constraints**: before checking PyPI, pyup scans the local environment for PEP 440 version specifiers (`==`, `!=`, `>=`, `<=`, `>`, `<`, `~=`) in installed package requirements (via `importlib.metadata`). If upgrading a package would violate any specifier imposed by another installed package, pyup skips it. Examples: `pydantic 2.13.4` requires `pydantic-core==2.46.4`, so pyup skips upgrading `pydantic-core` to `2.48.0`. `ibm-cos-sdk` requires `jmespath>=0.10.0,<=1.0.1`, so pyup skips upgrading `jmespath` to `1.1.0`. The `~=` compatible-release operator is fully supported (e.g. `~=1.4.2` means `>=1.4.2, <1.5.0`).
- `pip` is always in the skip list (lowercased) to avoid self-upgrade foot-guns.
- Yanked releases: `latest()` skips versions where all files are yanked or the file list is empty, preventing pyup from recommending uninstallable versions.

## Requirements file sync (`--save`)

After a successful upgrade, if `--save <FILE>` is specified, pyup updates `==` pins in the file to match the upgraded versions:

- **Updated**: lines matching `name==old_version` where `name` was upgraded. The version is replaced in-place, preserving leading whitespace and trailing comments.
- **Preserved unchanged**: comments (`#`), blank lines, option lines (`-r`, `-e`, `--index-url`, `--extra-index-url`), and lines with non-`==` specifiers (`>=`, `<=`, `~=`, `!=`).
- **Name normalization**: PEP 503 (lowercase + `_` → `-`), so `pydantic_core==2.41.5` matches an upgrade to `pydantic-core`.
- **No-op**: if no pins match upgraded packages, pyup prints `--save: no pins to update in {file}` and does not write.
- **Output**: `Updated {n} pin(s) in {file}.` on success.
- `--save` is ignored in `--dry-run`/`--check`/`--json` mode (those exit before the upgrade step).

## Rollback (`--rollback`)

Before every upgrade (when not `--dry-run`/`--check`/`--json`/`--rollback`), pyup saves a snapshot of the packages being upgraded to `.pyup-snapshot.json` in CWD:

```json
{
  "six": "1.16.0",
  "requests": "2.31.0"
}
```

`pyup --rollback` reads the snapshot and reinstalls the old versions in a single `pip install name==old_version ...` call. After a successful rollback, the snapshot file is deleted. If no snapshot exists, pyup prints an error and exits 1.

- The snapshot only records packages that were upgraded — not the entire installed set.
- The snapshot is overwritten on each upgrade (only the most recent upgrade can be rolled back).
- `--rollback` bypasses the normal check/upgrade flow entirely (no PyPI fetch, no confirmation prompt).
- `--rollback` works with `--uv` and `--python` flags to target the correct environment.

## Post-upgrade consistency check

After a successful upgrade (when not `--dry-run`/`--check`/`--json`/`--rollback`/`--no-check`), pyup runs `pip check` (or `uv pip check` with `--uv`) to verify the environment is consistent:

- **Success**: `pip check` exits 0 — no output (or pip's "No broken requirements found" message on stderr).
- **Failure**: `pip check` exits non-zero — pyup prints the issues on stderr and suggests `pyup --rollback`.
- **Non-fatal**: The check never changes pyup's exit code. It only informs.
- **Disable**: `--no-check` skips the check entirely.
