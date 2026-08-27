use serde_json::Value;
use std::cmp::Ordering;

/// Parse `pip list --format=json` output into (name, version) pairs.
pub fn parse_pip_list(json: &str) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("bad pip output: {e}"))?;
    let arr = v.as_array().ok_or("bad pip output")?;
    Ok(arr
        .iter()
        .filter_map(|p| {
            Some((
                p["name"].as_str()?.to_string(),
                p["version"].as_str()?.to_string(),
            ))
        })
        .collect())
}

/// A dependency constraint: package `dep` is pinned to exactly `version` by package `by`.
#[derive(Debug, Clone)]
pub struct Constraint {
    pub dep: String,    // normalized lowercase name
    pub version: String, // exact pinned version
    pub by: String,      // package that imposes the pin
}

/// Parse the JSON output of the constraint-detection Python script.
/// Format: `[{"dep": "pydantic-core", "version": "2.46.4", "by": "pydantic"}, ...]`
pub fn parse_constraints(json: &str) -> Result<Vec<Constraint>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("bad constraint output: {e}"))?;
    let arr = v.as_array().ok_or("bad constraint output")?;
    Ok(arr
        .iter()
        .filter_map(|c| {
            Some(Constraint {
                dep: c["dep"].as_str()?.to_ascii_lowercase(),
                version: c["version"].as_str()?.to_string(),
                by: c["by"].as_str()?.to_string(),
            })
        })
        .collect())
}

/// Check if upgrading `name` to `latest` would violate any exact pin constraint.
/// Returns the constraining package name if violated, or None if OK.
pub fn violates_constraint(
    name: &str,
    latest: &str,
    constraints: &[Constraint],
) -> Option<String> {
    // Normalize: lowercase and replace underscores with hyphens (PEP 503 normalization).
    let lower = name.to_ascii_lowercase().replace('_', "-");
    for c in constraints {
        if c.dep == lower && c.version != latest {
            return Some(c.by.clone());
        }
    }
    None
}

/// Parsed `[tool.pyup]` config from `pyproject.toml`.
/// All fields are optional; CLI flags override any set values.
#[derive(Default, Debug)]
pub struct PyupConfig {
    pub python: Option<String>,
    pub skip: Vec<String>,
    pub pre: Option<bool>,
    pub target: Option<String>,
    pub jobs: Option<usize>,
    pub upgrade_strategy: Option<String>,
    pub filter: Vec<String>,
}

/// Parse a `[tool.pyup]` section from pyproject.toml content.
/// Minimal TOML reader — handles `key = value`, `key = ["a", "b"]`, `key = true/false`, integers.
/// Only reads the `[tool.pyup]` table; other sections are ignored.
pub fn parse_pyproject_config(toml: &str) -> PyupConfig {
    let mut cfg = PyupConfig::default();
    let mut in_section = false;

    for line in toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') {
            in_section = trimmed == "[tool.pyup]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let key = key.trim();
            let val = val.trim();
            match key {
                "python" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.python = Some(s);
                    }
                }
                "skip" => cfg.skip = parse_toml_string_array(val),
                "filter" => cfg.filter = parse_toml_string_array(val),
                "pre" => cfg.pre = parse_toml_bool(val),
                "target" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.target = Some(s);
                    }
                }
                "jobs" => cfg.jobs = val.parse::<usize>().ok(),
                "upgrade-strategy" | "upgrade_strategy" => {
                    if let Some(s) = parse_toml_string(val) {
                        cfg.upgrade_strategy = Some(s);
                    }
                }
                _ => {}
            }
        }
    }
    cfg
}

fn parse_toml_string(val: &str) -> Option<String> {
    let val = val.trim();
    if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
        Some(val[1..val.len() - 1].to_string())
    } else {
        None
    }
}

