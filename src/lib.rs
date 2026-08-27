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

/// Fetch the latest version of `name` from PyPI.
pub fn latest(agent: &ureq::Agent, name: &str, pre: bool) -> Result<String, String> {
    let resp = agent
        .get(&format!("https://pypi.org/pypi/{name}/json"))
        .call()
        .map_err(|e| format!("request failed: {e}"))?;
    let v: Value = resp
        .into_json()
        .map_err(|e| format!("bad json: {e}"))?;
    let releases = v["releases"].as_object().ok_or("no releases field")?;
    let mut best: Option<&str> = None;
    for ver in releases.keys() {
        if !pre && is_pre(ver) {
            continue;
        }
        best = Some(match best {
            None => ver,
            Some(b) => {
                if cmp_version(ver, b) == Ordering::Greater {
                    ver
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
    #[ignore = "requires network"]
    fn fetches_latest_from_pypi() {
        let agent = ureq::AgentBuilder::new().build();
        let v = latest(&agent, "six", false).unwrap();
        assert!(!is_pre(&v), "latest six should be a stable release: {v}");
        assert!(latest(&agent, "this-package-does-not-exist-xyz", false).is_err());
    }
}
