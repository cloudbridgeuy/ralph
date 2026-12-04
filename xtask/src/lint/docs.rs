use crate::prelude::*;
use std::collections::HashSet;
use std::path::Path;

const INDEX_PATH: &str = "CLAUDE.md";
const CONTEXT_DOCS: &str = "docs/context/*.md";
// Not linked from CLAUDE.md yet; a later docs batch moves or links it.
const UNINDEXED_ALLOWED: &[&str] = &["docs/context/worker-leftovers.md"];
const SOURCES: &[&str] = &["crates", "xtask", ":(exclude)xtask/src/lint/docs.rs"];
const PATH_ROOTS: &[&str] = &["crates/", "xtask/", "docs/"];
const EXTERNAL_NAMES: &[&str] = &[
    "CODEX_HOME",
    "CURSOR_PROJECT_DIR",
    "CURSOR_TRANSCRIPT_PATH",
    "CURSOR_VERSION",
    "O_APPEND",
    "SO_REUSEADDR",
    "screen_width",
];

#[derive(Debug, PartialEq, Eq)]
pub struct DocHit {
    pub line: usize,
    pub name: String,
}

pub fn find_unindexed_docs(index: &str, docs: &[&str]) -> Vec<String> {
    let linked: HashSet<&str> = index
        .split("](")
        .skip(1)
        .filter_map(|rest| rest.split([')', '#']).next())
        .map(|target| target.trim_start_matches("./"))
        .collect();
    docs.iter()
        .filter(|doc| !linked.contains(*doc))
        .map(|doc| doc.to_string())
        .collect()
}

fn code_spans(text: &str) -> Vec<(usize, &str)> {
    let mut fenced = false;
    let mut spans = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced && line.matches('`').count() % 2 == 0 {
            spans.extend(
                line.split('`')
                    .skip(1)
                    .step_by(2)
                    .map(|span| (index + 1, span)),
            );
        }
    }
    spans
}

fn repo_path(span: &str) -> Option<&str> {
    let is_pattern = |c: char| c.is_whitespace() || matches!(c, '*' | '<' | '{' | '\u{2026}');
    if !PATH_ROOTS.iter().any(|root| span.starts_with(root)) || span.contains(is_pattern) {
        return None;
    }
    span.split([':', '#']).next()
}

pub fn find_missing_paths(text: &str, exists: impl Fn(&str) -> bool) -> Vec<DocHit> {
    code_spans(text)
        .into_iter()
        .filter_map(|(line, span)| repo_path(span).map(|path| (line, path)))
        .filter(|(_, path)| !exists(path))
        .map(|(line, path)| DocHit {
            line,
            name: path.to_string(),
        })
        .collect()
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn symbol_name(span: &str) -> Option<&str> {
    let call = span.strip_suffix("()");
    let name = call.unwrap_or(span);
    let letter: fn(&u8) -> bool = if call.is_some() {
        u8::is_ascii_lowercase
    } else {
        u8::is_ascii_uppercase
    };
    let cased = name
        .bytes()
        .all(|b| letter(&b) || b.is_ascii_digit() || b == b'_');
    let starts_well = name.bytes().next().is_some_and(|b| letter(&b) || b == b'_');
    let long_enough = call.is_some() || (name.len() >= 3 && name.contains('_'));
    (cased && starts_well && long_enough).then_some(name)
}

fn fenced_definitions(text: &str) -> HashSet<&str> {
    let mut fenced = false;
    let mut defined = HashSet::new();
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            let words: Vec<&str> = line
                .split(|c| !is_word(c))
                .filter(|word| !word.is_empty())
                .collect();
            defined.extend(
                words
                    .windows(2)
                    .filter(|pair| matches!(pair[0], "fn" | "const" | "static"))
                    .map(|pair| pair[1]),
            );
        }
    }
    defined
}

pub fn find_missing_symbols(text: &str, known: &HashSet<&str>) -> Vec<DocHit> {
    let defined = fenced_definitions(text);
    code_spans(text)
        .into_iter()
        .filter_map(|(line, span)| symbol_name(span).map(|name| (line, name)))
        .filter(|(_, name)| !known.contains(name) && !defined.contains(name))
        .filter(|(_, name)| !EXTERNAL_NAMES.contains(name))
        .map(|(line, name)| DocHit {
            line,
            name: name.to_string(),
        })
        .collect()
}

async fn tracked_files(patterns: &[&str]) -> std::io::Result<Vec<String>> {
    let output = tokio::process::Command::new("git")
        .arg("ls-files")
        .args(patterns)
        .output()
        .await?;
    let files: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    if !output.status.success() || files.is_empty() {
        return Err(std::io::Error::other(format!(
            "git ls-files listed nothing for {patterns:?}"
        )));
    }
    Ok(files)
}

fn report(global: &crate::Global, rule: &str, found: &[String]) -> bool {
    if found.is_empty() {
        if !global.is_silent() {
            aprintln!("{} {rule}: passed", p_g("✅"));
        }
        return true;
    }
    aprintln!("{} {rule}:", p_r("❌"));
    for hit in found {
        aprintln!("  {}", p_r(hit));
    }
    false
}

fn located(path: &str, hits: Vec<DocHit>) -> impl Iterator<Item = String> + '_ {
    hits.into_iter()
        .map(move |hit| format!("{path}:{} {}", hit.line, hit.name))
}