fn parse_toml_bool(val: &str) -> Option<bool> {
    match val.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_toml_string_array(val: &str) -> Vec<String> {
    let val = val.trim();
    if !val.starts_with('[') || !val.ends_with(']') {
        return Vec::new();
    }
    let inner = &val[1..val.len() - 1];
    inner
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .filter_map(parse_toml_string)
        .collect()
}

/// Fetch the latest version of `name` from PyPI.
/// Uses a streaming fast path: reads the response in 8KB chunks until `info.version`
/// is found (up to 128KB max), avoiding downloading the full `releases` object
/// (which can be 12MB+ for heavy packages). Falls back to full parse only if the
/// fast path can't find `info.version` within the first 128KB (extremely rare) or
/// if `info.version` is a pre-release and `--pre` is not set.
pub fn latest(agent: &ureq::Agent, name: &str, pre: bool) -> Result<String, String> {
    let resp = agent
        .get(&format!("https://pypi.org/pypi/{name}/json"))
        .call()
        .map_err(|e| format!("request failed: {e}"))?;

    // Fast path: read response in 8KB chunks until we find info.version (up to 128KB).
    // info.version is at ~7KB for simple packages, ~28KB for ruff, ~44KB for orjson,
    // ~82KB for matplotlib (long descriptions/classifiers in the info object).
    // This avoids downloading the full releases object (12MB+ for heavy packages).
    if let Ok(version) = latest_fast_path(resp, pre) {
        return Ok(version);
    }

    // Fallback: full parse (only when info.version isn't in the first 128KB — extremely rare).
    // Requires a new request since the fast path consumed the body.
    let resp = agent
        .get(&format!("https://pypi.org/pypi/{name}/json"))
        .call()
        .map_err(|e| format!("request failed: {e}"))?;
    let v: Value = resp
        .into_json()
        .map_err(|e| format!("bad json: {e}"))?;
    latest_from_json(&v, pre)
}

/// Try to extract the latest version by reading the response in chunks until
/// `info.version` is found (up to 128KB). Returns `Ok(version)` if found and usable.
/// Returns `Err` if the fast path can't be used (caller should fall back to full parse).
fn latest_fast_path(resp: ureq::Response, pre: bool) -> Result<String, String> {
    use std::io::Read;

    let mut reader = resp.into_reader();
    let mut buf = Vec::with_capacity(131072); // 128KB max
    let mut chunk = [0u8; 8192]; // 8KB chunks

    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                // Check if we have info.version yet.
                let prefix = String::from_utf8_lossy(&buf);
                if let Some(version) = extract_info_version(&prefix, pre) {
                    return Ok(version);
                }
                // Stop at 128KB — if info.version isn't here, fall back to full parse.
                if buf.len() >= 131072 {
                    break;
                }
            }
            Err(e) => return Err(format!("read error: {e}")),
        }
    }

    // Final check on the full buffer.
    let prefix = String::from_utf8_lossy(&buf);
    extract_info_version(&prefix, pre)
        .ok_or_else(|| "info.version not in first 128KB".into())
}

/// Extract `info.version` from a JSON prefix. Returns `Some(version)` if found and usable.
/// Returns `None` if not found, or if it's a pre-release and `--pre` is not set
/// (caller should fall back to full parse to find the latest stable version).
fn extract_info_version(prefix: &str, pre: bool) -> Option<String> {
    // Find the "info" object first, then search for "version" within it.
    // This avoids matching "version" in other fields (e.g. classifiers, description).
    let info_pos = prefix.find("\"info\"")?;
    let info_section = &prefix[info_pos..];
    let key = "\"version\":\"";
    let start = info_section.find(key)? + key.len();
    let end = info_section[start..].find('"')? + start;
    let version = &info_section[start..end];

    // If --pre is not set and info.version is a pre-release, we can't use the fast path
    // because we need to scan releases for the latest stable version.
    if !pre && is_pre(version) {
        return None;
    }

    Some(version.to_string())
}

/// Pick the latest installable version from a PyPI JSON response.
/// Skips pre-releases (unless `pre`), yanked releases (all files yanked),
/// and releases with no installable files.
pub fn latest_from_json(v: &Value, pre: bool) -> Result<String, String> {
    let releases = v["releases"].as_object().ok_or("no releases field")?;
    let mut best: Option<&str> = None;
    for (ver, files) in releases {
        if !pre && is_pre(ver) {
            continue;
        }
        // Skip releases with no files or all files yanked.
        let empty = Vec::new();
        let files_arr = files.as_array().unwrap_or(&empty);
        if files_arr.is_empty() || files_arr.iter().all(|f| f["yanked"].as_bool() == Some(true)) {
            continue;
        }
        best = Some(match best {
            None => ver.as_str(),
            Some(b) => {
                if cmp_version(ver, b) == Ordering::Greater {
                    ver.as_str()
                } else {
                    b
                }
            }
        });
    }
    best.map(str::to_string).ok_or_else(|| "no releases".into())
}

