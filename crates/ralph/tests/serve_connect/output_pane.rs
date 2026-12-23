use super::editing::SETTLE;
use super::*;

const CTRL_C: &str = "\x03";
const CTRL_D: &str = "\x04";

impl Fixture {
    pub(super) fn spawn_output_pane(&self, pair: &str) -> (Reaped, Pty) {
        let pty = Pty::open();
        let socket = self.socket.to_string_lossy().into_owned();
        let mut child = command(
            self.root(),
            &["chat", "--connect", &socket, "--output", "--follow", pair],
        );
        pty.attach(&mut child);
        (Reaped(child.spawn().expect("spawn output pane")), pty)
    }

    pub(super) fn output_pane(&self, pair: &str) -> (Reaped, Pty) {
        let (child, pty) = self.spawn_output_pane(pair);
        self.shows(&pty, &format!("following {pair} ――"));
        (child, pty)
    }

    fn is_working(&self) -> bool {
        let status = json!({"type": "status", "thread": null});
        self.frame(status)["report"]["state"] == "Working"
    }

    fn detaches_without_a_cancel(&self, key: &str) {
        let (_prompt, prompt) = self.pane_holds_a_turn("hold-zq");
        let (mut child, output) = self.output_pane("hold-zq");
        self.shows(&output, "HOLDTURN");
        output
            .keys()
            .write_all(b"typed-in-output-zq\r")
            .expect("type");
        sleep(SETTLE);
        output.keys().write_all(key.as_bytes()).expect("key");
        assert!(child.0.wait().expect("output pane").success());
        sleep(SETTLE);
        assert!(self.is_working(), "{}", self.read("turns.log"));
        assert_eq!(self.turn_count(), 1);
        self.release();
        self.turn_ends();
        self.pane_sends(&prompt, "after-detach-zq");
        let turns = self.read("turns.log");
        assert!(!turns.contains("typed-in-output-zq"), "{turns}");
        assert_eq!(self.turn_count(), 2, "{turns}");
    }
}

#[test]
fn ctrl_c_in_an_output_pane_only_detaches_it_and_the_turn_goes_on() {
    Fixture::start().detaches_without_a_cancel(CTRL_C);
}

#[test]
fn ctrl_d_in_an_output_pane_only_detaches_it_and_the_turn_goes_on() {
    Fixture::start().detaches_without_a_cancel(CTRL_D);
}

#[test]
fn an_output_pane_shows_the_sent_message_the_reply_and_the_tool_calls() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "show-zq"]);
    let (_output, output) = fixture.output_pane("show-zq");
    fixture.pane_sends(&prompt, "first-out-zq");
    fixture.shows(&output, "you: first-out-zq");
    fixture.shows(&output, REPLY);
    fixture.pane_sends(&prompt, "SUBAGENT second-out-zq");
    fixture.shows(&output, "you: SUBAGENT second-out-zq");
    fixture.shows(&output, "Check logs");
    fixture.wait_for("the second reply in the output pane", |f| {
        (f.screen(&output.output).matches(REPLY).count() == 2).then_some(())
    });
    assert!(!fixture.screen(&prompt.output).contains(REPLY));
}

#[test]
fn an_output_pane_that_joins_during_a_turn_shows_that_turn_from_its_start() {
    let fixture = Fixture::start();
    let (_prompt, _pty) = fixture.pane_holds_a_turn("late-zq");
    let (_output, output) = fixture.output_pane("late-zq");
    fixture.shows(&output, "you: HOLDTURN");
    assert!(!fixture.screen(&output.output).contains(REPLY));
    fixture.release();
    fixture.shows(&output, REPLY);
}

