# Agent Development Loop

This document defines the continuous improvement cycle for the **pyup** crate — a small Rust CLI that updates all outdated Python packages in a single `pip install --upgrade` call.

## Project Structure

```
.
├── src/
│   ├── lib.rs          # crate root: pip-list parsing, PyPI latest-version fetch,
│   │                   # PEP 440-ish version tokenizer + comparator, pre-release detection
│   └── main.rs         # CLI entry point (clap): installed-list, parallel PyPI check,
│                       # outdated diff, confirmation, single pip upgrade call
├── examples/
│   ├── compare.rs      # version comparison demo
│   └── latest.rs       # fetch latest version from PyPI demo
├── tests/
│   └── cli.rs          # end-to-end CLI tests against a throwaway venv (six==1.16.0)
├── Cargo.toml          # package metadata, deps (clap, serde_json, ureq)
└── Cargo.lock
```

## The Loop

### 0. Consult MEMORY.md Before Starting
**CRITICAL**: Always begin each task by reading relevant sections of `MEMORY.md`. This prevents:
- Reinventing solutions to already-solved problems
- Repeating known mistakes and anti-patterns
- Missing established conventions for similar features
- Ignoring domain-specific pitfalls (PEP 440 edge cases, PyPI API quirks, pip subprocess behavior, version-token parsing)

**How to consult MEMORY.md**:
1. Search for keywords related to your task (e.g., "PEP 440", "pre-release", "post-release", "PyPI JSON", "pip list", "venv test")
2. Read relevant pattern sections for context and proven approaches
3. Follow established conventions unless there's a clear reason to diverge
4. If MEMORY.md lacks relevant patterns, note this during the harvest step (Step 4)

### 1. Complete Remaining TODO Items
Pick the next highest-priority item from `TODO.md` (or `ARCHITECTURE.md` if the task is architectural). If no high-priority items remain, run the competitive intelligence step to seed new work. Implement with minimal, focused changes. Do not add speculative features.

### 2. Create Tests and Examples
For every new capability:
- Add inline `#[cfg(test)] mod tests` in the relevant source file — exercise the feature end-to-end
- Add unit tests for core logic (version comparison, tokenization, pip-list parsing) — no network needed
- Provide a minimal usage example in `examples/` if the feature is library-facing
- Add a CLI test to `tests/cli.rs` if there's a CLI dispatch path; prefer the throwaway-venv pattern over mocking pip
- Mark network-dependent tests `#[ignore = "requires network"]` so `cargo test` stays hermetic

### 3. Ensure `cargo test` Passes
Run the full test suite:
```bash
cargo test                  # inline unit tests + CLI tests (venv-backed)
cargo test --examples       # examples compile and run
cargo clippy                # lint pass (warnings acceptable but noted)
```
Fix any failures before proceeding. Note: CLI tests create a real venv in the system temp dir and install `six==1.16.0`; they require `python3` on PATH and network access for the upgrade step.

### 4. Harvest to MEMORY.md
After each completed feature, extract patterns and best practices:
- **Success patterns**: What worked well and should be repeated
- **Anti-patterns**: What to avoid in future implementations
- **Domain knowledge**: PEP 440 ordering rules (pre/post/dev release significance, epoch `2!`, date-based versions, local `+local` segments), PyPI JSON API shape (`releases` map, `info.version`), pip subprocess quirks (`--format=json`, exit codes, stderr)
- **Rust patterns**: pyup-specific conventions for the version tokenizer, comparator, and clap CLI dispatch
- **Testing patterns**: How to assert on version orderings, venv fixture setup, hermetic vs network tests

Add these to `MEMORY.md` with clear categories and references to specific files/lines.

**Harvest Quality Checklist**:
- [ ] Added success patterns with code examples where useful
- [ ] Documented anti-patterns with what to avoid instead
- [ ] Included domain-specific gotchas and edge cases (PEP 440 corner cases, PyPI API shape)
- [ ] Referenced specific files/lines for future lookup
- [ ] Used existing MEMORY.md categories or created new ones if needed
- [ ] Made entries searchable with relevant keywords
- [ ] Noted any gaps found in MEMORY.md during Step 0 consultation

### 5. Loop Back to Step 1
Return to `TODO.md` and pick the next item. Repeat until the backlog is clear.

