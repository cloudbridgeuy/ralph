use super::{overview_text, Brief, Entry, Group, DIRECT, TOPIC_NAMES};

pub(super) const INTRO: &str =
    "Generated from the `/help` table by `cargo xtask docs`. Edit the table, not this page.";

const SCREEN_WIDTH: usize = 80;

fn screen(out: &mut String) {
    out.push_str(&format!(
        "\n## The /help screen\n\n```text\n{}```\n",
        overview_text(SCREEN_WIDTH)
    ));
}

fn forms(entry: Entry) -> &'static [(&'static str, &'static str)] {
    match entry {
        Entry::Command(command) => command.usage(),
        Entry::Direct => DIRECT,
    }
}

fn group_table(out: &mut String, group: Group) {
    out.push_str(&format!("\n## {}\n\n", group.title()));
    out.push_str("| Command | What it does | Example |\n| --- | --- | --- |\n");
    for entry in Entry::all().filter(|entry| entry.group() == group) {
        let Brief { summary, example } = entry.brief();
        out.push_str(&format!(
            "| `{}` | {summary} | `{example}` |\n",
            entry.name()
        ));
    }
}

fn entry_forms(out: &mut String, entry: Entry) {
    out.push_str(&format!("\n### `{}`\n\n", entry.name()));
    for (form, text) in forms(entry) {
        let text = text.replace("<IP>", "&lt;IP&gt;");
        out.push_str(&format!("- `{form}`: {text}\n"));
    }
}

pub fn reference_text() -> String {
    let mut out = format!("# Slash commands\n\n{INTRO}\n");
    screen(&mut out);
    Group::ALL
        .into_iter()
        .for_each(|group| group_table(&mut out, group));
    out.push_str("\n## Forms\n");
    Entry::all().for_each(|entry| entry_forms(&mut out, entry));
    let topics: Vec<String> = TOPIC_NAMES.iter().map(|name| format!("`{name}`")).collect();
    out.push_str(&format!(
        "\n## Help topics\n\n`/help <command>` or `/help <topic>`, where a topic is {}.\n",
        topics.join(", ")
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::super::Command;
    use super::*;

    const PAGE: &str = include_str!("../../../../docs/slash-commands.md");
    const SUMMARY: &str = include_str!("../../../../docs/SUMMARY.md");

    fn heading(entry: Entry) -> String {
        format!("### `{}`\n", entry.name())
    }

    #[test]
    fn slash_commands_page_shows_the_bare_help_screen() {
        assert!(reference_text().contains(&overview_text(80)));
    }

    #[test]
    fn slash_commands_page_matches_the_help_table() {
        assert_eq!(PAGE, reference_text());
    }

    #[test]
    fn every_command_has_a_heading_in_the_reference() {
        let text = reference_text();
        let missing: Vec<String> = Entry::all()
            .map(heading)
            .filter(|heading| !text.contains(heading))
            .collect();
        assert_eq!(missing, Vec::<String>::new());
    }

    #[test]
    fn reference_groups_follow_group_all_order() {
        let text = reference_text();
        let positions: Vec<Option<usize>> = Group::ALL
            .iter()
            .map(|group| text.find(&format!("## {}\n", group.title())))
            .collect();
        assert!(positions.iter().all(Option::is_some), "{positions:?}");
        assert!(positions.is_sorted(), "{positions:?}");
    }

    #[test]
    fn reference_lists_the_direct_message_entry_after_nudge() {
        let text = reference_text();
        let positions = [
            text.find(&heading(Entry::Command(Command::Nudge))),
            text.find(&heading(Entry::Direct)),
            text.find(&heading(Entry::Command(Command::SendIt))),
        ];
        assert!(positions.iter().all(Option::is_some), "{positions:?}");
        assert!(positions.is_sorted(), "{positions:?}");
    }

    #[test]
    fn reference_names_every_help_topic() {
        let text = reference_text();
        let missing: Vec<&str> = TOPIC_NAMES
            .into_iter()
            .filter(|name| !text.contains(&format!("`{name}`")))
            .collect();
        assert_eq!(missing, Vec::<&str>::new());
    }

    #[test]
    fn summary_links_the_slash_commands_page() {
        assert!(SUMMARY.contains("(slash-commands.md)"));
    }
}
