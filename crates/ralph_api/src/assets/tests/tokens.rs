use super::APP_CSS;
use std::collections::{BTreeMap, BTreeSet};

fn without_comments_and_strings(css: &str) -> String {
    let mut chars = css.chars().peekable();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            result.push(' ');
        } else if c == '\'' || c == '"' {
            while let Some(next) = chars.next() {
                if next == '\\' {
                    chars.next();
                } else if next == c {
                    break;
                }
            }
            result.push(' ');
        } else {
            result.push(c);
        }
    }
    result
}

fn references(css: &str) -> BTreeSet<String> {
    css.split("var(")
        .skip(1)
        .filter_map(|part| {
            let name = part
                .trim_start()
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .next()?;
            name.starts_with("--").then(|| name.to_string())
        })
        .collect()
}

fn unread(stylesheet: &str, tokens: &str) -> BTreeSet<String> {
    let mut declarations: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for line in without_comments_and_strings(tokens).lines() {
        let Some((name, value)) = line.trim().split_once(':') else {
            continue;
        };
        if name.starts_with("--") {
            declarations
                .entry(name.into())
                .or_default()
                .extend(references(value));
        }
    }
    let mut live = references(&without_comments_and_strings(stylesheet));
    let mut pending = live.clone();
    while let Some(name) = pending.pop_first() {
        if let Some(dependencies) = declarations.get(&name) {
            for dependency in dependencies {
                if live.insert(dependency.clone()) {
                    pending.insert(dependency.clone());
                }
            }
        }
    }
    let ansi: BTreeSet<_> = (0..16).map(|n| format!("--r-ansi-{n}")).collect();
    declarations
        .keys()
        .filter(|name| !live.contains(*name) && !ansi.contains(*name))
        .cloned()
        .collect()
}

#[test]
fn every_default_token_reaches_a_web_reader_or_is_an_ansi_entry() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../ralph/src/golden/tokens_default.css");
    let tokens = std::fs::read_to_string(path).unwrap();
    let unused = unread(APP_CSS, &tokens);
    assert!(unused.is_empty(), "unread tokens: {unused:?}");
}

#[test]
fn readership_follows_nested_references_across_scopes_and_ignores_comments_and_orphans() {
    let css = r#"
        /* var(--r-commented) */
        a { color: var(--r-live, var(--r-heading1)); content: "var(--r-quoted)"; }
    "#;
    let tokens = "
        --r-live: var(--r-source);
        --r-live: var(--r-other);
        --r-source: var(--r-leaf);
        --r-other: red;
        --r-leaf: red;
        --r-heading1: red;
        --r-heading10: red;
        --r-orphan: var(--r-dead);
        --r-dead: red;
        --r-commented: red;
        --r-quoted: red;
        --outside: red;
        --r-ansi-10: red;
        --r-ansi-16: red;
    ";
    assert_eq!(
        unread(css, tokens),
        [
            "--outside",
            "--r-ansi-16",
            "--r-commented",
            "--r-dead",
            "--r-heading10",
            "--r-orphan",
            "--r-quoted"
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
}