### 6. Audit and Optimize
After each batch of features, perform a quality pass:
- **Maintainability**: Are functions small and well-named? Is the module structure logical?
- **Leanness**: Remove dead code, unused imports, and speculative abstractions
- **Wiring**: Ensure all new features are properly integrated into `lib.rs` (public API) and `main.rs` (CLI flags/dispatch)
- **Small footprint**: Avoid unnecessary dependencies; prefer standard library or lightweight crates (pyup intentionally stays minimal: `clap`, `serde_json`, `ureq`)
- **Consistency**: Match existing code style and patterns (Rust 2021 edition, `Result<_, String>` error alias, lowercase-normalized package names)
- **Versioning fidelity**: Verify `cmp_version` against PEP 440 reference cases and real-world PyPI version strings

### 7. Competitive Intelligence
Research similar tools (e.g. `pip-review`, `pip-tools`, `uv pip`, `pipupgrade`, `pip-outdated`). Identify capabilities they have that this project lacks (e.g. requirements.txt sync, hash pinning, dependency resolution, pipx support, multiple Python targets). Add the most valuable ones to the `TODO.md` brainstorming section. Prioritize features that preserve pyup's core value: **one call to upgrade everything**, minimal config, fast parallel checks.

### 8. Update Documentation
Keep all project docs aligned with the current implementation. Root docs (required):

- **`README.md`**: Quick start, CLI usage, feature list, install instructions
- **`ARCHITECTURE.md`**: Module relationships, data flow, design decisions
- **`TODO.md`**: Mark completed items, move them to Done, keep brainstorming current
- **`SPEC.md`**: CLI flags, version comparison semantics, PyPI/ pip integration contract
- **`MEMORY.md`**: Harvested patterns, domain knowledge, technical conventions

Update **`AGENTS.md`** (this file) if the loop itself evolves.

## Memory System (MEMORY.md)

### Purpose
`MEMORY.md` is the institutional knowledge repository that accelerates development by:
- **Preventing wheel reinvention**: Reuse proven patterns instead of guessing
- **Domain knowledge preservation**: Capture PEP 440 rules and pip/PyPI quirks that may be counter-intuitive
- **Onboarding acceleration**: New contributors (human or AI) can understand patterns quickly
- **Quality consistency**: Ensure all features follow established conventions

### Structure
Organize `MEMORY.md` into these sections:

#### 1. Version Comparison Patterns
- Tokenizer behavior (`tokens`): alphanumeric runs split on digit/alpha boundaries, punctuation as separators, lowercasing
- `cmp_token`: numeric tokens compared as integers; non-numeric via `word_rank` (dev < a/alpha < b/beta < c/pre/rc < post/rev) then lexicographic
- `tail_order`: how a version that only exists on one side compares (all-zeros = equal; numeric/post = greater; other alpha = less)
- `is_pre`: pre-release detection (dev/a/b/c/rc markers); post-releases are NOT pre-releases

#### 2. PyPI & pip Integration Patterns
- PyPI JSON API: `https://pypi.org/pypi/{name}/json`, `releases` map keyed by version string
- `latest()` selection: iterate `releases` keys, skip pre-releases unless `--pre`, pick max by `cmp_version`
- `ureq::Agent` reuse with connect/read timeouts; parallel fetch via `thread::scope` + `mpsc`
- pip subprocess: `pip list --format=json` for installed set, `pip install --upgrade <spec>...` for the single upgrade call
- Default skips: `pip` is always skipped to avoid self-upgrade foot-guns

#### 3. CLI Patterns
- `clap` derive: positional `packages` filter, `-p/--python`, `-y/--yes`, `--dry-run`, `--skip` (repeatable), `--pre`, `-j/--jobs`
- Confirmation prompt (`[y/N]`) bypassed by `-y` or `--dry-run`
- Output formatting: aligned name column, green ANSI for latest version, summary counts

#### 4. Testing Patterns
- Inline unit tests for pure logic (`cmp_version`, `tokens`, `is_pre`, `parse_pip_list`) — hermetic, fast
- `check(a, b, expect)` helper asserts both directions to catch comparator asymmetry bugs
- CLI tests in `tests/cli.rs` use a real throwaway venv (`std::env::temp_dir`) with `six==1.16.0` as the canonical outdated fixture
- Network-dependent library tests marked `#[ignore = "requires network"]`
- `installed_version` helper parses `pip show` output for post-upgrade verification

### Maintaining MEMORY.md Quality

**When to Update MEMORY.md**:
- After completing any non-trivial feature or bug fix
- When discovering a new pattern or anti-pattern
- After resolving a tricky debugging session (especially PEP 440 ordering or pip subprocess issues)
- When establishing new conventions
- When a known reference version or validation case is confirmed

