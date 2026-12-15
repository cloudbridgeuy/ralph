use similar::{ChangeTag, TextDiff};

#[derive(Debug, PartialEq, Eq)]
pub enum Review {
    NoRedKnown,
    Unchanged,
    Diff(Vec<String>),
    Unavailable,
}

fn safe(line: &str) -> String {
    let mut out = String::new();
    let chars: Vec<_> = line.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            if "\\`*<".contains(*ch)
                || (*ch == '>' && i == 0)
                || ("[]".contains(*ch) && (line.contains("](") || line.contains("][")))
                || (*ch == '_'
                    && !(i > 0
                        && i + 1 < chars.len()
                        && chars[i - 1].is_alphanumeric()
                        && chars[i + 1].is_alphanumeric()))
            {
                out.push('\\');
            }
            out.push(*ch);
        }
        if out.chars().count() >= 240 {
            break;
        }
    }
    out.chars().take(240).collect()
}

pub fn render(reviews: &[Review]) -> Vec<String> {
    let mut lines = Vec::new();
    if reviews.contains(&Review::NoRedKnown) {
        lines.push("Tests — no red run known".into());
    }
    let diffs: Vec<_> = reviews
        .iter()
        .filter_map(|r| {
            if let Review::Diff(lines) = r {
                Some(lines)
            } else {
                None
            }
        })
        .flatten()
        .map(|line| safe(line))
        .collect();
    if !diffs.is_empty() {
        lines.push("Test edits after red (worker declared) — warning only".into());
        lines.extend(diffs);
    }
    let unavailable = reviews.contains(&Review::Unavailable);
    if unavailable {
        lines.push("test comparison unavailable".into());
    }
    if lines.len() > 60 {
        let omitted = lines.len() - 59;
        lines.truncate(59);
        if unavailable {
            lines[58] = "test comparison unavailable".into();
        }
        lines.push(format!("{omitted} lines omitted"));
    }
    if lines.is_empty() {
        Vec::new()
    } else {
        vec![lines.join("\n")]
    }
}

pub fn test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let in_tests = path
        .split('/')
        .any(|part| part == "tests" || part == "test");
    path.ends_with(".rs")
        || in_tests
        || name.starts_with("test_")
        || name.contains("_test.")
        || name.contains(".test.")
        || name.contains(".spec.")
}

fn whole_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    !path.ends_with(".rs")
        || path.split('/').any(|p| p == "tests")
        || name == "tests.rs"
        || name.ends_with("_tests.rs")
}

fn test_text(path: &str, text: &str) -> String {
    if whole_file(path) {
        return text.to_string();
    }
    let mut result = String::new();
    let mut cfg = false;
    let mut inside = false;
    for line in text.lines() {
        if inside {
            if line == "}" {
                inside = false;
            } else {
                result.push_str(line);
                result.push('\n');
            }
        } else if line == "#[cfg(test)]" {
            cfg = true;
        } else if cfg
            && (line.starts_with("mod ")
                || line.starts_with("pub mod ")
                || line.starts_with("pub(") && line.contains(" mod "))
            && line.ends_with('{')
        {
            inside = true;
            cfg = false;
        } else if cfg && !line.starts_with("#[") && !line.trim().is_empty() {
            cfg = false;
        }
    }
    result
}

pub fn compare(path: &str, old: &str, new: &str) -> Vec<String> {
    let old = test_text(path, old);
    let new = test_text(path, new);
    diff_text(&old, &new)
}

