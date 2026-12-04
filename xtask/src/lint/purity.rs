use crate::prelude::*;

pub const CORE_BANNED_CRATES: &[&str] = &["tokio", "reqwest"];

const IMPURE_STD_MODULES: &[&str] = &["env", "fs", "process", "*"];
const PURE_STD_ITEMS: &[&[&str]] = &[&["env", "split_paths"]];

#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub line: usize,
    pub path: String,
}

struct Token<'a> {
    line: usize,
    text: &'a str,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn tokenize(source: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    for (index, mut rest) in source.lines().enumerate() {
        while let Some(first) = rest.chars().next() {
            let length = if is_word(first) {
                rest.find(|c| !is_word(c)).unwrap_or(rest.len())
            } else if rest.starts_with("::") {
                2
            } else {
                first.len_utf8()
            };
            let (text, tail) = rest.split_at(length);
            if !first.is_whitespace() {
                tokens.push(Token {
                    line: index + 1,
                    text,
                });
            }
            rest = tail;
        }
    }
    tokens
}

struct UseTree<'a> {
    tokens: &'a [Token<'a>],
    hits: Vec<Hit>,
}

impl<'a> UseTree<'a> {
    fn text(&self, at: usize) -> &'a str {
        self.tokens.get(at).map_or("", |token| token.text)
    }

    fn visit(&mut self, at: usize, prefix: &[&'a str]) -> usize {
        let text = self.text(at);
        if text == "{" {
            return self.visit_group(at + 1, prefix);
        }
        if text != "*" && !text.starts_with(is_word) {
            self.judge(at, prefix);
            return at;
        }
        let mut path = prefix.to_vec();
        path.push(text);
        if self.text(at + 1) == "::" {
            return self.visit(at + 2, &path);
        }
        self.judge(at, &path);
        if self.text(at + 1) == "as" {
            at + 3
        } else {
            at + 1
        }
    }

    fn visit_group(&mut self, mut at: usize, prefix: &[&'a str]) -> usize {
        while !matches!(self.text(at), "}" | "") {
            let next = self.visit(at, prefix);
            match self.text(next) {
                "," => at = next + 1,
                _ => return next + 1,
            }
        }
        at + 1
    }

    fn judge(&mut self, at: usize, path: &[&str]) {
        let impure = path
            .first()
            .is_some_and(|module| IMPURE_STD_MODULES.contains(module));
        let pure = PURE_STD_ITEMS.iter().any(|item| path.starts_with(item));
        if impure && !pure {
            let line = self.tokens.get(at).map_or(0, |token| token.line);
            self.hits.push(Hit {
                line,
                path: format!("std::{}", path.join("::")),
            });
        }
    }
}

pub fn impure_std_paths(source: &str) -> Vec<Hit> {
    let tokens = tokenize(source);
    let mut tree = UseTree {
        tokens: &tokens,
        hits: Vec::new(),
    };
    for (at, token) in tokens.iter().enumerate() {
        if token.text == "std" && tree.text(at + 1) == "::" {
            tree.visit(at + 2, &[]);
        }
    }
    tree.hits
}

fn core_source_hits(paths: &[&str]) -> std::io::Result<Vec<String>> {
    let mut found = Vec::new();
    for path in paths {
        let source = std::fs::read_to_string(path)?;
        found.extend(
            impure_std_paths(&source)
                .into_iter()
                .map(|hit| format!("{path}:{} {}", hit.line, hit.path)),
        );
    }
    Ok(found)
}

pub async fn run_core_is_pure_check(global: &crate::Global) -> super::error::Result<bool> {
    let deps_pass = super::deps::run_core_deps_check(global).await?;

    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Checking core_is_pure sources..."));
    }

    let output = tokio::process::Command::new("git")
        .args(["ls-files", "crates/core/src/*.rs"])
        .output()
        .await?;
    let listing = String::from_utf8_lossy(&output.stdout);
    let paths: Vec<&str> = listing.lines().collect();

    if !output.status.success() || paths.is_empty() {
        aprintln!("{} core_is_pure: failed to list core sources", p_r("❌"));
        return Ok(false);
    }

    let found = core_source_hits(&paths)?;
    if found.is_empty() {
        if !global.is_silent() {
            aprintln!("{} core_is_pure: no impure std paths", p_g("✅"));
        }
        Ok(deps_pass)
    } else {
        aprintln!("{} core_is_pure: impure std paths:", p_r("❌"));
        for hit in &found {
            aprintln!("  {}", p_r(hit));
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint::deps::banned_in;

    fn paths(source: &str) -> Vec<String> {
        impure_std_paths(source)
            .into_iter()
            .map(|hit| hit.path)
            .collect()
    }

    #[test]
    fn rejects_an_env_read_and_an_fs_import() {
        let source = "use std::fs;\nfn f() {\n    let _ = std::env::var(\"X\");\n}\n";
        assert_eq!(
            impure_std_paths(source),
            vec![
                Hit {
                    line: 1,
                    path: "std::fs".to_string()
                },
                Hit {
                    line: 3,
                    path: "std::env::var".to_string()
                },
            ]
        );
    }

    #[test]
    fn rejects_banned_modules_inside_a_grouped_import() {
        let source = "use std::{\n    io::{self, Read},\n    process,\n    env::{split_paths, var as read},\n    fs::File,\n};\n";
        assert_eq!(
            paths(source),
            ["std::process", "std::env::var", "std::fs::File"]
        );
    }

    #[test]
    fn rejects_the_other_env_items_and_a_std_glob() {
        let source = "use std::env;\nuse std::env::*;\nuse std::*;\nlet a = ::std::env::args();\nlet b = std::env::split_paths_all(p);\n";
        assert_eq!(
            paths(source),
            [
                "std::env",
                "std::env::*",
                "std::*",
                "std::env::args",
                "std::env::split_paths_all"
            ]
        );
    }

    #[test]
    fn allows_split_paths() {
        let source =
            "use std::env::split_paths;\nuse std::{env::split_paths as split, ffi::OsStr};\nfn f() { std::env::split_paths(p); }\n";
        assert!(paths(source).is_empty());
    }

    #[test]
    fn ignores_a_local_name_that_matches_a_module() {
        let source = "use std::path::Path;\nlet process = process_variants(&P);\nsection(&mut out, process, width);\nlet all = [stage, process, cost, env, fs];\n";
        assert!(paths(source).is_empty());
    }

    #[test]
    fn rejects_tokio_and_reqwest_in_the_core_tree() {
        let tree = "ralph_core v0.4.0\n├── tokio v1.0.0\n└── reqwest v0.12.0\n";
        assert_eq!(
            banned_in(tree, CORE_BANNED_CRATES),
            vec!["tokio", "reqwest"]
        );
    }
}
