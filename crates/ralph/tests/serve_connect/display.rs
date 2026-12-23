use super::editing::SETTLE;
use super::hold::sigint;
use super::prompt_pane::PANE_READY;
use super::*;

const NAMED: &str = "[chat]\nname = \"BARNAME\"\n";
const XTERM: &str = "xterm-256color";
const HALF: &str = "HALFREPLY-ZK9Q";

fn bars(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .filter(|line| line.contains("BARNAME"))
        .collect()
}

#[test]
fn the_bar_shows_the_session_cost_after_a_turn() {
    let fixture = Fixture::start_with(NAMED);
    let (_child, pty) = fixture.attach_as(XTERM);
    fixture.shows(&pty, "BARNAME");
    sleep(SETTLE);
    let screen = fixture.screen(&pty.output);
    assert!(
        bars(&screen).iter().all(|bar| !bar.contains('$')),
        "{screen}"
    );
    fixture.enter(&pty, "COSTLY", "$0.25");
}

#[test]
fn the_bar_follows_a_thread_switch() {
    let fixture = Fixture::start_with(NAMED);
    let (_child, pty) = fixture.attach_as(XTERM);
    fixture.enter(&pty, "COSTLY", "$0.25");
    fixture.enter(&pty, "/thread open side --new", "thread side is open");
    fixture.enter(&pty, "/thread switch side", "attached to");
    fixture.wait_for("the bar of the thread", |f| {
        let screen = f.screen(&pty.output);
        let bar = bars(&screen).pop()?;
        (bar.contains("thread side") && !bar.contains("$0.25")).then_some(())
    });
    fixture.enter(&pty, "/thread main", "main");
    fixture.wait_for("the bar of main", |f| {
        let screen = f.screen(&pty.output);
        let bar = bars(&screen).pop()?;
        (bar.contains("$0.25") && !bar.contains("thread side")).then_some(())
    });
}

#[test]
fn a_bar_update_keeps_a_half_typed_draft() {
    let fixture = Fixture::start_with(NAMED);
    let (_child, pty) = fixture.attach_as(XTERM);
    fixture.press(&pty, "half-");
    fixture.frame(json!({"type": "send", "target": "attached", "text": "COSTLY"}));
    fixture.shows(&pty, "$0.25");
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.read("turns.log").contains("half-typed"));
}

#[test]
fn an_inbox_report_shows_its_header_and_markdown() {
    let fixture = Fixture::start();
    fixture.report(&fixture.store(), "w1", "see **bold-zq**");
    let (_child, pty) = fixture.attach_as(XTERM);
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "/inbox", REPLY);
    let screen = fixture.screen_from(&pty.output, from);
    assert!(screen.contains("see bold-zq"), "{screen}");
    assert!(screen.contains("│ ● worker w1 · done │"), "{screen}");
}

#[test]
fn a_flag_value_only_from_the_environment_is_accepted() {
    let fixture = Fixture::start();
    let names = ["RALPH_WRAP_WIDTH", "RALPH_CHAT_STORE", "RALPH_CHAT_SKILLS"];
    let (_child, pty) = fixture.attach_with(Pty::open(), &[], &names.map(|name| (name, "60")));
    fixture.enter(&pty, "hello", REPLY);
}

#[test]
fn the_start_recap_prints_once_unless_skipped() {
    let mut fixture = Fixture::start();
    fixture.client(&[("recap-zq", REPLY)]);
    let screen = fixture.client(&[("next", REPLY)]);
    assert_eq!(screen.matches("  you: recap-zq").count(), 1, "{screen}");
    let (_child, pty) = fixture.attach_with(Pty::open(), &["--skip-summary"], &[("TERM", XTERM)]);
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("  you: "), "{screen}");
    assert_eq!(fixture.read("turns.log").lines().count(), 2);
}

fn stop_watching(fixture: &Fixture, client: &Reaped, pty: &Pty) {
    sigint(client);
    fixture.shows(pty, "stopped watching, the turn goes on");
}