pub async fn run_doc_checks(global: &crate::Global) -> super::error::Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Checking agent docs..."));
    }

    let context = tracked_files(&[CONTEXT_DOCS]).await?;
    let index = std::fs::read_to_string(INDEX_PATH)?;
    let context_paths: Vec<&str> = context.iter().map(String::as_str).collect();
    let mut unindexed = find_unindexed_docs(&index, &context_paths);
    unindexed.retain(|doc| !UNINDEXED_ALLOWED.contains(&doc.as_str()));

    let mut sources = Vec::new();
    for path in tracked_files(SOURCES).await? {
        match std::fs::read_to_string(path) {
            Ok(source) => sources.push(source),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {}
            Err(error) => return Err(error.into()),
        }
    }
    let known: HashSet<&str> = sources
        .iter()
        .flat_map(|source| source.split(|c| !is_word(c)))
        .collect();

    let mut missing_paths = Vec::new();
    let mut missing_symbols = Vec::new();
    for path in std::iter::once(INDEX_PATH).chain(context_paths) {
        let text = std::fs::read_to_string(path)?;
        let paths = find_missing_paths(&text, |target| Path::new(target).exists());
        missing_paths.extend(located(path, paths));
        missing_symbols.extend(located(path, find_missing_symbols(&text, &known)));
    }

    let results = [
        report(global, "doc_index_complete", &unindexed),
        report(global, "docs_paths_exist", &missing_paths),
        report(global, "docs_symbols_exist", &missing_symbols),
    ];
    Ok(results.iter().all(|passed| *passed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(line: usize, name: &str) -> DocHit {
        DocHit {
            line,
            name: name.to_string(),
        }
    }

    #[test]
    fn doc_index_flags_the_unlinked_worker_leftovers_doc() {
        let index =
            "- [Threads](docs/context/threads.md)\nsee `docs/context/worker-leftovers.md`\n";
        let docs = [
            "docs/context/threads.md",
            "docs/context/worker-leftovers.md",
        ];
        assert_eq!(
            find_unindexed_docs(index, &docs),
            ["docs/context/worker-leftovers.md"]
        );
    }

    #[test]
    fn doc_index_accepts_dot_slash_anchor_and_inline_links() {
        let index = "[a](./docs/context/a.md) and ([b](docs/context/b.md#part)), [c](./docs/context/c.md#x) [o](docs/cli-reference.md)\n";
        let docs = [
            "docs/context/a.md",
            "docs/context/b.md",
            "docs/context/c.md",
            "docs/context/d.md",
        ];
        assert_eq!(find_unindexed_docs(index, &docs), ["docs/context/d.md"]);
    }

    #[test]
    fn paths_flags_a_missing_path_with_its_line() {
        let text = "intro\nsee `crates/a/gone.rs:12` and `docs/here.md#part`, `xtask/gone/`\n";
        assert_eq!(
            find_missing_paths(text, |path| path == "docs/here.md"),
            [hit(2, "crates/a/gone.rs"), hit(2, "xtask/gone/")]
        );
    }

    #[test]
    fn paths_strips_line_ranges_before_the_lookup() {
        let text = "`crates/a.rs:3-9` `crates/a.rs:3:7` `crates/a.rs`\n";
        assert!(find_missing_paths(text, |path| path == "crates/a.rs").is_empty());
    }

    #[test]
    fn paths_ignores_globs_placeholders_commands_fences_and_other_roots() {
        let text = "`crates/*/src` `docs/<name>.md` `crates/{a,b}.rs` `docs/a/….md`\n`cargo run crates/x` `src/lib.rs` crates/plain.rs\n```text\n`crates/fenced.rs`\n```\nodd ` tick `crates/x.rs`\n";
        assert!(find_missing_paths(text, |_| false).is_empty());
    }

    #[test]
    fn symbols_flags_an_unknown_fn_and_const() {
        let text = "intro\n`gone_fn()` and `GONE_CONST`, `kept_fn()`, `KEPT_CONST`\n";
        let known = HashSet::from(["kept_fn", "KEPT_CONST"]);
        assert_eq!(
            find_missing_symbols(text, &known),
            [hit(2, "gone_fn"), hit(2, "GONE_CONST")]
        );
    }

    #[test]
    fn symbols_ignores_spans_that_are_not_a_bare_fn_or_const() {
        let text = "`gone_fn` `Type::gone()` `a.gone()` `gone_fn(x)` `GoneType` `OK` `A_` `$GONE_VAR` `GONE-ID` `GONE_*` `()`\n```rust\nlet a = `GONE_FENCED`;\n```\n";
        assert!(find_missing_symbols(text, &HashSet::new()).is_empty());
    }

    #[test]
    fn symbols_ignores_external_names_and_words_without_an_underscore() {
        let text = "`O_APPEND` `CODEX_HOME` `screen_width()` `NULL` `EMFILE`\n";
        assert!(find_missing_symbols(text, &HashSet::new()).is_empty());
    }

    #[test]
    fn symbols_accepts_names_the_same_doc_defines_in_a_code_block() {
        let text = "```rust\npub async fn sample_fetch() {}\nconst SAMPLE_CAP: u8 = 1;\nsample_call();\n```\n`sample_fetch()` `SAMPLE_CAP` `sample_call()`\n";
        assert_eq!(
            find_missing_symbols(text, &HashSet::new()),
            [hit(6, "sample_call")]
        );
    }
}
