use super::store_line;
use std::path::Path;

pub(super) const CONFIG_DOC: &str = include_str!("../../../../docs/configuration.md");

fn heading_sections(line: &str) -> Vec<&str> {
    if !line.starts_with("### `[") {
        return Vec::new();
    }
    let mut rest = &line["### ".len()..];
    let mut names = Vec::new();
    while let Some((_, after_open)) = rest.split_once("`[") {
        let Some((name, after_close)) = after_open.split_once("]`") else {
            break;
        };
        if !name.is_empty() {
            names.push(name);
        }
        rest = after_close;
    }
    names
}

pub(super) fn config_sections(doc: &str) -> Vec<(String, String)> {
    let mut sections: Vec<(String, String)> = Vec::new();
    let mut active: Vec<usize> = Vec::new();
    for line in doc.lines() {
        if line.starts_with("## ") || line.starts_with("### ") {
            active.clear();
            for name in heading_sections(line) {
                let idx = match sections
                    .iter()
                    .position(|(existing, _)| existing.eq_ignore_ascii_case(name))
                {
                    Some(idx) => {
                        if !sections[idx].1.is_empty() && !sections[idx].1.ends_with("\n\n") {
                            sections[idx].1.push('\n');
                        }
                        idx
                    }
                    None => {
                        let idx = sections.len();
                        sections.push((name.to_string(), String::new()));
                        idx
                    }
                };
                if !active.contains(&idx) {
                    active.push(idx);
                }
            }
        }
        for &idx in &active {
            sections[idx].1.push_str(line);
            sections[idx].1.push('\n');
        }
    }
    sections
        .into_iter()
        .map(|(name, body)| (name, body.trim_end().to_string()))
        .collect()
}

fn doc_block(doc: &str, title: &str) -> String {
    let heading = format!("## {title}");
    let mut lines = doc.lines().skip_while(|line| *line != heading);
    let first = lines.next().into_iter();
    first
        .chain(lines.take_while(|line| !line.starts_with("## ")))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end()
        .to_string()
}

fn section_list(sections: &[(String, String)]) -> String {
    sections
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn config_topic(topic: Option<&str>) -> Option<Option<&str>> {
    let topic = topic?.trim();
    let (head, rest) = topic.split_once(char::is_whitespace).unwrap_or((topic, ""));
    head.eq_ignore_ascii_case("config")
        .then(|| Some(rest.trim()).filter(|section| !section.is_empty()))
}

pub fn config_help(
    path: &Path,
    store_dir: Option<&Path>,
    section: Option<&str>,
) -> Result<String, String> {
    let sections = config_sections(CONFIG_DOC);
    let Some(section) = section.map(str::trim).filter(|section| !section.is_empty()) else {
        let store_header = store_dir.map_or(String::new(), |dir| format!("{}\n", store_line(dir)));
        let store_file_line = store_dir.map_or(String::new(), |dir| {
            format!(
                "\nStore config file: {} (optional; overrides the global file per key)",
                dir.join("config.toml").display()
            )
        });
        return Ok(format!(
            "{}Config file: {}{}\n\n{}\n\n{}\n\nSections: {}. Ask for one with topic `config <section>`.",
            store_header,
            path.display(),
            store_file_line,
            doc_block(CONFIG_DOC, "Configuration File Location"),
            doc_block(CONFIG_DOC, "Configuration Precedence"),
            section_list(&sections),
        ));
    };
    let wanted = section.trim_start_matches('[').trim_end_matches(']');
    sections
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, body)| body.clone())
        .ok_or_else(|| {
            format!(
                "Unknown config section '{section}'. Sections: {}.",
                section_list(&sections)
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_sections_extracts_compound_headings_and_merges_duplicates() {
        let doc = concat!(
            "## Sections\n",
            "### `[nap]` and `[tag]` - Memory\n",
            "mem body\n",
            "### `[chat.claude]` and `[ask.claude]` - Mode\n",
            "mode body\n",
            "### `[chat.claude]` and `[chat.agy]` - Model\n",
            "model body\n",
        );
        let sections = config_sections(doc);
        let names: Vec<&str> = sections.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            ["nap", "tag", "chat.claude", "ask.claude", "chat.agy"]
        );
        let claude = sections
            .iter()
            .find(|(name, _)| name == "chat.claude")
            .map(|(_, body)| body.as_str())
            .unwrap_or_default();
        assert!(claude.contains("mode body"), "{claude}");
        assert!(claude.contains("model body"), "{claude}");
        let agy = sections
            .iter()
            .find(|(name, _)| name == "chat.agy")
            .map(|(_, body)| body.as_str())
            .unwrap_or_default();
        assert!(agy.contains("model body"), "{agy}");
    }
}