#[test]
fn the_bar_polls_do_not_repeat_a_held_chat_ask() {
    let fixture = Fixture::start();
    let ask = fixture.frame(json!({"type": "send", "target": "attached", "text": "ASKTURN"}));
    assert_eq!(ask["type"], "chat_ask", "{ask}");
    let (child, pty) = fixture.attach_as(XTERM);
    fixture.shows(&pty, "Allow?");
    pty.keys().write_all(b"x\r").expect("no answer");
    stop_watching(&fixture, &child, &pty);
    for polled in 1..=3 {
        fixture.report(&fixture.store(), &format!("w{polled}"), "done");
        fixture.shows(&pty, &format!("📬 {polled} unread"));
    }
    let screen = fixture.screen(&pty.output);
    assert_eq!(screen.matches("Permission (@chat").count(), 2, "{screen}");
}

#[test]
fn the_idle_bar_and_a_watched_turn_share_a_connection() {
    let fixture = Fixture::start();
    let (_sender, sending) = fixture.attach_as(XTERM);
    fixture.enter(&sending, "HOLDTURN", "HOLDTURN");
    fixture.wait_for("the turn to start", |f| {
        f.read("turns.log").contains("HOLDTURN").then_some(())
    });
    let (watcher, pty) = fixture.attach_as(XTERM);
    fixture.shows(&pty, "watching main: HOLDTURN");
    stop_watching(&fixture, &watcher, &pty);
    fixture.report(&fixture.store(), "w1", "done");
    fixture.shows(&pty, "📬 1 unread");
    fixture.enter(&pty, "/thread main", "watching main: HOLDTURN");
    fs::write(fixture.root().join("release"), "").expect("release");
    fixture.shows(&pty, REPLY);
    fixture.wait_for("the idle prompt", |_| pty.prompts().then_some(()));
    fixture.report(&fixture.store(), "w2", "done");
    fixture.shows(&pty, "📬 2 unread");
    let screen = fixture.screen(&pty.output);
    assert_eq!(screen.matches(REPLY).count(), 1, "{screen}");
    assert_eq!(fixture.read("turns.log").lines().count(), 1);
}

#[test]
fn a_watching_client_shows_each_report_box_once_before_the_reply() {
    let fixture = Fixture::start();
    fixture.report(&fixture.store(), "w1", "HOLDTURN");
    fixture.report(&fixture.store(), "w2", "second-zq");
    let (_sender, sending) = fixture.attach_as(XTERM);
    fixture.enter(&sending, "/inbox", "worker w2 · done");
    fixture.wait_for("the turn to start", |f| {
        f.read("turns.log").contains("HOLDTURN").then_some(())
    });
    let (_watcher, pty) = fixture.attach_as(XTERM);
    fixture.shows(&pty, "watching main: ");
    fs::write(fixture.root().join("release"), "").expect("release");
    fixture.shows(&pty, REPLY);
    fixture.shows(&sending, REPLY);
    for screen in [&pty, &sending].map(|pty| fixture.screen(&pty.output)) {
        let boxes = ["w1", "w2"].map(|worker| {
            let header = format!("│ ● worker {worker} · done │");
            assert_eq!(screen.matches(&header).count(), 1, "{screen}");
            screen.find(&header)
        });
        assert!(
            boxes[0] < boxes[1] && boxes[1] < screen.find(REPLY),
            "{screen}"
        );
    }
}

impl Pty {
    fn resize(&self, ws_col: u16) {
        let size = libc::winsize {
            ws_row: 40,
            ws_col,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        assert_eq!(rc, 0, "resize failed");
    }
}

#[test]
fn a_pty_child_opens_the_pty_as_its_controlling_terminal() {
    let measure = |cols: Option<u16>| {
        let pty = Pty::open();
        if let Some(cols) = cols {
            pty.resize(cols);
        }
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "stty size </dev/tty"]);
        pty.attach(&mut cmd);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let out = cmd.output().expect("stty size");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(measure(None), "40 160");
    assert_eq!(measure(Some(70)), "40 70");
}

