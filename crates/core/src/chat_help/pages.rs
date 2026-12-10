use super::completion::COMPLETION;
use super::reference::INTRO;
use super::terminal::TERMINAL;
use super::{status_tables, KEY_TABLES};

fn cell(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if matches!(c, '\\' | '|' | '<' | '*' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn header(title: &str, command: &str) -> String {
    format!("# {title}\n\n{INTRO}\n\n`{command}` prints these tables in the chat.\n")
}

fn table<'a>(
    out: &mut String,
    [left, right]: [&str; 2],
    rows: impl Iterator<Item = (&'a str, &'a str)>,
) {
    out.push_str(&format!("\n| {left} | {right} |\n| --- | --- |\n"));
    for (label, text) in rows {
        out.push_str(&format!("| {} | {} |\n", cell(label), cell(text)));
    }
}

pub fn keys_page_text() -> String {
    let mut out = header("Keys", "/help keys");
    for (title, keys) in KEY_TABLES {
        out.push_str(&format!("\n## {title}\n"));
        table(
            &mut out,
            ["Key", "What it does"],
            keys.iter().map(|key| (key.keys, key.effect)),
        );
    }
    out.push_str(COMPLETION);
    out
}

pub fn status_bar_page_text() -> String {
    let mut out = header("Status bar", "/help status");
    for status in status_tables() {
        out.push_str(&format!("\n## {}\n", status.title));
        if let Some(example) = &status.example {
            out.push_str(&format!(
                "\nExample: `{example}`. Shorter forms drop parts.\n"
            ));
        }
        table(
            &mut out,
            status.columns,
            status
                .rows
                .iter()
                .map(|(label, text)| (label.as_str(), text.as_str())),
        );
    }
    out.push_str(TERMINAL);
    out
}