#[test]
fn an_output_pane_follows_the_prompt_pane_to_another_thread_and_says_so() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "move-zq"]);
    let (_output, output) = fixture.output_pane("move-zq");
    fixture.press(&prompt, "/thread open side-zq --new\r");
    fixture.shows(&prompt, "thread side-zq is open");
    fixture.press(&prompt, "/thread switch side-zq\r");
    fixture.shows(&output, "―― side-zq ← main ―");
    fixture.press(&prompt, "in-thread-zq\r");
    fixture.shows(&output, "you: in-thread-zq");
    fixture.shows(&output, REPLY);
    fixture.press(&prompt, "/thread main\r");
    fixture.shows(&output, "―― main ← side-zq ―");
    fixture.pane_sends(&prompt, "back-on-main-zq");
    fixture.shows(&output, "you: back-on-main-zq");
    fixture.wait_for("the reply on main in the output pane", |f| {
        (f.screen(&output.output).matches(REPLY).count() == 2).then_some(())
    });
}

#[test]
fn two_output_panes_on_one_pair_id_show_the_same_turns() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "twin-zq"]);
    let (_first, first) = fixture.output_pane("twin-zq");
    let (_second, second) = fixture.output_pane("twin-zq");
    for line in ["one-twin-zq", "two-twin-zq"] {
        fixture.pane_sends(&prompt, line);
        for pane in [&first, &second] {
            fixture.shows(pane, &format!("you: {line}"));
        }
    }
    for pane in [&first, &second] {
        fixture.wait_for("both replies in each output pane", |f| {
            (f.screen(&pane.output).matches(REPLY).count() == 2).then_some(())
        });
    }
}

#[test]
fn an_output_pane_shows_inbox_and_worker_block_notices() {
    let fixture = Fixture::start();
    let (_prompt, _pty) = fixture.prompt_pane(&["--pair", "note-zq"]);
    let (_output, output) = fixture.output_pane("note-zq");
    fixture.report(&fixture.store(), "w1", "REPORT-FOR-OUTPUT-ZQ");
    fixture.shows(&output, "REPORT-FOR-OUTPUT-ZQ");
    fixture.block("w2", "r1");
    fixture.shows(&output, "Permission (w2 · Bash): ls");
}

#[test]
fn an_output_flag_without_a_follow_id_is_refused_by_the_command_line() {
    let fixture = Fixture::start();
    let socket = fixture.socket.to_string_lossy().into_owned();
    let out = command(fixture.root(), &["chat", "--connect", &socket, "--output"])
        .output()
        .expect("run");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--follow"));
}

#[test]
fn an_inbox_report_prints_in_full_in_the_output_pane_not_the_prompt_pane() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "mail-zq"]);
    let (_output, output) = fixture.output_pane("mail-zq");
    let text = "MAIL-ZQ merged the branch and all checks passed";
    fixture.report(&fixture.store(), "w1", text);
    fixture.shows(&output, text);
    sleep(SETTLE);
    assert!(!fixture.screen(&prompt.output).contains("MAIL-ZQ"));
}

#[test]
fn a_report_from_an_inbox_turn_goes_to_the_output_pane_not_the_prompt_pane() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "turn-zq"]);
    let (_output, output) = fixture.output_pane("turn-zq");
    fixture.report(&fixture.store(), "w1", "TURN-ZQ merged and checks passed");
    fixture.shows(&output, "(1 unread)");
    fixture.press(&prompt, "/inbox\r");
    fixture.shows(&output, "│ ● worker w1 · done │");
    fixture.shows(&output, REPLY);
    sleep(SETTLE);
    let screen = fixture.screen(&prompt.output);
    assert!(!screen.contains("TURN-ZQ"), "{screen}");
    assert!(!screen.contains("worker w1"), "{screen}");
}

#[test]
fn a_steer_during_a_turn_leaves_the_turn_running() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "steer-zq"]);
    let (_output, output) = fixture.output_pane("steer-zq");
    fixture.press(&prompt, "/thread open side-zq --new\r");
    fixture.shows(&prompt, "thread side-zq is open");
    fixture.press(&prompt, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    let steer =
        json!({"type": "steer", "pair": "steer-zq", "to": {"to": "thread", "name": "side-zq"}});
    let reply = fixture.frame(steer);
    assert_eq!(reply["type"], "done", "{reply}");
    assert!(fixture.is_working(), "{}", fixture.read("turns.log"));
    assert_eq!(fixture.turn_count(), 1);
    fixture.release();
    fixture.shows(&output, "―― side-zq ← main ―");
}