#[test]
fn a_resize_at_the_prompt_redraws_the_last_reply() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach_as(XTERM);
    fixture.enter(&pty, "hello", REPLY);
    fixture.press(&pty, "half-");
    let from = pty.output.lock().expect("output").len();
    pty.resize(70);
    fixture.wait_for("the redraw of the last reply", |f| {
        let screen = f.screen_from(&pty.output, from);
        let redrawn = screen.split_once("re-rendered at 70 cols")?.1;
        redrawn.contains(REPLY).then_some(())
    });
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.read("turns.log").contains("half-typed"));
}

#[test]
fn a_resize_of_an_idle_output_pane_redraws_the_last_reply() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "wrap-zq"]);
    let (_output, output) = fixture.output_pane("wrap-zq");
    fixture.pane_sends(&prompt, "first-out-zq");
    fixture.shows(&output, REPLY);
    let from = output.output.lock().expect("output").len();
    output.resize(70);
    fixture.wait_for("the redraw of the last reply in the output pane", |f| {
        let screen = f.screen_from(&output.output, from);
        let redrawn = screen.split_once("re-rendered at 70 cols")?.1;
        redrawn.contains(REPLY).then_some(())
    });
}

#[test]
fn a_resize_after_a_steer_redraws_the_reply_of_the_idle_thread() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "bend-zq"]);
    let (_output, output) = fixture.output_pane("bend-zq");
    fixture.press(&prompt, "/thread open side-zq --new\r");
    fixture.shows(&prompt, "thread side-zq is open");
    fixture.press(&prompt, "HOLDTURN\r");
    fixture.shows(&output, "you: HOLDTURN");
    fixture.press(&prompt, "/thread switch side-zq\r");
    fixture.shows(&output, "―― side-zq ← main ―");
    let send = json!({"type": "send", "target": {"thread": "side-zq"}, "text": "beside-zq"});
    let done = fixture.frame(send);
    assert_eq!(done["type"], "turn_done", "{done}");
    fixture.shows(&output, REPLY);
    let from = output.output.lock().expect("output").len();
    output.resize(70);
    fixture.wait_for("the redraw of the reply on the idle thread", |f| {
        let screen = f.screen_from(&output.output, from);
        let redrawn = screen.split_once("re-rendered at 70 cols")?.1;
        redrawn.contains(REPLY).then_some(())
    });
    assert!(!fixture.root().join("release").exists());
}

impl Fixture {
    fn raw_shows(&self, pty: &Pty, bytes: &str) {
        self.wait_for(&format!("{bytes:?} on the terminal"), |_| {
            let output = pty.output.lock().expect("output");
            String::from_utf8_lossy(&output)
                .contains(bytes)
                .then_some(())
        });
    }
}

#[test]
fn the_terminal_status_and_title_follow_the_session_until_exit() {
    let mut fixture = Fixture::start_with(NAMED);
    fixture.client(&[("/thread open side --new", "thread side is open")]);
    for signal in [None, Some(libc::SIGTERM), Some(libc::SIGHUP)] {
        let env = [("TERM", XTERM), ("REX_BLOCK", "block:test")];
        let (mut child, pty) = fixture.attach_with(Pty::open(), &[], &env);
        fixture.raw_shows(&pty, "\x1b]2;ralph · BARNAME\x07");
        fixture.raw_shows(&pty, "\x1b]7501;state=idle");
        fixture.enter(&pty, "hello", REPLY);
        fixture.raw_shows(&pty, "\x1b]7501;state=working");
        fixture.raw_shows(&pty, "\x1b]7501;state=done");
        match signal {
            Some(signal) => {
                let pid = libc::pid_t::try_from(child.0.id()).expect("pid");
                assert_eq!(unsafe { libc::kill(pid, signal) }, 0);
            }
            None => {
                fixture.enter(&pty, "/thread switch side", "attached to");
                fixture.raw_shows(&pty, "\x1b]2;ralph · BARNAME · side\x07");
                fixture.press(&pty, "\x04");
            }
        }
        child.0.wait().expect("client");
        fixture.raw_shows(&pty, "\x1b]7501;state=clear");
        fixture.raw_shows(&pty, "\x1b[23;0t");
    }
}