fn diff_text(old: &str, new: &str) -> Vec<String> {
    TextDiff::from_lines(old, new)
        .iter_all_changes()
        .filter_map(|change| {
            let prefix = match change.tag() {
                ChangeTag::Delete => '-',
                ChangeTag::Insert => '+',
                ChangeTag::Equal => return None,
            };
            Some(format!("{prefix}{}", change.value().trim_end_matches('\n')))
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    Between(crate::snapshot::RedNumber, crate::snapshot::RedNumber),
    ToDone(crate::snapshot::RedNumber),
}

pub fn intervals(reds: &[crate::snapshot::RedNumber]) -> Vec<Interval> {
    let mut result: Vec<_> = reds
        .windows(2)
        .map(|pair| Interval::Between(pair[0], pair[1]))
        .collect();
    if let Some(last) = reds.last() {
        result.push(Interval::ToDone(*last));
    }
    result
}

fn named(text: &str) -> Option<(std::collections::BTreeMap<String, String>, String)> {
    let lines: Vec<_> = text.lines().collect();
    let mut tests = std::collections::BTreeMap::new();
    let mut support = String::new();
    let mut i = 0;
    while i < lines.len() {
        let start = i;
        let mut is_test = false;
        while i < lines.len() && lines[i].trim_start().starts_with("#[") {
            is_test |= lines[i].trim() == "#[test]";
            i += 1;
        }
        if is_test {
            let line = *lines.get(i)?;
            let trimmed = line.trim_start();
            let signature = trimmed
                .strip_prefix("fn ")
                .or_else(|| trimmed.strip_prefix("async fn "))?;
            let end = signature.find('(')?;
            let name = &signature[..end];
            if name.is_empty() || !line.contains('{') {
                return None;
            }
            let indent = line.len() - trimmed.len();
            if !trimmed.ends_with('}') {
                i += 1;
                while i < lines.len() && lines[i] != format!("{}}}", " ".repeat(indent)) {
                    i += 1;
                }
                if i == lines.len() {
                    return None;
                }
            }
            i += 1;
            let body = format!("{}\n", lines[start..i].join("\n"));
            if tests.insert(name.into(), body).is_some() {
                return None;
            }
        } else {
            if i == start {
                i += 1;
            }
            for line in &lines[start..i] {
                if !line.trim().is_empty() {
                    support.push_str(line);
                    support.push('\n');
                }
            }
        }
    }
    Some((tests, support))
}

fn label(interval: Interval, path: &str, name: &str) -> String {
    let step = match interval {
        Interval::Between(a, b) => format!("red {} → red {}", a.0, b.0),
        Interval::ToDone(a) => format!("red {} → done", a.0),
    };
    if name.is_empty() {
        format!("{step} · {path}")
    } else {
        format!("{step} · {path} · {name}")
    }
}

pub fn compare_added(interval: Interval, path: &str, new: &str) -> Vec<String> {
    if path.ends_with(".rs") {
        return compare_interval(interval, path, "", new);
    }
    match interval {
        Interval::Between(..) => Vec::new(),
        Interval::ToDone(_) => vec![format!("{} — no red run known", label(interval, path, ""))],
    }
}

pub fn compare_interval(interval: Interval, path: &str, old: &str, new: &str) -> Vec<String> {
    let old = test_text(path, old);
    let new = test_text(path, new);
    let mut findings = Vec::new();
    if path.ends_with(".rs") {
        if let (Some((before, old_support)), Some((after, new_support))) =
            (named(&old), named(&new))
        {
            for (name, text) in &before {
                let lines = diff_text(text, after.get(name).map_or("", String::as_str));
                if !lines.is_empty() {
                    findings.push(label(interval, path, name));
                    findings.extend(lines);
                }
            }
            if matches!(interval, Interval::ToDone(_)) {
                for name in after.keys().filter(|name| !before.contains_key(*name)) {
                    findings.push(format!(
                        "{} — no red run known",
                        label(interval, path, name)
                    ));
                }
            }
            let lines = diff_text(&old_support, &new_support);
            if !(lines.is_empty()
                || old_support.is_empty() && matches!(interval, Interval::Between(..)))
            {
                findings.push(label(interval, path, "support"));
                findings.extend(lines);
            }
            return findings;
        }
    }
    let lines = diff_text(&old, &new);
    if !lines.is_empty() {
        findings.push(label(interval, path, ""));
        findings.extend(lines);
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::RedNumber as R;
    const A: &str = "#[test]\nfn a() {\n    assert_eq!(1, 1);\n}\n";
    const B: &str = "#[test]\nfn b() {\n    assert!(true);\n}\n";
    const C: &str = "#[test]\nfn c() {\n    assert!(true);\n}\n";
    #[test]
    fn only_last_addition_unknown() {
        let between = compare_interval(
            Interval::Between(R(1), R(2)),
            "tests.rs",
            A,
            &format!("{A}{B}"),
        );
        let done = compare_interval(
            Interval::ToDone(R(2)),
            "tests.rs",
            &format!("{A}{B}"),
            &format!("{A}{B}{C}"),
        );
        assert!(between.is_empty(), "{between:?}");
        assert!(done.join("\n").contains("c — no red run known"), "{done:?}");
        assert!(!done.join("\n").contains("b — no red run known"));
    }
    #[test]
    fn ignore_is_visible() {
        let output = compare_interval(
            Interval::ToDone(R(1)),
            "tests.rs",
            A,
            &format!("#[ignore]\n{A}"),
        );
        let text = output.join("\n");
        assert!(text.contains(" · a"), "{text}");
        assert!(text.contains("+#[ignore]"), "{text}");
    }
    #[test]
    fn cap_counts_omissions() {
        let lines = (0..60).map(|n| format!("line {n}")).collect();
        let section = render(&[Review::Diff(lines)]).join("\n");
        assert_eq!(section.lines().count(), 60);
        assert!(section.ends_with("2 lines omitted"), "{section}");
    }
    #[test]
    fn safe_render_and_unavailable_at_cap() {
        let lines = std::iter::once("bad\u{1b}[31m `x` *x*".to_string())
            .chain((0..70).map(|n| n.to_string()))
            .collect();
        let text = render(&[Review::Diff(lines), Review::Unavailable]).join("\n");
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains("`x`"));
        assert!(text.contains("test comparison unavailable"));
        assert!(text.lines().count() <= 60);
    }
    #[test]
    fn non_rust_paths_and_deleted_tests() {
        let removed = compare_interval(Interval::ToDone(R(1)), "tests.rs", A, "").join("\n");
        assert!(removed.contains(" · a"));
        assert!(removed.contains("-    assert_eq!(1, 1);"));
        let js =
            compare_interval(Interval::ToDone(R(1)), "test/a.spec.js", "a\n", "b\n").join("\n");
        assert!(js.contains("-a") && js.contains("+b"));
    }
    #[test]
    fn new_non_rust_path_only_unknown_after_last_red() {
        let path = "tests/a.spec.js";
        assert!(compare_added(Interval::Between(R(1), R(2)), path, "test('a')\n").is_empty());
        let output = compare_added(Interval::ToDone(R(2)), path, "test('a')\n").join("\n");
        assert!(
            output.contains("tests/a.spec.js — no red run known"),
            "{output}"
        );
    }
    #[test]
    fn one_line_rename_format_and_between_addition() {
        let old = "#[test]\nfn old() { assert!(true); }\n";
        let renamed = "#[test]\nfn new() { assert!(true); }\n";
        let between =
            compare_interval(Interval::Between(R(1), R(2)), "tests.rs", old, renamed).join("\n");
        assert!(between.contains(" · old") && !between.contains(" · new"));
        let done = compare_interval(Interval::ToDone(R(1)), "tests.rs", old, renamed).join("\n");
        assert!(done.contains(" · old") && done.contains(" · new — no red run known"));
        let formatted = "#[test]\nfn old() { assert!( true ); }\n";
        let output =
            compare_interval(Interval::ToDone(R(1)), "tests.rs", old, formatted).join("\n");
        assert!(
            output.contains(" · old") && output.contains("-fn old") && output.contains("+fn old")
        );
    }
    #[test]
    fn interval_order_for_event_sequences() {
        for encoded in 0..81 {
            let mut value = encoded;
            let mut reds = Vec::new();
            for _ in 0..4 {
                match value % 3 {
                    0 => reds.push(R(reds.len() as u64 + 1)),
                    1 => {}
                    _ => break,
                }
                value /= 3;
            }
            let mut expected: Vec<_> = reds
                .windows(2)
                .map(|pair| Interval::Between(pair[0], pair[1]))
                .collect();
            if let Some(last) = reds.last() {
                expected.push(Interval::ToDone(*last));
            }
            assert_eq!(intervals(&reds), expected);
        }
    }
}
