use super::docs::{find_unindexed_docs, DocHit};
use std::path::{Path, PathBuf};

const DOCS_ROOT: &str = "docs/";
const SUMMARY: &str = "docs/SUMMARY.md";
const TOUR: &str = "docs/tour.md";
const USER_GUIDES: &str = "docs/guide/";
const OFF_BOOK: &[&str] = &["docs/context/", "docs/examples/"];
const CONTRIBUTOR_PAGES: &[&str] = &["docs/contributing/", "docs/development.md"];
const CONTRIBUTOR_TARGETS: &[&str] = &["docs/context/", "docs/contributing/"];
const GENERATED_MARKS: &[&str] = &["<!-- capture: ", "Generated from the `/help` table"];

fn book_pages(tracked: &[String]) -> Vec<String> {
    tracked
        .iter()
        .filter(|path| path.starts_with(DOCS_ROOT) && path.ends_with(".md"))
        .filter(|path| path.as_str() != SUMMARY)
        .filter(|path| !OFF_BOOK.iter().any(|dir| path.starts_with(dir)))
        .cloned()
        .collect()
}

fn is_user_page(page: &str) -> bool {
    !CONTRIBUTOR_PAGES
        .iter()
        .any(|prefix| page.starts_with(prefix))
}

fn backtick_run(text: &str) -> usize {
    text.len() - text.trim_start_matches('`').len()
}

fn closing_run(text: &str, width: usize) -> Option<usize> {
    let mut offset = 0;
    while let Some(start) = text[offset..].find('`') {
        let at = offset + start;
        let run = backtick_run(&text[at..]);
        if run == width {
            return Some(at + run);
        }
        offset = at + run;
    }
    None
}

fn strip_code_spans(line: &str) -> String {
    let mut prose = String::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        prose.push_str(&rest[..start]);
        let width = backtick_run(&rest[start..]);
        let after = &rest[start + width..];
        match closing_run(after, width) {
            Some(end) => rest = &after[end..],
            None => {
                prose.push_str(&rest[start..start + width]);
                rest = after;
            }
        }
    }
    prose.push_str(rest);
    prose
}

fn prose_lines(text: &str) -> Vec<(usize, String)> {
    let mut fenced = false;
    let mut lines = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if !fenced {
            lines.push((index + 1, strip_code_spans(line)));
        }
    }
    lines
}