impl Fixture {
    fn rex_pane(&self, args: &[&str], ready: &str) -> (Reaped, Pty) {
        let pty = Pty::open();
        let socket = self.socket.to_string_lossy().into_owned();
        let mut child = command(self.root(), &["chat", "--connect", &socket]);
        child
            .args(args)
            .env("TERM", XTERM)
            .env("REX_BLOCK", "block:test");
        pty.attach(&mut child);
        let child = Reaped(child.spawn().expect("spawn pane"));
        self.shows(&pty, ready);
        (child, pty)
    }

    fn rex_split(&self) -> [(Reaped, Pty); 2] {
        [
            self.rex_pane(&["--prompt", "--pair", "rex-zq"], PANE_READY),
            self.rex_pane(&["--output", "--follow", "rex-zq"], "following rex-zq"),
        ]
    }

    fn rex_states(&self, pty: &Pty) -> Vec<String> {
        let output = pty.output.lock().expect("output");
        String::from_utf8_lossy(&output)
            .split("\x1b]7501;state=")
            .skip(1)
            .filter_map(|report| report.split([':', '\x07']).next())
            .map(str::to_string)
            .collect()
    }

    fn rex_reaches(&self, pty: &Pty, expected: &[&str]) {
        let end = Instant::now() + DEADLINE;
        while self.rex_states(pty) != expected && Instant::now() < end {
            sleep(POLL);
        }
        assert_eq!(self.rex_states(pty), expected);
    }
}

#[test]
fn a_split_prompt_pane_reports_working_then_done() {
    let fixture = Fixture::start();
    let [(_prompt, prompt), (_output, output)] = fixture.rex_split();
    fixture.rex_reaches(&prompt, &["idle"]);
    fixture.press(&prompt, "hello-zq\r");
    fixture.shows(&output, REPLY);
    fixture.rex_reaches(&prompt, &["idle", "working", "done"]);
}

#[test]
fn a_report_during_a_split_turn_shows_working_then_blocked() {
    let fixture = Fixture::start();
    let [(_prompt, prompt), (_output, output)] = fixture.rex_split();
    fixture.rex_reaches(&prompt, &["idle"]);
    fixture.press(&prompt, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    fixture.report(&fixture.store(), "w1", "in-turn-zq");
    fixture.shows(&output, "in-turn-zq");
    fixture.release();
    fixture.shows(&output, REPLY);
    fixture.rex_reaches(&prompt, &["idle", "working", "blocked"]);
}

#[test]
fn an_output_pane_never_reports_to_rex() {
    let fixture = Fixture::start();
    let [(_prompt, prompt), (_output, output)] = fixture.rex_split();
    fixture.press(&prompt, "hello-zq\r");
    fixture.shows(&output, REPLY);
    fixture.turn_ends();
    assert_eq!(fixture.rex_states(&output), Vec::<String>::new());
}

fn status_after_cancel(line: &str, started: &str) -> String {
    let fixture = Fixture::start_with(NAMED);
    if line == "/inbox" {
        fixture.report(&fixture.store(), "w1", "HALFWAY HOLDTURN");
    }
    let env = [("TERM", XTERM), ("REX_BLOCK", "block:test")];
    let (child, pty) = fixture.attach_with(Pty::open(), &[], &env);
    if line == "/inbox" {
        fixture.raw_shows(&pty, "\x1b]7501;state=blocked");
    }
    fixture.enter(&pty, line, started);
    fixture.wait_for("the turn to start", |f| {
        f.read("turns.log").contains("HOLDTURN").then_some(())
    });
    fixture.raw_shows(&pty, "\x1b]7501;state=working");
    let from = pty.output.lock().expect("output").len();
    sigint(&child);
    fixture.wait_for("the terminal status after the cancel", |_| {
        let output = pty.output.lock().expect("output");
        let after = String::from_utf8_lossy(&output[from..]).into_owned();
        let (_, status) = after.split_once("\x1b]7501;state=")?;
        status.get(..4).map(str::to_string)
    })
}

#[test]
fn a_turn_cancelled_before_any_text_shows_the_idle_status() {
    assert_eq!(status_after_cancel("HOLDTURN", "HOLDTURN"), "idle");
}

#[test]
fn a_turn_cancelled_after_some_text_shows_the_idle_status() {
    assert_eq!(status_after_cancel("HALFWAY HOLDTURN", HALF), "idle");
}

#[test]
fn an_inbox_turn_cancelled_after_some_text_shows_the_idle_status() {
    assert_eq!(status_after_cancel("/inbox", HALF), "idle");
}

#[test]
fn a_completed_inbox_turn_shows_done_without_flashing_blocked() {
    let fixture = Fixture::start_with(NAMED);
    fixture.report(&fixture.store(), "w1", "done report");
    let env = [("TERM", XTERM), ("REX_BLOCK", "block:test")];
    let (_child, pty) = fixture.attach_with(Pty::open(), &[], &env);
    fixture.raw_shows(&pty, "\x1b]7501;state=blocked");
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "/inbox", REPLY);
    let status = fixture.wait_for("the terminal status after /inbox", |_| {
        let output = pty.output.lock().expect("output");
        let after = String::from_utf8_lossy(&output[from..]);
        let (_, after_working) = after.split_once("\x1b]7501;state=working")?;
        let (_, status) = after_working.split_once("\x1b]7501;state=")?;
        status.get(..4).map(str::to_string)
    });
    assert_eq!(status, "done");
}

