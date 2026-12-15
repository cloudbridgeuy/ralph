use similar::{ChangeTag, TextDiff};

#[derive(Debug, PartialEq, Eq)]
pub enum Review {
    NoRedKnown,
    Unchanged,
    Diff(Vec<String>),
    Unavailable,
}

pub fn render(reviews: &[Review]) -> Vec<String> {
    let mut blocks = Vec::new();
    for review in reviews {
        match review {
            Review::NoRedKnown => blocks.push("Tests — no red run known".into()),
            Review::Diff(lines) => blocks.push(format!(
                "Test edits after red (worker declared) — warning only\n{}",
                lines.join("\n")
            )),
            _ => {}
        }
    }
    if reviews.contains(&Review::Unavailable) {
        blocks.push("test comparison unavailable".into());
    }
    blocks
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
    TextDiff::from_lines(&old, &new)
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
