use crate::chat_thread_id::{ThreadId, ThreadLabel};
use crate::program_status::{rex_split_argv, RexBlock, RexSplit};
use crate::worker::shell_quote;

#[derive(Debug, Clone, Copy)]
pub struct OpenSpawn<'a> {
    pub name: &'a ThreadId,
    pub label: &'a ThreadLabel,
    pub exe: &'a str,
    pub main: &'a str,
    pub cwd: &'a str,
    pub block: Option<&'a RexBlock>,
    pub config_dir: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenLaunch {
    Rex(Vec<String>),
    Manual(String),
}

pub fn open_launch(spawn: OpenSpawn) -> OpenLaunch {
    let config = spawn
        .config_dir
        .map(|dir| ["env".to_string(), format!("RALPH_CONFIG_DIR={dir}")]);
    let chat = [
        spawn.exe,
        "chat",
        "--thread",
        spawn.name.as_str(),
        "--store",
        spawn.main,
    ]
    .map(str::to_string);
    let command: Vec<String> = config.into_iter().flatten().chain(chat).collect();
    match spawn.block {
        Some(block) => {
            let label = format!("thread {}", spawn.label);
            let split = RexSplit {
                block,
                label: &label,
                cwd: spawn.cwd,
            };
            OpenLaunch::Rex(rex_split_argv(split, command))
        }
        None => {
            let quoted: Vec<String> = command.iter().map(|word| shell_quote(word)).collect();
            OpenLaunch::Manual(format!(
                "not in a Rex block, so /thread open opens nothing; run this in another terminal:\n  {}",
                quoted.join(" ")
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn label(s: &str) -> ThreadLabel {
        ThreadLabel::parse(s).unwrap()
    }

    fn spawn<'a>(
        auth: &'a ThreadId,
        label: &'a ThreadLabel,
        block: Option<&'a RexBlock>,
    ) -> OpenSpawn<'a> {
        OpenSpawn {
            name: auth,
            label,
            exe: "/bin/ralph",
            main: "/s/chat",
            cwd: "/repo",
            block,
            config_dir: None,
        }
    }

    #[test]
    fn open_splits_a_rex_block_running_the_thread_on_the_main_store() {
        let auth = name("auth");
        let shown = label("auth");
        let block = RexBlock::parse("block:1").unwrap();
        let words = |argv: &[&str]| -> Vec<String> { argv.iter().map(|w| w.to_string()).collect() };
        assert_eq!(
            open_launch(spawn(&auth, &shown, Some(&block))),
            OpenLaunch::Rex(words(&[
                "split",
                "-b",
                "block:1",
                "--label",
                "thread auth",
                "-c",
                "/repo",
                "--interactive",
                "--",
                "/bin/ralph",
                "chat",
                "--thread",
                "auth",
                "--store",
                "/s/chat",
            ]))
        );
        let configured = OpenSpawn {
            config_dir: Some("/cfg"),
            ..spawn(&auth, &shown, Some(&block))
        };
        let OpenLaunch::Rex(argv) = open_launch(configured) else {
            panic!("expected rex");
        };
        assert_eq!(
            argv[9..12],
            words(&["env", "RALPH_CONFIG_DIR=/cfg", "/bin/ralph"])
        );
    }

    #[test]
    fn the_rex_pane_is_labelled_with_the_thread_label_and_runs_the_id() {
        let id = name("t4");
        let shown = label("Auth work");
        let block = RexBlock::parse("block:1").unwrap();
        let OpenLaunch::Rex(argv) = open_launch(spawn(&id, &shown, Some(&block))) else {
            panic!("expected rex");
        };
        assert_eq!(
            (argv[4].as_str(), argv[12].as_str()),
            ("thread Auth work", "t4")
        );
    }

    #[test]
    fn open_outside_rex_prints_the_command_to_run() {
        let auth = name("auth");
        let shown = label("auth");
        for block in [None, RexBlock::parse("")] {
            assert_eq!(
                open_launch(spawn(&auth, &shown, block.as_ref())),
                OpenLaunch::Manual(
                    "not in a Rex block, so /thread open opens nothing; run this in another terminal:\n  '/bin/ralph' 'chat' '--thread' 'auth' '--store' '/s/chat'"
                        .to_string()
                )
            );
        }
    }
}