const PNG: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\
    \x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00:~\x9b\
    U\x00\x00\x00\x0aIDATx\xdac`\x00\x00\x00\
    \x02\x00\x01\xe5'\xde\xfc\x00\x00\x00\x00IEND\xae\
    B`\x82";

fn answer_the_graphics_probe(pty: &Pty) {
    let (output, mut keys) = (pty.output.clone(), pty.keys());
    std::thread::spawn(move || {
        let end = Instant::now() + DEADLINE;
        while Instant::now() < end {
            let bytes = output.lock().expect("output").clone();
            if bytes.windows(3).any(|w| w == b"\x1b[c") {
                let _ = keys.write_all(b"\x1b_Gi=31;OK\x1b\\\x1b[?62c");
                return;
            }
            sleep(POLL);
        }
    });
}

#[test]
fn a_reply_shows_a_local_image_inline() {
    let fixture = Fixture::start();
    fs::write(fixture.root().join("pic.png"), PNG).expect("picture");
    let pty = Pty::open();
    answer_the_graphics_probe(&pty);
    let (_child, pty) = fixture.attach_with(pty, &[], &[("TERM", XTERM)]);
    fixture.enter(&pty, "PICTURE", "[image: gone (");
    fixture.raw_shows(&pty, "\x1b_Ga=T");
}

fn launched_system_prompts(fixture: &Fixture) -> Vec<String> {
    let calls = fixture.read("calls.log");
    calls
        .split("--append-system-prompt-file ")
        .skip(1)
        .filter_map(|rest| rest.split_whitespace().next())
        .map(|path| fs::read_to_string(path).expect("system prompt"))
        .collect()
}

#[test]
fn a_served_model_is_told_that_images_draw() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "hello", REPLY);
    let prompts = launched_system_prompts(&fixture);
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    let images = prompts[0].lines().find(|line| line.starts_with("Images: "));
    let images = images.expect("images paragraph");
    assert!(images.contains("it draws inline"), "{images}");
}

#[test]
fn a_served_model_is_told_about_rex_links() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach();
    fixture.enter(&pty, "hello", REPLY);
    let prompts = launched_system_prompts(&fixture);
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    let links = prompts[0].lines().find(|line| line.starts_with("Links: "));
    let links = links.expect("links paragraph");
    assert!(links.contains("this session is in Rex"), "{links}");
    assert!(links.contains("clickable `label ↗`"), "{links}");
}