/// Split a version string into comparable lowercase tokens of digit/alpha runs.
/// Punctuation and any other characters act as separators.
pub fn tokens(v: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_digit: Option<bool> = None;
    for c in v.chars() {
        if c.is_ascii_alphanumeric() {
            let d = c.is_ascii_digit();
            if let Some(prev) = cur_digit {
                if prev != d {
                    out.push(std::mem::take(&mut cur));
                }
            }
            cur_digit = Some(d);
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            cur_digit = None;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.into_iter().map(|t| t.to_ascii_lowercase()).collect()
}

/// PEP 440-ish significance of a release marker word.
fn word_rank(t: &str) -> Option<u64> {
    match t {
        "dev" => Some(0),
        "a" | "alpha" => Some(1),
        "b" | "beta" => Some(2),
        "c" | "pre" | "rc" => Some(3),
        "post" | "rev" => Some(4),
        _ => None,
    }
}

/// True if the version looks like a pre-release (dev/a/b/c/rc marker present).
/// Post-releases are stable releases and are NOT pre-releases.
pub fn is_pre(v: &str) -> bool {
    tokens(v)
        .iter()
        .any(|t| matches!(t.as_str(), "dev" | "a" | "alpha" | "b" | "beta" | "c" | "pre" | "rc"))
}

/// Case-insensitive wildcard match: `*` matches zero or more chars, `?` matches one char.
/// All other chars match literally. Used by `--filter` for package name globbing.
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let p = pattern.to_ascii_lowercase().chars().collect::<Vec<_>>();
    let n = name.to_ascii_lowercase().chars().collect::<Vec<_>>();
    glob_match_inner(&p, 0, &n, 0)
}

fn glob_match_inner(p: &[char], pi: usize, n: &[char], ni: usize) -> bool {
    match (p.get(pi), n.get(ni)) {
        (None, None) => true,
        (None, Some(_)) => false,
        (Some('*'), _) => {
            // Skip consecutive stars, then try matching the rest at every position.
            let next = p.iter().skip(pi).position(|&c| c != '*').map(|i| pi + i).unwrap_or(p.len());
            if next >= p.len() {
                return true; // trailing * matches everything
            }
            (ni..=n.len()).any(|j| glob_match_inner(p, next, n, j))
        }
        (Some('?'), Some(_)) => glob_match_inner(p, pi + 1, n, ni + 1),
        (Some(&pc), Some(&nc)) if pc == nc => glob_match_inner(p, pi + 1, n, ni + 1),
        _ => false,
    }
}

fn cmp_token(x: &str, y: &str) -> Ordering {
    match (x.parse::<u64>(), y.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        _ => {
            let rank = |t: &str| word_rank(t).unwrap_or(u64::MAX);
            rank(x).cmp(&rank(y)).then_with(|| x.cmp(y))
        }
    }
}

/// How a version that only exists on one side compares at that position.
fn tail_order(rest: &[String]) -> Ordering {
    if rest.iter().all(|t| t == "0") {
        return Ordering::Equal;
    }
    match rest[0].as_str() {
        t if t.chars().all(|c| c.is_ascii_digit()) => Ordering::Greater,
        "post" | "rev" => Ordering::Greater,
        _ => Ordering::Less,
    }
}

pub fn cmp_version(a: &str, b: &str) -> Ordering {
    let (ta, tb) = (tokens(a), tokens(b));
    for i in 0..ta.len().max(tb.len()) {
        let ord = match (ta.get(i), tb.get(i)) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => tail_order(&tb[i..]).reverse(),
            (Some(_), None) => tail_order(&ta[i..]),
            (Some(x), Some(y)) => cmp_token(x, y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

/// Coarse upgrade granularity between two concrete version strings.
/// Ordered `Patch < Minor < Major` so a target threshold can be compared with `<=`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Bump {
    Patch,
    Minor,
    Major,
}

/// First three numeric components of `v` as `[major, minor, patch]`, padded with 0.
/// Non-numeric tokens (e.g. a leading `v`, pre/post markers) are skipped.
fn numeric_prefix(v: &str) -> [u64; 3] {
    let mut nums = tokens(v).into_iter().filter_map(|t| t.parse::<u64>().ok());
    [
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
        nums.next().unwrap_or(0),
    ]
}

/// Classify the bump from `current` to `latest` as `Patch`, `Minor`, or `Major`.
/// Returns `None` when `latest` is not strictly greater than `current`.
/// Pre/post/local-only changes (e.g. `1.0` -> `1.0.post1`) classify as `Patch`,
/// the finest granularity, so `--target patch` still picks them up.
pub fn bump_level(current: &str, latest: &str) -> Option<Bump> {
    if cmp_version(latest, current) != Ordering::Greater {
        return None;
    }
    let (c, l) = (numeric_prefix(current), numeric_prefix(latest));
    if c[0] != l[0] {
        Some(Bump::Major)
    } else if c[1] != l[1] {
        Some(Bump::Minor)
    } else {
        Some(Bump::Patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;
    use std::cmp::Ordering::*;

    fn check(a: &str, b: &str, expect: Ordering) {
        assert_eq!(cmp_version(a, b), expect, "cmp({a:?}, {b:?})");
        let rev = match expect {
            Less => Greater,
            Equal => Equal,
            Greater => Less,
        };
        assert_eq!(cmp_version(b, a), rev, "cmp({b:?}, {a:?}) reversed");
    }

    #[test]
    fn tokenizes_weird_versions() {
        let toks = |v: &str| -> Vec<String> { tokens(v) };
        assert_eq!(toks("1.0.0"), vec!["1", "0", "0"]);
        assert_eq!(toks("1.0.0.post1"), vec!["1", "0", "0", "post", "1"]);
        assert_eq!(toks("0.96(2010-08-29)"), vec!["0", "96", "2010", "08", "29"]);
        assert_eq!(toks("v1.2"), vec!["v", "1", "2"]);
        assert_eq!(toks("2!1.0"), vec!["2", "1", "0"]);
        assert!(toks("???").is_empty());
    }

    #[test]
    fn numeric_ordering() {
        check("1.2.3", "1.2.3", Equal);
        check("2.0.0", "2.0", Equal);
        check("1.0", "1.0.0.0", Equal);
        check("1.9", "1.10", Less);
        check("1.9.9", "1.10.0", Less);
        check("0.0.1", "0.0.2", Less);
        check("1", "2", Less);
        check("12.0", "3.0", Greater);
    }

    #[test]
    fn prereleases_sort_before_final() {
        check("1.0rc1", "1.0", Less);
        check("1.0.0rc1", "1.0.0", Less);
        check("1.0a1", "1.0b1", Less);
        check("1.0b1", "1.0rc1", Less);
        check("1.0rc1", "1.0rc2", Less);
        check("1.0.dev1", "1.0", Less);
        check("1.0.dev1", "1.0a1", Less);
        check("1.0a2", "1.0a10", Less);
        check("2.0.0b4", "2.0.0", Less);
    }

    #[test]
    fn postreleases_sort_after_final() {
        check("1.0", "1.0.post1", Less);
        check("1.0.post1", "1.0.post2", Less);
        check("1.0.0.post1", "1.0.0", Greater);
        check("1.0.post1", "1.0.1", Less);
        check("2.9.0", "2.9.0.post0", Less);
        check("2026.1.post1", "2026.3", Less);
    }

    #[test]
    fn date_based_and_odd_versions() {
        check("20251230", "20260107", Less);
        check("0.96(2010-08-29)", "0.98.3", Less);
        check("2026.2", "2026.10", Less);
        check("1.0.2f", "1.0.2f", Equal);
    }

    #[test]
    fn parses_pyproject_config() {
        let toml = r#"
[project]
name = "myapp"
version = "1.0"

[tool.pyup]
python = "/usr/local/bin/python3"
skip = ["pip", "setuptools", "wheel"]
pre = false
target = "minor"
jobs = 32
upgrade-strategy = "eager"
filter = ["py*", "six"]

[tool.other]
ignored = true
"#;
        let cfg = parse_pyproject_config(toml);
        assert_eq!(cfg.python.as_deref(), Some("/usr/local/bin/python3"));
        assert_eq!(cfg.skip, vec!["pip", "setuptools", "wheel"]);
        assert_eq!(cfg.pre, Some(false));
        assert_eq!(cfg.target.as_deref(), Some("minor"));
        assert_eq!(cfg.jobs, Some(32));
        assert_eq!(cfg.upgrade_strategy.as_deref(), Some("eager"));
        assert_eq!(cfg.filter, vec!["py*", "six"]);
    }

    #[test]
    fn pyproject_config_defaults_when_no_section() {
        let toml = r#"
[project]
name = "myapp"
"#;
        let cfg = parse_pyproject_config(toml);
        assert!(cfg.python.is_none());
        assert!(cfg.skip.is_empty());
        assert!(cfg.pre.is_none());
        assert!(cfg.target.is_none());
        assert!(cfg.jobs.is_none());
        assert!(cfg.upgrade_strategy.is_none());
        assert!(cfg.filter.is_empty());
    }

    #[test]
    fn pyproject_config_handles_underscore_key() {
        let toml = r#"
[tool.pyup]
upgrade_strategy = "only-if-needed"
"#;
        let cfg = parse_pyproject_config(toml);
        assert_eq!(cfg.upgrade_strategy.as_deref(), Some("only-if-needed"));
    }

    #[test]
    fn constraint_violation_detected() {
        let constraints = vec![
            Constraint { dep: "pydantic-core".into(), version: "2.46.4".into(), by: "pydantic".into() },
        ];
        // Upgrading pydantic-core to 2.48.0 violates the pin.
        assert_eq!(
            violates_constraint("pydantic_core", "2.48.0", &constraints),
            Some("pydantic".into())
        );
        // Upgrading to the exact pinned version is OK.
        assert_eq!(
            violates_constraint("pydantic_core", "2.46.4", &constraints),
            None
        );
        // Unconstrained package is OK.
        assert_eq!(
            violates_constraint("six", "1.17.0", &constraints),
            None
        );
    }

    #[test]
    fn fast_path_extracts_version_from_prefix() {
        // Simulate a PyPI JSON prefix that contains info.version.
        let prefix = r#"{"info":{"author":"John","author_email":null,"version":"2.48.0","yanked":false},"releases":{"#;
        assert_eq!(extract_info_version(prefix, false), Some("2.48.0".into()));
        assert!(!is_pre("2.48.0"));
    }

    #[test]
    fn fast_path_ignores_version_outside_info() {
        // "version" appears in a classifier before "info" — should not match the wrong one.
        let prefix = r#"{"info":{"version":"2.48.0"},"classifiers":["Framework :: Version :: 2.0"]}"#;
        assert_eq!(extract_info_version(prefix, false), Some("2.48.0".into()));
    }

    #[test]
    fn fast_path_returns_none_for_prerelease_without_pre_flag() {
        let prefix = r#"{"info":{"version":"2.0.0rc1"}}"#;
        assert_eq!(extract_info_version(prefix, false), None);
        assert_eq!(extract_info_version(prefix, true), Some("2.0.0rc1".into()));
    }

    #[test]
    fn latest_from_json_filters_yanked_and_empty() {
        let json = serde_json::json!({
            "releases": {
                "1.0": [{"filename": "a.whl", "yanked": false}],
                "2.0": [{"filename": "b.whl", "yanked": true}],
                "3.0": [],
                "1.0rc1": [{"filename": "c.whl", "yanked": false}]
            }
        });
        // Without --pre: 1.0 is the only installable non-pre release.
        assert_eq!(latest_from_json(&json, false).unwrap(), "1.0");
        // With --pre: 1.0rc1 < 1.0, so 1.0 still wins.
        assert_eq!(latest_from_json(&json, true).unwrap(), "1.0");

        // All versions yanked or empty -> error.
        let json = serde_json::json!({
            "releases": {
                "1.0": [{"filename": "a.whl", "yanked": true}],
                "2.0": []
            }
        });
        assert!(latest_from_json(&json, false).is_err());

        // Mixed yanked: at least one non-yanked file -> version is installable.
        let json = serde_json::json!({
            "releases": {
                "1.0": [{"filename": "a.whl", "yanked": true}, {"filename": "b.whl", "yanked": false}],
                "2.0": [{"filename": "c.whl", "yanked": true}]
            }
        });
        assert_eq!(latest_from_json(&json, false).unwrap(), "1.0");
    }

    #[test]
    fn is_pre_detection() {
        assert!(!is_pre("1.0"));
        assert!(!is_pre("1.0.0"));
        assert!(!is_pre("2026.1"));
        assert!(!is_pre("1.0.2f"));
        assert!(!is_pre("2.9.0.post0"));
        assert!(!is_pre("0.96(2010-08-29)"));
        assert!(is_pre("1.0rc1"));
        assert!(is_pre("1.0a1"));
        assert!(is_pre("1.0b2"));
        assert!(is_pre("1.0.dev3"));
        assert!(is_pre("2.0.0b4"));
    }

    #[test]
    fn parses_pip_list_json() {
        let json = r#"[{"name":"pip","version":"24.0"},{"name":"six","version":"1.16.0"}]"#;
        let pkgs = parse_pip_list(json).unwrap();
        assert_eq!(
            pkgs,
            vec![
                ("pip".to_string(), "24.0".to_string()),
                ("six".to_string(), "1.16.0".to_string())
            ]
        );
        assert!(parse_pip_list("[]").unwrap().is_empty());
    }

    #[test]
    fn rejects_bad_pip_json() {
        assert!(parse_pip_list("not json").is_err());
        assert!(parse_pip_list(r#"{"name":"x"}"#).is_err());
    }

    #[test]
    fn glob_matching() {
        assert!(glob_match("six", "six"));
        assert!(glob_match("SIX", "six"));
        assert!(glob_match("s*", "six"));
        assert!(glob_match("s*", "s"));
        assert!(glob_match("*x", "six"));
        assert!(glob_match("s?x", "six"));
        assert!(glob_match("s??", "six"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("py*", "pytest"));
        assert!(glob_match("py*", "py"));
        assert!(!glob_match("s?x", "sixx"));
        assert!(!glob_match("s?x", "sx"));
        assert!(!glob_match("py*", "django"));
        assert!(!glob_match("six", "sixx"));
        assert!(!glob_match("a*b", "axc"));
    }

    #[test]
    fn bump_level_classification() {
        use Bump::*;
        assert_eq!(bump_level("1.0.0", "1.0.1"), Some(Patch));
        assert_eq!(bump_level("1.0", "1.0.1"), Some(Patch));
        assert_eq!(bump_level("1.0.0", "1.1.0"), Some(Minor));
        assert_eq!(bump_level("1.0.0", "1.1"), Some(Minor));
        assert_eq!(bump_level("1.9.9", "2.0.0"), Some(Major));
        assert_eq!(bump_level("1.16.0", "1.17.0"), Some(Minor));
        // pre/post-only changes are finer than patch -> Patch
        assert_eq!(bump_level("1.0", "1.0.post1"), Some(Patch));
        assert_eq!(bump_level("1.0rc1", "1.0"), Some(Patch));
        // not an upgrade
        assert_eq!(bump_level("1.0.0", "1.0.0"), None);
        assert_eq!(bump_level("1.0.1", "1.0.0"), None);
        assert_eq!(bump_level("2.0.0", "1.9.9"), None);
    }

    #[test]
    fn bump_level_threshold_ordering() {
        // Bump ordering: Patch < Minor < Major, so `b <= target` selects the right set.
        use Bump::*;
        let patch = bump_level("1.0.0", "1.0.1").unwrap();
        let minor = bump_level("1.0.0", "1.1.0").unwrap();
        let major = bump_level("1.0.0", "2.0.0").unwrap();
        assert!(patch <= Patch && patch <= Minor && patch <= Major);
        assert!(minor <= Minor && minor <= Major && !(minor <= Patch));
        assert!(major <= Major && !(major <= Minor) && !(major <= Patch));
    }

    #[test]
    #[ignore = "requires network"]
    fn fetches_latest_from_pypi() {
        let agent = ureq::AgentBuilder::new().build();
        let v = latest(&agent, "six", false).unwrap();
        assert!(!is_pre(&v), "latest six should be a stable release: {v}");
        assert!(latest(&agent, "this-package-does-not-exist-xyz", false).is_err());
    }
}