#[test]
fn a_steer_moves_the_output_pane_mid_turn_and_back_plays_the_rest() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "park-zq"]);
    let (_output, output) = fixture.output_pane("park-zq");
    fixture.press(&prompt, "/thread open aside-zq --new\r");
    fixture.shows(&prompt, "thread aside-zq is open");
    fixture.press(&prompt, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    let steer = |to| fixture.frame(json!({"type": "steer", "pair": "park-zq", "to": to}));
    let aside = steer(json!({"to": "thread", "name": "aside-zq"}));
    assert_eq!(aside["type"], "done", "{aside}");
    fixture.shows(&output, "―― aside-zq ← main ―");
    let main = steer(json!({"to": "main"}));
    assert_eq!(main["type"], "done", "{main}");
    fixture.shows(&output, "―― main ← aside-zq ―");
    fixture.release();
    fixture.shows(&output, REPLY);
}

const WAITING: &str = "Waiting for response...";

#[test]
fn a_steer_to_an_idle_thread_stops_the_spinner_and_the_way_back_starts_it_again() {
    let fixture = Fixture::start();
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "spin-zq"]);
    let (_output, output) = fixture.output_pane("spin-zq");
    fixture.press(&prompt, "/thread open side-zq --new\r");
    fixture.shows(&prompt, "thread side-zq is open");
    let spins_under = |header: &str| {
        fixture.wait_for(&format!("the spinner under {header:?}"), |f| {
            let screen = f.visible(&output.output);
            let (_, below) = screen.rsplit_once(header)?;
            below.contains(WAITING).then_some(())
        });
    };
    fixture.press(&prompt, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    spins_under("you: HOLDTURN");

    fixture.press(&prompt, "/thread switch side-zq\r");
    fixture.shows(&output, "―― side-zq ← main ―");
    let aside = fixture.visible(&output.output);
    assert!(!aside.contains(WAITING), "{aside}");

    fixture.press(&prompt, "/thread main\r");
    fixture.shows(&output, "―― main ← side-zq ―");
    spins_under("―― main ← side-zq ―");
    let back = fixture.visible(&output.output);
    let (before, after) = back
        .split_once("―― main ← side-zq ―")
        .expect("back on main");
    assert!(!before.contains(WAITING), "{back}");
    assert!(after.contains("you: HOLDTURN"), "{back}");

    fixture.release();
    fixture.shows(&output, REPLY);
    fixture.turn_ends();
    fixture.pane_sends(&prompt, "after-spin-zq");
    fixture.shows(&output, "you: after-spin-zq");
    let screen = fixture.screen(&output.output);
    let (held, _) = screen.split_once("you: after-spin-zq").expect("next turn");
    assert_eq!(held.matches(REPLY).count(), 1, "{screen}");
}

