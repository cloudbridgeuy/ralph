use similar::{ChangeTag, TextDiff};

#[derive(Debug, PartialEq, Eq)]
pub enum Review {
    NoRedKnown,
    Unchanged,
    Diff(Vec<String>),
    Unavailable,
}

fn safe(line: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in line.chars().take(limit) {
        if ch.is_control() {
            out.extend(ch.escape_default());
        } else {
            out.push(ch);
        }
    }
    out.chars().take(limit).collect()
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
        .collect();
    if !diffs.is_empty() {
        lines.push("Test edits after red (worker declared) — warning only".into());
        let mut fenced = false;
        for line in diffs {
            let signed = line.starts_with(['+', '-']);
            if signed && !fenced {
                lines.push("```diff".into());
                fenced = true;
            }
            if !signed && fenced {
                lines.push("```".into());
                fenced = false;
            }
            let line = safe(line, if signed { 240 } else { 238 });
            if signed {
                lines.push(line);
            } else {
                lines.push(format!("`{}`", line.replace('`', "ˋ").replace("](", "］(")));
            }
        }
        if fenced {
            lines.push("```".into());
        }
    }
    let unavailable = reviews.contains(&Review::Unavailable);
    if unavailable {
        lines.push("test comparison unavailable".into());
    }
    if lines.len() > 60 {
        let total = lines.len();
        lines.truncate(59 - usize::from(unavailable));
        if lines.last().is_some_and(|line| line == "```diff") {
            lines.pop();
        } else if lines
            .last()
            .is_some_and(|line| line.starts_with(['+', '-']))
        {
            lines.pop();
            if lines.last().is_some_and(|line| line == "```diff") {
                lines.pop();
            } else {
                lines.push("```".into());
            }
        }
        if unavailable {
            lines.push("test comparison unavailable".into());
        }
        let omitted = total - lines.len();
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

pub fn label(interval: Interval, path: &str, name: &str) -> String {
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
    fn hostile_label_is_bounded_and_cannot_inject_markdown() {
        let path = format!("tests/`]({})_evil{}.rs", "target", "x".repeat(250));
        let old = "#[test]\nfn rejects_over_limit() {\n    assert!(false);\n}\n";
        let new = "#[test]\nfn rejects_over_limit() {\n    assert!(true);\n}\n";
        let text = render(&[Review::Diff(compare_interval(
            Interval::ToDone(R(1)),
            &path,
            old,
            new,
        ))])
        .join("\n");
        let label = text.lines().nth(1).unwrap_or_default();
        assert!(label.starts_with('`') && label.ends_with('`'), "{label}");
        assert!(label.chars().count() <= 240, "{label}");
        assert_eq!(label.chars().filter(|c| *c == '`').count(), 2, "{label}");
        assert!(!label.contains("]("), "{label}");
        let plain = render(&[Review::Diff(compare_interval(
            Interval::ToDone(R(1)),
            "tests/limits.rs",
            old,
            new,
        ))])
        .join("\n");
        assert!(
            plain.contains("tests/limits.rs · rejects_over_limit"),
            "{plain}"
        );
        let bracketed = render(&[Review::Diff(compare_interval(
            Interval::ToDone(R(1)),
            "tests/[id].rs",
            old,
            new,
        ))])
        .join("\n");
        assert!(
            bracketed.contains("tests/[id].rs · rejects_over_limit"),
            "{bracketed}"
        );
    }

    #[test]
    fn source_fence_stays_literal_inside_diff() {
        let old = "#[test]\nfn example() {\n    old();\n}\n";
        let new = "#[test]\nfn example() {\n    ```\n    after();\n}\n";
        let diff = compare_interval(Interval::ToDone(R(1)), "tests/example.rs", old, new);
        let text = render(&[Review::Diff(diff)]).join("\n");
        assert!(text.contains("```diff\n"), "{text}");
        assert!(text.contains("+    ```\n+    after();"), "{text}");
        assert_eq!(
            text.lines().filter(|line| *line == "```").count(),
            1,
            "{text}"
        );
        assert!(text.ends_with("```"), "{text}");
        let chunks = crate::chunk::parse_chunks(&text);
        let diffs: Vec<_> = chunks
            .iter()
            .filter(|chunk| matches!(chunk.chunk_type, crate::chunk::ChunkType::Diff))
            .collect();
        assert_eq!(diffs.len(), 1, "{chunks:?}");
        assert!(diffs[0].content.contains("+    ```\n+    after();"));
    }

    #[test]
    fn cap_keeps_unavailable_and_fences_balanced() {
        let lines = std::iter::once("red 1 → done · tests/a.rs · a".into())
            .chain((0..70).map(|n| format!("+{n}")))
            .collect();
        let text = render(&[Review::Diff(lines), Review::Unavailable]).join("\n");
        assert!(text.contains("test comparison unavailable"));
        assert_eq!(
            text.lines().filter(|line| *line == "```diff").count(),
            text.lines().filter(|line| *line == "```").count(),
            "{text}"
        );
        assert!(text.lines().count() <= 60);
    }

    #[test]
    fn cap_drops_opener_at_cutoff() {
        let lines = (0..56)
            .map(|n| format!("label {n}"))
            .chain(std::iter::once("red 1 → done · tests/a.rs · a".into()))
            .chain((0..70).map(|n| format!("+{n}")))
            .collect();
        let text = render(&[Review::Diff(lines)]).join("\n");
        assert_eq!(
            text.lines().filter(|line| *line == "```diff").count(),
            text.lines().filter(|line| *line == "```").count(),
            "{text}"
        );
        assert!(!text.contains("```diff"));
        assert!(text.lines().count() <= 60);
        let one_line = (0..55)
            .map(|n| format!("label {n}"))
            .chain(std::iter::once("red 1 → done · tests/a.rs · a".into()))
            .chain((0..70).map(|n| format!("+{n}")))
            .collect();
        let text = render(&[Review::Diff(one_line)]).join("\n");
        assert!(
            !text.contains("```diff") && !text.lines().any(|line| line == "```"),
            "{text}"
        );
        assert!(text.lines().count() <= 60);
    }

    #[test]
    fn capped_diff_closes_fence_and_counts_every_omission() {
        let lines = std::iter::once("red 1 → done · tests/a.rs · a".into())
            .chain((0..70).map(|n| format!("+{n} {}", "x".repeat(260))))
            .collect();
        let section = render(&[Review::Diff(lines)]).join("\n");
        let rows: Vec<_> = section.lines().collect();
        assert_eq!(rows.len(), 60, "{section}");
        assert!(rows[1].contains("red 1 → done · tests/a.rs · a"));
        assert_eq!(rows[2], "```diff");
        assert_eq!(rows[58], "```");
        assert_eq!(rows[59], "15 lines omitted");
        assert!(rows.iter().all(|line| line.chars().count() <= 240));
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