fn link_targets(text: &str) -> Vec<(usize, String)> {
    prose_lines(text)
        .into_iter()
        .flat_map(|(line, prose)| {
            prose
                .split("](")
                .skip(1)
                .filter_map(|rest| rest.split([')', '#', ' ']).next())
                .filter(|target| !target.is_empty() && !target.contains(':'))
                .map(|target| (line, target.to_string()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn resolve(page: &str, target: &str) -> String {
    let mut parts: Vec<&str> = page.split('/').collect();
    parts.pop();
    for part in target.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            name => parts.push(name),
        }
    }
    parts.join("/")
}

fn find_broken_links(page: &str, text: &str, exists: impl Fn(&str) -> bool) -> Vec<DocHit> {
    link_targets(text)
        .into_iter()
        .map(|(line, target)| (line, resolve(page, &target)))
        .filter(|(_, path)| !exists(path))
        .map(|(line, name)| DocHit { line, name })
        .collect()
}

fn forbidden_targets(page: &str) -> &'static [&'static str] {
    if page == SUMMARY {
        &OFF_BOOK[..1]
    } else {
        CONTRIBUTOR_TARGETS
    }
}

fn find_contributor_links(page: &str, text: &str) -> Vec<DocHit> {
    let forbidden = forbidden_targets(page);
    link_targets(text)
        .into_iter()
        .map(|(line, target)| (line, resolve(page, &target)))
        .filter(|(_, path)| forbidden.iter().any(|dir| path.starts_with(dir)))
        .map(|(line, name)| DocHit { line, name })
        .collect()
}

fn located(page: &str, hits: Vec<DocHit>) -> impl Iterator<Item = String> + '_ {
    hits.into_iter()
        .map(move |hit| format!("{page}:{} {}", hit.line, hit.name))
}

fn summary_entry(page: &str) -> &str {
    page.strip_prefix(DOCS_ROOT).unwrap_or(page)
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn walk(root: &Path, dir: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(root.join(dir))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = format!("{dir}{}", entry.file_name().to_string_lossy());
        if entry.path().is_dir() {
            walk(root, &format!("{name}/"), out);
        } else {
            out.push(name);
        }
    }
}

fn docs_files() -> Vec<String> {
    let mut files = Vec::new();
    walk(&repo_root(), DOCS_ROOT, &mut files);
    files.sort();
    files
}

fn read(path: &str) -> String {
    std::fs::read_to_string(repo_root().join(path)).unwrap_or_default()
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
    fn book_pages_skip_summary_context_and_examples() {
        let tracked = [
            "docs/SUMMARY.md",
            "docs/tour.md",
            "docs/guide/threads.md",
            "docs/context/chat.md",
            "docs/examples/chat.md",
            "docs/examples/wire/calls.jsonl",
            "README.md",
        ]
        .map(String::from);
        assert_eq!(
            book_pages(&tracked),
            ["docs/tour.md", "docs/guide/threads.md"]
        );
    }

    #[test]
    fn links_resolve_against_the_page_and_skip_urls_and_anchors() {
        let text = "[a](../context/a.md#x) [b](b.md) [w](https://x.io/c.md)\n[s](#here) [i](./img/p.png \"t\") `![c](code.md)` ```` ``x`` [d](d.md) ````\n```md\n[f](fenced.md)\n```\n";
        assert_eq!(
            find_broken_links("docs/guide/p.md", text, |path| path == "docs/guide/b.md"),
            [hit(1, "docs/context/a.md"), hit(2, "docs/guide/img/p.png")]
        );
    }

    #[test]
    fn contributor_links_flag_context_and_contributing_targets() {
        let text = "[a](../context/a.md) [b](../contributing/b.md#y)\n[c](c.md)\n";
        assert_eq!(
            find_contributor_links("docs/guide/p.md", text),
            [
                hit(1, "docs/context/a.md"),
                hit(1, "docs/contributing/b.md")
            ]
        );
        assert_eq!(
            find_contributor_links(SUMMARY, "[a](context/a.md) [b](contributing/b.md)\n"),
            [hit(1, "docs/context/a.md")]
        );
    }

    #[test]
    fn summary_links_every_book_page() {
        let summary = read(SUMMARY);
        let pages: Vec<String> = book_pages(&docs_files())
            .iter()
            .map(|page| summary_entry(page).to_string())
            .collect();
        let entries: Vec<&str> = pages.iter().map(String::as_str).collect();
        assert_eq!(
            find_unindexed_docs(&summary, &entries),
            Vec::<String>::new()
        );
    }

    #[test]
    fn book_links_resolve() {
        let root = repo_root();
        let broken: Vec<String> = std::iter::once(SUMMARY.to_string())
            .chain(book_pages(&docs_files()))
            .flat_map(|page| {
                let hits = find_broken_links(&page, &read(&page), |path| root.join(path).exists());
                located(&page, hits).collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(broken, Vec::<String>::new());
    }

    #[test]
    fn user_pages_skip_context() {
        let found: Vec<String> = std::iter::once(SUMMARY.to_string())
            .chain(
                book_pages(&docs_files())
                    .into_iter()
                    .filter(|page| is_user_page(page)),
            )
            .flat_map(|page| {
                let hits = find_contributor_links(&page, &read(&page));
                located(&page, hits).collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(found, Vec::<String>::new());
    }

    #[test]
    fn tour_links_every_user_guide() {
        let tour = read(TOUR);
        let guides: Vec<String> = book_pages(&docs_files())
            .into_iter()
            .filter(|page| page.starts_with(USER_GUIDES))
            .map(|page| page.trim_start_matches(DOCS_ROOT).to_string())
            .collect();
        let entries: Vec<&str> = guides.iter().map(String::as_str).collect();
        assert_eq!(find_unindexed_docs(&tour, &entries), Vec::<String>::new());
    }

    #[test]
    fn docs_page_targets_in_summary() {
        let summary = read(SUMMARY);
        let generated: Vec<String> = book_pages(&docs_files())
            .into_iter()
            .filter(|page| GENERATED_MARKS.iter().any(|mark| read(page).contains(mark)))
            .collect();
        let entries: Vec<&str> = generated.iter().map(|page| summary_entry(page)).collect();
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert_eq!(
            find_unindexed_docs(&summary, &entries),
            Vec::<String>::new()
        );
    }
}