fn answer_kitty_probe(pty: &Pty) {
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

fn resize_pty_cols(pty: &Pty, ws_col: u16) {
    let size = libc::winsize {
        ws_row: 24,
        ws_col,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let rc = unsafe { libc::ioctl(pty.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    assert_eq!(rc, 0, "TIOCSWINSZ failed");
}

#[test]
fn a_split_pane_worker_report_diagram_renders_once_for_the_output_pane() {
    // 1. Output pane supports Kitty graphics: worker report renders once as a picture,
    //    not duplicated at the prompt pane's size/fallback.
    let fixture = Fixture::start_with("[mermaid]\npicture_timeout_ms = 10000\n");
    let (_prompt, prompt) = fixture.prompt_pane(&["--pair", "rep-pic-zq"]);
    resize_pty_cols(&prompt, 30);
    let output = Pty::open();
    answer_kitty_probe(&output);
    let socket = fixture.socket.to_string_lossy().into_owned();
    let mut output_cmd = command(
        fixture.root(),
        &[
            "chat",
            "--connect",
            &socket,
            "--output",
            "--follow",
            "rep-pic-zq",
        ],
    );
    output_cmd.env("TERM", "xterm-256color");
    output.attach(&mut output_cmd);
    let _output_child = Reaped(output_cmd.spawn().expect("spawn kitty output pane"));
    fixture.shows(&output, "following rep-pic-zq ――");

    fixture.report(
        &fixture.store(),
        "w1",
        "REPORT-PIC-ZQ\n\n```mermaid\nflowchart LR\n  A[Alpha] --> B[Beta]\n```\n\nAFTER-PIC-ZQ",
    );
    fixture.shows(&output, "(1 unread)");
    let from = output.output.lock().expect("output").len();
    fixture.press(&prompt, "/inbox\r");
    fixture.shows(&output, REPLY);
    sleep(SETTLE);
    let out_raw =
        String::from_utf8_lossy(&output.output.lock().expect("output")[from..]).into_owned();
    let out_screen = fixture.screen_from(&output.output, from);
    assert_eq!(
        out_screen.matches("│ ● worker w1 · done │").count(),
        1,
        "output pane must show report once: {out_screen}"
    );
    assert!(
        out_raw.contains("\x1b_Ga=T"),
        "output pane must draw mermaid picture: {out_raw:?}"
    );
    assert!(
        !out_screen.contains("── mermaid "),
        "prompt-pane text fallback leaked into Kitty output pane: {out_screen}"
    );
    let prompt_screen = fixture.screen(&prompt.output);
    assert!(!prompt_screen.contains("REPORT-PIC-ZQ"), "{prompt_screen}");
    assert!(!prompt_screen.contains("worker w1"), "{prompt_screen}");

    // 2. Output pane without Kitty graphics (160 cols) paired with a narrow 30-col prompt pane:
    //    worker report falls back to a text diagram fitted to the output pane (160 cols),
    //    not refused/re-rendered at the 30-col prompt pane width.
    let fixture2 = Fixture::start();
    let (_prompt2, prompt2) = fixture2.prompt_pane(&["--pair", "rep-txt-zq"]);
    resize_pty_cols(&prompt2, 30);
    let (_output2, output2) = fixture2.output_pane("rep-txt-zq");
    fixture2.report(
        &fixture2.store(),
        "w2",
        "REPORT-TXT-ZQ\n\n```mermaid\nflowchart LR\n  Alpha[First Step] --> Beta[Second Step]\n```\n\nAFTER-TXT-ZQ",
    );
    fixture2.shows(&output2, "(1 unread)");
    let from2 = output2.output.lock().expect("output").len();
    fixture2.press(&prompt2, "/inbox\r");
    fixture2.shows(&output2, REPLY);
    sleep(SETTLE);
    let out2_screen = fixture2.screen_from(&output2.output, from2);
    assert_eq!(
        out2_screen.matches("│ ● worker w2 · done │").count(),
        1,
        "output pane must show text-fallback report once: {out2_screen}"
    );
    assert!(
        out2_screen.contains("── mermaid "),
        "expected framed mermaid text diagram: {out2_screen}"
    );
    assert!(
        out2_screen.contains("First Step") && out2_screen.contains("Second Step"),
        "expected diagram labels: {out2_screen}"
    );
    assert!(
        !out2_screen.contains("flowchart LR"),
        "text diagram should fit 160-col output pane rather than falling back to source: {out2_screen}"
    );
    let prompt2_screen = fixture2.screen(&prompt2.output);
    assert!(
        !prompt2_screen.contains("REPORT-TXT-ZQ"),
        "{prompt2_screen}"
    );
}
