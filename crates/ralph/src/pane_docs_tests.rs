use clap::CommandFactory;

const CLI_REFERENCE: &str = include_str!("../../../docs/cli-reference.md");
const SERVE_GUIDE: &str = include_str!("../../../docs/guide/ralph-serve.md");
const PANE_HELP_PREFIXES: [&str; 3] = ["With --connect", "With --prompt", "With --output"];

fn pane_flags() -> Vec<String> {
    let cli = crate::cli::Cli::command();
    let chat = cli.find_subcommand("chat").cloned().unwrap_or_default();
    chat.get_arguments()
        .filter(|arg| {
            arg.get_help()
                .map(|help| help.to_string())
                .is_some_and(|help| PANE_HELP_PREFIXES.iter().any(|p| help.starts_with(p)))
        })
        .filter_map(|arg| arg.get_long().map(|long| format!("--{long}")))
        .collect()
}

fn split_panes_section() -> &'static str {
    SERVE_GUIDE
        .split_once("\n## Split panes\n")
        .map(|(_, rest)| rest.split("\n## ").next().unwrap_or(rest))
        .unwrap_or_default()
}

#[test]
fn chat_has_the_four_pane_flags() {
    assert_eq!(pane_flags(), ["--prompt", "--pair", "--output", "--follow"]);
}

#[test]
fn cli_reference_names_every_pane_flag() {
    let missing: Vec<String> = pane_flags()
        .into_iter()
        .filter(|flag| !CLI_REFERENCE.contains(&format!("| `{flag}")))
        .collect();
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn serve_guide_split_panes_section_covers_flags_recipes_and_limits() {
    let section = split_panes_section();
    let facts = [
        "### Rex recipe",
        "rex split",
        "### tmux recipe",
        "tmux split-window",
        "### Pairing",
        "### Lifecycle",
        "answer pending: y/n (? shows the question)",
        "waiting for prompt",
        "left",
    ];
    let missing: Vec<String> = pane_flags()
        .into_iter()
        .chain(facts.into_iter().map(String::from))
        .filter(|fact| !section.contains(fact.as_str()))
        .collect();
    assert_eq!(missing, Vec::<String>::new());
}