**How to Write Good MEMORY.md Entries**:
1. **Be specific**: Reference actual files and line numbers where patterns occur
2. **Show examples**: Include minimal code snippets demonstrating the pattern
3. **Explain why**: Don't just say what—explain the reasoning behind the pattern
4. **Link related patterns**: Cross-reference related entries with `[[PatternName]]`
5. **Keep it searchable**: Use keywords that future developers will search for
6. **Date entries**: Add dates so readers know how current the information is

**Signs MEMORY.md Needs Attention**:
- Same questions or patterns coming up repeatedly in development
- Developers (human or AI) solving problems that should be documented
- Frequent bugs in similar areas (indicates missing anti-pattern documentation)
- New contributors asking the same questions
- Version-comparison regressions on real PyPI version strings

**MEMORY.md Hygiene Routine** (run monthly):
- [ ] Review for outdated information (deprecated APIs, changed conventions)
- [ ] Consolidate redundant entries
- [ ] Add missing patterns from recent work
- [ ] Update cross-references if structure changed
- [ ] Verify all file references still exist
- [ ] Check for PEP 440 / PyPI learnings that weren't captured

## Principles

- **Simplicity over flexibility**: Solve the problem at hand, not every hypothetical future problem
- **Surgical changes**: Touch only what you must; clean up only your own mess
- **Goal-driven**: Every change should have a verifiable success criterion
- **Test before ship**: No feature is complete until it has passing tests
- **Docs are code**: Documentation drift is a bug
- **One call to upgrade everything**: Preserve pyup's core value — a single `pip install --upgrade` for all outdated packages. Avoid features that fragment this into many calls or heavy resolvers
- **Versioning fidelity**: `cmp_version` must track PEP 440 as closely as practical; never compromise ordering correctness for convenience
- **Memory first**: Consult `MEMORY.md` before starting work—reuse proven patterns, avoid known pitfalls, follow established conventions. If MEMORY.md lacks relevant information, note the gap and fill it during harvest
- **Pattern harvesting**: After success, update `MEMORY.md` with patterns, anti-patterns, and learnings so others benefit from your experience
- **Memory hygiene**: Keep MEMORY.md current, searchable, and cross-referenced. It's only valuable if maintained

## File Positioning and Value

### README.md
- **Value**: User-facing documentation and project overview
- **Audience**: Users, contributors, stakeholders
- **Position**: Entry point for anyone discovering the project
- **Focus**: Features, quick start, CLI usage, install instructions, architecture summary

### TODO.md
- **Value**: Feature roadmap and backlog management
- **Audience**: Development team (human and AI agents)
- **Position**: Development planning and prioritization
- **Focus**: What to build next, what's done, competitive intelligence

### ARCHITECTURE.md
- **Value**: Module relationships, data flow, and design decisions
- **Audience**: Contributors maintaining or extending the crate
- **Position**: Structural reference for the codebase
- **Focus**: Module boundaries, data flow, the parallel-fetch + single-upgrade pipeline

### SPEC.md
- **Value**: Interface specification for the CLI and version semantics
- **Audience**: Users and contributors integrating with pyup
- **Position**: Contract definition for inputs and outputs
- **Focus**: CLI flags, version comparison semantics, PyPI/ pip integration contract

### MEMORY.md
- **Value**: Institutional knowledge and pattern library
- **Audience**: Development team (accelerates onboarding and consistency)
- **Position**: Development acceleration and quality consistency
- **Focus**: Proven patterns, domain knowledge, technical conventions
- **Update**: Must be updated after each completed feature to capture patterns and lessons learned

### AGENTS.md (this file)
- **Value**: Development process and workflow definition
- **Audience**: AI agents and human developers following the development loop
- **Position**: Process automation and continuous improvement
- **Focus**: How we work, the loop, memory system, principles
- **Update**: This file should be updated when the development loop itself evolves or when new process patterns emerge

## How These Files Work Together

1. **README.md** tells stakeholders what the project is and how to use it
2. **SPEC.md** defines the CLI and version-comparison contract
3. **ARCHITECTURE.md** describes how the modules fit together
4. **TODO.md** tells developers what to build next (driven by competitive intelligence)
5. **AGENTS.md** tells agents how to work through the TODO items with quality and memory
6. **MEMORY.md** captures what we learned so we don't repeat mistakes and provides proven patterns to accelerate development

The loop reinforces these files:
Consult MEMORY.md → Complete TODO → Test → Harvest to MEMORY → Optimize → Research → Update TODO

This creates a flywheel of continuous improvement with institutional knowledge preservation. **MEMORY.md is both the starting point (consult before work) and the destination (harvest after work), creating a virtuous cycle of learning and improvement.**