#[test]
fn a_second_client_does_not_change_the_system_prompt() {
    let fixture = Fixture::start();
    let (_plain, pty) = fixture.attach();
    fixture.enter(&pty, "hello", REPLY);
    let before = launched_system_prompts(&fixture);
    assert_eq!(before.len(), 1, "{before:?}");
    let drawing = Pty::open();
    answer_the_graphics_probe(&drawing);
    let (_drawing, pty) = fixture.attach_with(drawing, &[], &[("TERM", XTERM)]);
    fixture.enter(&pty, "PICTURE", "[image: gone (");
    assert_eq!(launched_system_prompts(&fixture), before);
}

#[test]
fn a_served_subagent_turn_renders_subagent_lines_and_keeps_rerender_clean() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.attach_as(XTERM);
    fixture.enter(&pty, "SUBAGENT", REPLY);
    let screen = fixture.screen(&pty.output);
    assert!(screen.contains("◈ subagent evidence-collector"), "{screen}");
    assert!(
        screen.contains("✓ subagent evidence-collector · done (1 tool)"),
        "{screen}"
    );
    assert!(!screen.contains("NESTED-SECRET-ZK9Q"), "{screen}");
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "/rerender", REPLY);
    let reprinted = fixture.screen_from(&pty.output, from);
    assert!(!reprinted.contains("◈ subagent"), "{reprinted}");
    assert!(!reprinted.contains("NESTED-SECRET-ZK9Q"), "{reprinted}");
}

#[test]
fn connect_live_turn_respects_disabled_spec_ui_and_images_capabilities() {
    let fixture = Fixture::start_with("[chat.capabilities]\nimages = false\nspec_ui = false\n");
    fs::write(fixture.root().join("pic.png"), PNG).expect("picture");
    let stub = fixture.root().join("bin/claude");
    let original = fs::read_to_string(&stub).expect("read stub");
    let patched = original.replace(
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';;",
        r#"*PICTURE*) next='\n\n![shot]('"$D"'/pic.png)\n\n![gone]('"$D"'/gone.png)';; *SPECBADGE*) next='\n\n```spec\n{\"root\":\"c\",\"elements\":{\"c\":{\"type\":\"Card\",\"props\":{\"title\":\"Status\",\"tone\":\"ok\"},\"children\":[]}}}\n```';;"#,
    );
    assert_ne!(patched, original, "stub patch did not match");
    fs::write(&stub, patched).expect("write stub");

    let pty = Pty::open();
    answer_the_graphics_probe(&pty);
    let (_child, pty) = fixture.attach_with(pty, &[], &[("TERM", XTERM)]);
    fixture.enter(&pty, "PICTURE", "gone.png");
    let raw = String::from_utf8_lossy(&pty.output.lock().expect("output")).into_owned();
    assert!(!raw.contains("\x1b_Ga=T"), "{raw:?}");

    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "SPECBADGE", "Status");
    let screen = fixture.screen_from(&pty.output, from);
    assert!(screen.contains("\"elements\""), "{screen}");
}

#[test]
fn connect_rex_tty_with_no_color_keeps_osc8_without_sgr() {
    let fixture = Fixture::start();
    let stub = fixture.root().join("bin/claude");
    let original = fs::read_to_string(&stub).expect("read stub");
    let patched = original.replace(
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';;",
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';; *LINKCODE*) next='\\n\\nSee [docs](https://example.com) now\\n\\n```rust\\nlet x = 1;\\n```';;",
    );
    assert_ne!(patched, original, "stub patch did not match");
    fs::write(&stub, patched).expect("write stub");

    let (_child, pty) = fixture.attach_with(
        Pty::open(),
        &[],
        &[
            ("TERM", XTERM),
            ("NO_COLOR", "1"),
            ("REX_BLOCK", "block:test"),
        ],
    );
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "LINKCODE", "let x = 1;");
    let raw = String::from_utf8_lossy(&pty.output.lock().expect("output")[from..]).into_owned();
    assert!(raw.contains("\x1b]8;id=ralph-"), "{raw:?}");
    assert!(raw.contains(";https://example.com\x1b\\"), "{raw:?}");
    assert!(raw.contains("```rust"), "{raw:?}");
    assert!(!raw.contains("\x1b[38;"), "{raw:?}");
}

