use super::{section, wrap, Command, DIRECT, TOPIC_NAMES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Talk,
    Work,
    Threads,
    Memory,
    Look,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Talk,
        Group::Work,
        Group::Threads,
        Group::Memory,
        Group::Look,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Talk => "Talk to workers",
            Group::Work => "Run and check work",
            Group::Threads => "Threads",
            Group::Memory => "Memory",
            Group::Look => "Look and settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Command(Command),
    Direct,
}

pub struct Brief {
    pub summary: &'static str,
    pub example: &'static str,
}

const fn brief(summary: &'static str, example: &'static str) -> Brief {
    Brief { summary, example }
}

impl Entry {
    pub fn all() -> impl Iterator<Item = Entry> {
        Command::ALL.into_iter().flat_map(|command| {
            let direct = (command == Command::Nudge).then_some(Entry::Direct);
            std::iter::once(Entry::Command(command)).chain(direct)
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Entry::Command(command) => command.name(),
            Entry::Direct => DIRECT[0].0,
        }
    }

    pub fn group(self) -> Group {
        match self {
            Entry::Direct => Group::Talk,
            Entry::Command(command) => match command {
                Command::Inbox | Command::Hold | Command::Nudge | Command::Answer => Group::Talk,
                Command::Workers
                | Command::Open
                | Command::Watch
                | Command::Schedule
                | Command::SendIt
                | Command::Stage
                | Command::Diff
                | Command::Tour => Group::Work,
                Command::Thread => Group::Threads,
                Command::Read
                | Command::Zoom
                | Command::Recall
                | Command::Search
                | Command::Rules => Group::Memory,
                Command::Help
                | Command::Config
                | Command::View
                | Command::Rerender
                | Command::Web
                | Command::Mute
                | Command::Info => Group::Look,
            },
        }
    }

    pub fn brief(self) -> Brief {
        let Entry::Command(command) = self else {
            return brief("send text to a worker as written", "@w1 rebase first");
        };
        match command {
            Command::Inbox => brief("send unread worker reports to the model", "/inbox list"),
            Command::Hold => brief("wait for a report, then start a turn", "/hold w1"),
            Command::Nudge => brief("ask a worker for one line of progress", "/nudge w1"),
            Command::Answer => brief(
                "answer a worker's permission request",
                "/answer w1 per_1 once",
            ),
            Command::Open => brief("open a worker checkout in your editor", "/open w1"),
            Command::Workers => brief("list workers, one in detail, or costs", "/workers costs"),
            Command::Watch => brief(
                "run a command, report when it ends",
                "/watch start make -- fix",
            ),
            Command::Schedule => brief("list or cancel scheduled tasks", "/schedule cancel 3"),
            Command::SendIt => brief("plan a run, then let it go unattended", "/send-it go"),
            Command::Stage => brief("what needs you and what runs", "/stage add owed tests"),
            Command::Tour => brief("write, find or replay a code tour", "/tour worker w1"),
            Command::Diff => brief("what a chat turn or a worker changed", "/diff last 3"),
            Command::Thread => brief("open, switch, merge or drop threads", "/thread open spike"),
            Command::Read => brief("print chat memory messages", "/read 16-40"),
            Command::Zoom => brief("open one chat memory node", "/zoom 4-7"),
            Command::Recall => brief("find raw messages by regex", "/recall timeout"),
            Command::Search => brief("rank messages by words", "/search GUZ-709"),
            Command::Rules => brief("list the messages tagged rule", "/rules"),
            Command::Web => brief("open the root store view", "/web"),
            Command::Help => brief("this screen, or one topic", "/help keys"),
            Command::Config => brief("the settings this chat resolved", "/config"),
            Command::View => brief("render a markdown file", "/view plan.md"),
            Command::Rerender => brief("print a reply again", "/rerender 2"),
            Command::Mute => brief("silence inbox alerts", "/mute 30m"),
            Command::Info => brief("the prompt pane pair and output pane", "/info"),
        }
    }
}

pub fn overview_text(width: usize) -> String {
    let mut out = String::new();
    for group in Group::ALL {
        let rows = Entry::all()
            .filter(|entry| entry.group() == group)
            .map(|entry| {
                let Brief { summary, example } = entry.brief();
                (
                    entry.name().to_string(),
                    format!("{summary}, e.g. {example}"),
                )
            })
            .collect();
        section(&mut out, group.title(), rows, width);
    }
    out.push('\n');
    for line in wrap(
        "/web: login link; /web --tailscale: add Tailscale; /web --lan: list IPs; /web --lan <IP>: add LAN, plaintext HTTP that exposes token, cookie and store data.",
        width,
    ) {
        out.push_str(&line);
        out.push('\n');
    }
    let topics = format!("Topics: /help <command>, {}", TOPIC_NAMES.join(", "));
    out.push('\n');
    for line in wrap(&topics, width) {
        out.push_str(&line);
        out.push('\n');
    }
    out
}
