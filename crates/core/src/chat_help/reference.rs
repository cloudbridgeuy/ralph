pub fn reference_text() -> String {
    String::from("# Slash commands\n")
}

#[cfg(test)]
mod tests {
    use super::super::{Command, Entry, Group, TOPIC_NAMES};
    use super::*;

    const PAGE: &str = include_str!("../../../../docs/slash-commands.md");
    const SUMMARY: &str = include_str!("../../../../docs/SUMMARY.md");

    fn heading(entry: Entry) -> String {
        format!("### `{}`\n", entry.name())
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