#[test]
fn list_all_over_connect_answers_with_a_screen() {
    let fixture = Fixture::start();
    fixture.report(&fixture.store(), "w1", "SENT-ZK9Q");
    fixture.frames(&[inbox("/inbox")]);
    let listed = fixture.frame(typed(None, "/inbox list --all"));
    let text = listed["text"].as_str().unwrap_or_default();
    assert!(text.contains("w1") && text.contains("sent"), "{listed}");
    let peeked = fixture.frame(typed(None, "/inbox peek --all 1"));
    let text = peeked["text"].as_str().unwrap_or_default();
    assert!(text.contains("SENT-ZK9Q"), "{peeked}");
}

#[test]
fn a_mermaid_reply_draws_a_picture_over_connect_and_in_an_output_pane() {
    let fixture = Fixture::start_with("[mermaid]\npicture_timeout_ms = 10000\n");
    let stub = fixture.root().join("bin/claude");
    let original = fs::read_to_string(&stub).expect("read stub");
    let patched = original.replace(
        "*PICTURE*) next='\\n\\n![shot]('\"$D\"'/pic.png)\\n\\n![gone]('\"$D\"'/gone.png)';;",
        r#"*PICTURE*) next='\n\n![shot]('"$D"'/pic.png)\n\n![gone]('"$D"'/gone.png)';; *MERMAID*) next='\n\n```mermaid\nflowchart LR\n  A[Start] --> B[End]\n```\n\nAFTER-MMD-ZQ';;"#,
    );
    assert_ne!(patched, original, "stub patch did not match");
    fs::write(&stub, patched).expect("write stub");

    // 1. Single-pane ralph chat --connect
    let pty = Pty::open();
    answer_the_graphics_probe(&pty);
    let (_child, pty) = fixture.attach_with(pty, &[], &[("TERM", XTERM)]);
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "MERMAID", "AFTER-MMD-ZQ");
    let raw = String::from_utf8_lossy(&pty.output.lock().expect("output")[from..]).into_owned();
    let screen = fixture.screen_from(&pty.output, from);
    assert!(raw.contains("\x1b_Ga=T"), "connect raw: {raw:?}");
    assert!(!screen.contains("── mermaid "), "connect screen: {screen}");

    // 2. Split panes: --prompt + --output
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "mmd-zq"]);
    let output_pty = Pty::open();
    answer_the_graphics_probe(&output_pty);
    let socket = fixture.socket.to_string_lossy().into_owned();
    let mut output_cmd = command(
        fixture.root(),
        &[
            "chat",
            "--connect",
            &socket,
            "--output",
            "--follow",
            "mmd-zq",
        ],
    );
    output_cmd.env("TERM", XTERM);
    output_pty.attach(&mut output_cmd);
    let _output_child = Reaped(output_cmd.spawn().expect("spawn kitty output pane"));
    fixture.shows(&output_pty, "following mmd-zq ――");

    let out_from = output_pty.output.lock().expect("output").len();
    fixture.pane_sends(&prompt, "MERMAID");
    fixture.shows(&output_pty, "AFTER-MMD-ZQ");
    let out_raw = String::from_utf8_lossy(&output_pty.output.lock().expect("output")[out_from..])
        .into_owned();
    let out_screen = fixture.screen_from(&output_pty.output, out_from);
    assert!(out_raw.contains("\x1b_Ga=T"), "output raw: {out_raw:?}");
    assert!(
        !out_screen.contains("── mermaid "),
        "output screen: {out_screen}"
    );
    let prompt_raw = String::from_utf8_lossy(&prompt.output.lock().expect("output")).into_owned();
    assert!(
        !prompt_raw.contains("\x1b_Ga=T"),
        "prompt raw: {prompt_raw:?}"
    );
    assert!(!fixture.screen(&prompt.output).contains("AFTER-MMD-ZQ"));
}
