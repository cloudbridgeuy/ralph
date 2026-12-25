use super::editing::SETTLE;
use super::*;

#[path = "prompt_pane/merge.rs"]
mod merge;
#[path = "prompt_pane/tour.rs"]
mod tour;

const CTRL_C: &str = "\x03";
const CTRL_D: &str = "\x04";
const CTRL_G: &str = "\x07";
const ALT_ENTER: &str = "\x1b\r";
const UP: &str = "\x1b[A";
const DOWN: &str = "\x1b[B";
const LEFT: &str = "\x1b[D";
const ESC: &str = "\x1b";
const CTRL_T: &str = "\x14";
const CTRL_U: &str = "\x15";
const CTRL_Z: &str = "\x1a";
pub(super) const PANE_READY: &str = "Enter send";
const NO_OUTPUT_PANE: &str = "no output pane";

impl Fixture {
    pub(super) fn spawn_prompt_pane(&self, args: &[&str]) -> (Reaped, Pty) {
        let pty = Pty::open();
        let socket = self.socket.to_string_lossy().into_owned();
        let mut child = command(self.root(), &["chat", "--connect", &socket, "--prompt"]);
        child.args(args);
        pty.attach(&mut child);
        (Reaped(child.spawn().expect("spawn prompt pane")), pty)
    }

    pub(super) fn prompt_pane(&self, args: &[&str]) -> (Reaped, Pty) {
        let (child, pty) = self.spawn_prompt_pane(args);
        self.wait_for("the prompt pane", |f| {
            let screen = f.screen(&pty.output);
            (screen.contains(PANE_READY) || screen.contains(NO_OUTPUT_PANE)).then_some(())
        });
        (child, pty)
    }

    pub(super) fn turn_starts(&self, text: &str) {
        self.wait_for(&format!("the turn {text:?}"), |f| {
            f.read("turns.log").contains(text).then_some(())
        });
    }

    pub(super) fn turn_ends(&self) {
        let status = json!({"type": "status", "thread": null});
        self.wait_for("the turn to end", |f| {
            (f.frame(status.clone())["report"]["state"] != "Working").then_some(())
        });
    }

    pub(super) fn pane_sends(&self, pty: &Pty, line: &str) {
        self.press(pty, &format!("{line}\r"));
        self.turn_starts(line);
        self.turn_ends();
    }

    pub(super) fn last_status_line(&self, pty: &Pty) -> String {
        let screen = self.visible(&pty.output);
        screen.lines().next().unwrap_or_default().to_string()
    }
}

fn followed_id(screen: &str) -> String {
    let from = screen
        .find("following ")
        .map_or(0, |at| at + "following ".len());
    screen[from..]
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || *c == '-')
        .collect()
}

#[test]
fn a_prompt_pane_never_prints_the_transcript() {
    let mut fixture = Fixture::start();
    fixture.client(&[("earlier-zq", REPLY)]);
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&pty, "first-zq");
    fixture.pane_sends(&pty, "SUBAGENT second-zq");
    fixture.pane_sends(&pty, "THINKTURN third-zq");
    fixture.press(&pty, "");
    fixture.shows(&pty, PANE_READY);
    let screen = fixture.screen(&pty.output);
    for transcript in [
        REPLY,
        "NESTED-SECRET-ZK9Q",
        "PRIVATE-THOUGHT-J7Q",
        "Check logs",
        "earlier-zq",
    ] {
        assert!(!screen.contains(transcript), "{transcript}: {screen}");
    }
    assert!(screen.contains(PANE_READY), "{screen}");
}

#[test]
fn a_prompt_pane_without_a_pair_flag_shows_a_generated_two_word_id() {
    let fixture = Fixture::start();
    let (_child, _pty) = fixture.prompt_pane(&[]);
    let (_output, output) = fixture.spawn_output_alone();
    fixture.shows(&output, "following ");
    let id = followed_id(&fixture.screen(&output.output));
    let words: Vec<&str> = id.split('-').collect();
    assert_eq!(words.len(), 2, "{id}");
    assert!(words.iter().all(|word| word.len() >= 3), "{id}");
}

#[test]
fn a_prompt_pane_shows_the_pair_id_it_was_given() {
    let fixture = Fixture::start();
    let (_child, _pty) = fixture.prompt_pane(&["--pair", "desk-zq"]);
    let (_output, _shown) = fixture.output_pane("desk-zq");
}

#[test]
fn a_prompt_pane_sends_turns_commands_and_drafts() {
    let fixture = Fixture::start_with("[chat]\neditor = [\"edit-draft\"]\n");
    fixture.script("edit-draft", "printf EDITED-BY-STUB >> \"$1\"");
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&pty, "plain-zq");
    fixture.press(&pty, &format!("line-one-zq{ALT_ENTER}line-two-zq\r"));
    fixture.turn_starts("line-one-zq\\nline-two-zq");
    fixture.turn_ends();
    fixture.press(&pty, &format!("draft-zq {CTRL_G}"));
    fixture.shows(&pty, "EDITED-BY-STUB");
    fixture.press(&pty, "\r");
    fixture.turn_starts("EDITED-BY-STUB");
    fixture.turn_ends();
    fixture.press(&pty, &format!("{UP}{UP}\r"));
    fixture.wait_for("the recalled line to be sent again", |f| {
        (f.read("turns.log").matches("line-one-zq").count() == 2).then_some(())
    });
    fixture.turn_ends();
    fixture.press(&pty, "/thread open side-zq --new\r");
    fixture.shows(&pty, "thread side-zq is open");
}

#[test]
fn vi_shows_insert_and_normal_modes() {
    let fixture = Fixture::start_with("[chat]\nedit_mode = \"vi\"\n");
    let (_child, pty) = fixture.prompt_pane(&[]);
    let screen = fixture.visible(&pty.output);
    assert!(screen.contains("INSERT"), "{screen}");
    fixture.press(&pty, ESC);
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert!(screen.contains("NORMAL"), "{screen}");
}

#[test]
fn vi_motion_edits_and_submits() {
    let fixture = Fixture::start_with("[chat]\nedit_mode = \"vi\"\n");
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, "XQUACK-zq");
    fixture.shows_after_the_status_line(&pty, "XQUACK-zq");
    fixture.press(&pty, ESC);
    fixture.press(&pty, "0x");
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert!(
        screen.contains("QUACK-zq") && !screen.contains("XQUACK-zq"),
        "{screen}"
    );
    fixture.press(&pty, "\r");
    fixture.turn_starts("QUACK-zq");
    let turns = fixture.read("turns.log");
    assert!(!turns.contains("XQUACK-zq"), "{turns}");
}

#[test]
fn vi_double_escape_preserves_draft_and_visual_is_off() {
    let fixture = Fixture::start_with("[chat]\nedit_mode = \"vi\"\n");
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, "draft-zq");
    fixture.shows_after_the_status_line(&pty, "draft-zq");
    fixture.press(&pty, ESC);
    fixture.press(&pty, ESC);
    fixture.press(&pty, "v");
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert!(
        screen.contains("draft-zq") && screen.contains("NORMAL"),
        "{screen}"
    );
    assert!(!screen.contains("VISUAL"), "{screen}");
}

#[test]
fn vi_ctrl_u_clears_in_insert_and_normal() {
    let fixture = Fixture::start_with("[chat]\nedit_mode = \"vi\"\n");
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, &format!("insert-old-zq{CTRL_U}insert-new-zq"));
    fixture.shows_after_the_status_line(&pty, "insert-new-zq");
    let screen = fixture.visible(&pty.output);
    assert!(!screen.contains("insert-old-zq"), "{screen}");
    fixture.press(&pty, ESC);
    fixture.press(&pty, CTRL_U);
    fixture.press(&pty, "inormal-new-zq");
    fixture.shows_after_the_status_line(&pty, "normal-new-zq");
    let screen = fixture.visible(&pty.output);
    assert!(!screen.contains("insert-new-zq"), "{screen}");
}

#[test]
fn emacs_ctrl_z_undoes_an_edit() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, "undo-zq");
    fixture.shows_after_the_status_line(&pty, "undo-zq");
    fixture.press(&pty, "\x7f");
    fixture.press(&pty, CTRL_Z);
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert!(screen.contains("undo-zq"), "{screen}");
}

#[test]
fn emacs_ctrl_u_cuts_prefix_and_preserves_suffix() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, &format!("prefix-suffix-zq{}{CTRL_U}", LEFT.repeat(9)));
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert_eq!(
        screen.lines().nth(1).map(str::trim_end),
        Some("suffix-zq"),
        "{screen}"
    );
}

#[test]
fn up_moves_before_recall() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&pty, "older-up-zq");
    fixture.press(&pty, &format!("aaaa{ALT_ENTER}bbbb{UP}up-marker-zq\r"));
    fixture.turn_starts("up-marker-zq");
    let turns = fixture.read("turns.log");
    assert!(turns.contains("aaaaup-marker-zq\\nbbbb"), "{turns}");
}

#[test]
fn down_moves_before_restore() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&pty, "older-down-zq");
    fixture.press(
        &pty,
        &format!(
            "aaaa{ALT_ENTER}bbbb{}{DOWN}down-marker-zq\r",
            LEFT.repeat(5)
        ),
    );
    fixture.turn_starts("down-marker-zq");
    let turns = fixture.read("turns.log");
    assert!(turns.contains("aaaa\\nbbbbdown-marker-zq"), "{turns}");
}

#[test]
fn history_restores_a_blank_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&pty, "blank-history-zq");
    fixture.press(&pty, &format!("{UP}{DOWN}blank-restored-zq"));
    fixture.shows_after_the_status_line(&pty, "blank-restored-zq");
    let screen = fixture.visible(&pty.output);
    assert_eq!(
        screen.lines().nth(1).map(str::trim_end),
        Some("blank-restored-zq"),
        "{screen}"
    );
}

#[test]
fn history_edges_keep_and_restore_the_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, &format!("{UP}{DOWN}blank-guard-zq\r"));
    fixture.turn_starts("blank-guard-zq");
    fixture.turn_ends();
    fixture.pane_sends(&pty, "newest-guard-zq");
    fixture.press(&pty, &format!("held-zq{UP}{UP}{UP}"));
    fixture.shows_after_the_status_line(&pty, "blank-guard-zq");
    fixture.press(&pty, DOWN);
    fixture.shows_after_the_status_line(&pty, "newest-guard-zq");
    fixture.press(&pty, &format!("{DOWN}{DOWN}\r"));
    fixture.turn_starts("held-zq");
}

#[test]
fn ctrl_c_in_a_prompt_pane_cancels_the_turn_or_clears_the_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    sleep(SETTLE);
    pty.keys().write_all(CTRL_C.as_bytes()).expect("ctrl-c");
    fixture.turn_ends();
    fixture.press(&pty, &format!("junk-zq{CTRL_C}"));
    fixture.pane_sends(&pty, "clean-zq");
    assert!(!fixture.read("turns.log").contains("junk-zq"));
}

#[test]
fn ctrl_d_in_a_prompt_pane_detaches_and_serve_stays_up() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.prompt_pane(&[]);
    fixture.press(&pty, CTRL_D);
    assert!(child.0.wait().expect("client").success());
    let status = json!({"type": "status", "thread": null});
    assert_eq!(fixture.frame(status)["type"], "status");
    let (_child, again) = fixture.prompt_pane(&[]);
    fixture.pane_sends(&again, "after-detach-zq");
}

#[test]
fn a_second_prompt_pane_on_a_pair_id_in_use_is_refused_by_name() {
    let fixture = Fixture::start();
    let (_first, first) = fixture.prompt_pane(&["--pair", "taken-zq"]);
    let (mut second, pty) = fixture.spawn_prompt_pane(&["--pair", "taken-zq"]);
    let status = second.0.wait().expect("second pane");
    let screen = fixture.screen(&pty.output);
    assert!(!status.success(), "{screen}");
    assert!(
        screen.contains("pair taken-zq is already in use"),
        "{screen}"
    );
    fixture.pane_sends(&first, "still-here-zq");
}

#[test]
fn a_prompt_pane_frees_its_pair_id_when_it_detaches() {
    let fixture = Fixture::start();
    let (mut first, pty) = fixture.prompt_pane(&["--pair", "reuse-zq"]);
    fixture.press(&pty, CTRL_D);
    assert!(first.0.wait().expect("client").success());
    let (_second, again) = fixture.prompt_pane(&["--pair", "reuse-zq"]);
    fixture.pane_sends(&again, "reused-zq");
}

fn reader_contains(screen: &str, text: &str) -> bool {
    let rows: Vec<&str> = screen.lines().collect();
    rows.get(1..rows.len().saturating_sub(1))
        .is_some_and(|body| body.iter().any(|row| row.contains(text)))
}

#[test]
fn info_in_a_prompt_pane_names_the_pair_and_whether_an_output_pane_follows() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "info-zq"]);
    fixture.press(&pty, "/info\r");
    let screen = fixture.wait_for("info in the reader", |f| {
        let screen = f.visible(&pty.output);
        reader_contains(&screen, "output pane attached: no").then_some(screen)
    });
    for line in ["pair: info-zq", "--output --follow info-zq", "thread: main"] {
        assert!(screen.contains(line), "{line}: {screen}");
    }
    fixture.press(&pty, ESC);
    fixture.wait_for("info to close", |f| {
        (!f.visible(&pty.output).contains("pair: info-zq")).then_some(())
    });
    let (_output, _shown) = fixture.output_pane("info-zq");
    fixture.wait_for("info to see the output pane", |f| {
        f.press(&pty, "/info\r");
        let screen = f.visible(&pty.output);
        reader_contains(&screen, "output pane attached: yes (1)").then_some(())
    });
    assert_eq!(fixture.read("turns.log"), "");
}

#[test]
fn a_toast_says_when_no_output_pane_follows_and_when_the_last_one_leaves() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "toast-zq"]);
    fixture.shows(&pty, "no output pane · /info for the command");
    let (mut output, _shown) = fixture.output_pane("toast-zq");
    fixture.wait_for("the pane to see the output pane", |f| {
        f.press(&pty, "/info\r");
        let screen = f.visible(&pty.output);
        reader_contains(&screen, "output pane attached: yes (1)").then_some(())
    });
    output.0.kill().expect("kill output pane");
    fixture.shows(&pty, "output pane left · /info for the command");
    assert_eq!(fixture.read("turns.log"), "");
}

fn raw(pty: &Pty) -> String {
    let bytes = pty
        .output
        .lock()
        .map(|bytes| bytes.clone())
        .unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn a_multi_line_paste_lands_in_the_draft_above_the_footer_and_sends_no_turn() {
    let fixture = Fixture::start();
    let (mut child, pty) = fixture.prompt_pane(&["--pair", "paste-zq"]);
    fixture.shows(&pty, PANE_READY);
    assert!(raw(&pty).contains("\x1b[?2004h"), "bracketed paste is off");
    let lines: Vec<String> = (1..=12).map(|n| format!("paste-line-{n:02}")).collect();
    fixture.press(&pty, &format!("\x1b[200~{}\x1b[201~", lines.join("\r")));
    fixture.shows(&pty, "paste-line-12");
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    let rows: Vec<&str> = screen.lines().collect();
    let row = |text: &str| rows.iter().rposition(|row| row.contains(text));
    let footer = row(PANE_READY).unwrap_or_default();
    assert_eq!(row("paste-line-01"), Some(1), "{screen}");
    assert_eq!(row("paste-line-12"), Some(12), "{screen}");
    assert_eq!(footer, rows.len() - 1, "{screen}");
    assert_eq!(rows.len(), 40, "{screen}");
    assert!(
        !rows[footer..].iter().any(|row| row.contains("paste-line")),
        "{screen}"
    );
    assert_eq!(fixture.read("turns.log"), "");
    fixture.press(&pty, CTRL_C);
    fixture.press(&pty, CTRL_D);
    assert!(child.0.wait().expect("prompt pane").success());
    let output = raw(&pty);
    let on = output.rfind("\x1b[?2004h").unwrap_or_default();
    assert!(
        output[on..].contains("\x1b[?2004l"),
        "bracketed paste left on"
    );
}

#[test]
fn tab_completes_info_in_a_prompt_pane() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "tab-info-zq"]);
    fixture.press(&pty, "/inf\t\r");
    fixture.shows(&pty, "pair: tab-info-zq");
}

#[test]
fn a_command_result_and_a_question_still_show_in_the_prompt_pane() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&[]);
    pty.keys()
        .write_all(b"/thread open ask-zq --new\r")
        .expect("open");
    fixture.wait_for("the result in the suffix", |f| {
        let screen = f.visible(&pty.output);
        screen
            .lines()
            .last()
            .is_some_and(|row| row.contains("thread ask-zq is open"))
            .then_some(())
    });
    pty.keys()
        .write_all(b"/thread drop ask-zq\r")
        .expect("drop");
    fixture.wait_for("the question in the reader", |f| {
        let screen = f.visible(&pty.output);
        reader_contains(&screen, "[y/n]").then_some(())
    });
    pty.keys().write_all(ESC.as_bytes()).expect("close");
    fixture.wait_for("the reader to close", |f| {
        (!reader_contains(&f.visible(&pty.output), "[y/n]")).then_some(())
    });
    pty.keys().write_all(CTRL_T.as_bytes()).expect("notices");
    fixture.wait_for("the question to reopen", |f| {
        let screen = f.visible(&pty.output);
        (reader_contains(&screen, "[y/n]") && screen.contains("y/n + Enter · ?")).then_some(())
    });
    pty.keys().write_all(b"n\r").expect("answer");
    fixture.wait_for("the cancellation in the suffix", |f| {
        let screen = f.visible(&pty.output);
        screen
            .lines()
            .last()
            .is_some_and(|row| row.contains("cancelled, nothing sent"))
            .then_some(())
    });
}

const TURN_RUNNING: &str = "turn running";

impl Fixture {
    pub(super) fn pane_holds_a_turn(&self, pair: &str) -> (Reaped, Pty) {
        let (child, pty) = self.prompt_pane(&["--pair", pair]);
        assert!(!self.screen(&pty.output).contains(TURN_RUNNING));
        self.press(&pty, "HOLDTURN\r");
        self.turn_starts("HOLDTURN");
        self.wait_for("the status line to show the running turn", |f| {
            let line = f.last_status_line(&pty);
            line.contains(TURN_RUNNING).then_some(())
        });
        (child, pty)
    }

    fn queued_screen(&self, pty: &Pty) -> String {
        self.wait_for("the queued count in the status row", |f| {
            let screen = f.visible(&pty.output);
            let status = screen.lines().next().unwrap_or_default();
            (status.contains("QUEUED 1") || status.contains("Q1")).then_some(screen)
        })
    }

    fn shows_after_the_status_line(&self, pty: &Pty, text: &str) {
        self.wait_for(&format!("{text:?} at the prompt"), |f| {
            let screen = f.visible(&pty.output);
            let below = screen.split_once('\n').map_or("", |(_, below)| below);
            below.contains(text).then_some(())
        });
    }
}

#[test]
fn a_watched_turn_shows_work_then_idle() {
    let fixture = Fixture::start();
    let (_first, first) = fixture.prompt_pane(&["--pair", "first-zq"]);
    fixture.press(&first, "HOLDTURN\r");
    fixture.turn_starts("HOLDTURN");
    let (_second, second) = fixture.spawn_prompt_pane(&["--pair", "second-zq"]);
    let screen = fixture.wait_for("the watched turn notice", |f| {
        let screen = f.visible(&second.output);
        screen.contains("watching main: HOLDTURN").then_some(screen)
    });
    let line = screen.lines().next().unwrap_or_default();
    assert!(line.contains("WORK"), "{line}");
    fixture.release();
    fixture.turn_ends();
    fixture.wait_for("the watched turn to become idle", |f| {
        f.last_status_line(&second).contains("IDLE").then_some(())
    });
}

#[test]
fn a_prompt_pane_keeps_its_status_line_and_prompt_while_a_turn_runs() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.pane_holds_a_turn("busy-zq");
    fixture.press(&pty, "typed-zq");
    fixture.shows_after_the_status_line(&pty, "typed-zq");
    assert_eq!(fixture.turn_count(), 1);
    fixture.release();
    fixture.turn_ends();
    fixture.wait_for("the status line to drop the running turn", |f| {
        let line = f.last_status_line(&pty);
        (line.contains("IDLE") && !line.contains(TURN_RUNNING)).then_some(())
    });
    fixture.press(&pty, "\r");
    fixture.turn_starts("typed-zq");
    fixture.turn_ends();
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains(REPLY), "{screen}");
    assert!(!screen.contains("The turn ended"), "{screen}");
}

#[test]
fn a_queued_line_adds_no_row_below_the_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.pane_holds_a_turn("queue-row-zq");
    fixture.press(&pty, "queued-row-zq\r");
    let screen = fixture.queued_screen(&pty);
    let rows: Vec<&str> = screen.lines().collect();
    assert!(
        !rows[1..].iter().any(|row| row.contains("queued 1")),
        "{screen}"
    );
    assert!(
        rows[1..rows.len() - 1]
            .iter()
            .all(|row| row.trim().is_empty()),
        "{screen}"
    );
    fixture.release();
    fixture.turn_starts("queued-row-zq");
    fixture.turn_ends();
}

#[test]
fn a_line_sent_in_a_prompt_pane_during_a_turn_goes_after_that_turn() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.pane_holds_a_turn("queue-zq");
    fixture.press(&pty, "queued-zq\r");
    fixture.queued_screen(&pty);
    assert_eq!(fixture.turn_count(), 1);
    assert!(!fixture.read("turns.log").contains("queued-zq"));
    fixture.release();
    fixture.turn_starts("queued-zq");
    fixture.turn_ends();
    let turns = fixture.read("turns.log");
    assert_eq!(turns.matches("queued-zq").count(), 1, "{turns}");
    assert_eq!(fixture.turn_count(), 2, "{turns}");
    assert!(!fixture.screen(&pty.output).contains(REPLY));
}

#[test]
fn escape_keeps_the_permission_hint_without_an_output_pane() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.spawn_prompt_pane(&["--pair", "hint-zq"]);
    fixture.shows(&pty, "no output pane · /info for the command");
    pty.keys().write_all(b"ASKTURN\r").expect("turn");
    fixture.turn_starts("ASKTURN");
    fixture.wait_for("the permission question in the reader", |f| {
        let screen = f.visible(&pty.output);
        (reader_contains(&screen, "Allow? [y]es once") && screen.contains("y/n/a + Enter · ?"))
            .then_some(())
    });
    pty.keys().write_all(ESC.as_bytes()).expect("close");
    let screen = fixture.wait_for("the reader to close", |f| {
        let screen = f.visible(&pty.output);
        (!reader_contains(&screen, "Allow? [y]es once")).then_some(screen)
    });
    assert!(
        screen
            .lines()
            .last()
            .is_some_and(|line| line.contains("y/n/a + Enter · ?")),
        "{screen}"
    );
    pty.keys().write_all(b"?").expect("reopen");
    fixture.wait_for("permission ready", |f| {
        let screen = f.visible(&pty.output);
        (reader_contains(&screen, "Allow? [y]es once") && screen.contains("y/n/a + Enter · ?"))
            .then_some(())
    });
    pty.keys().write_all(b"n\r").expect("answer");
    fixture.wait_for("the answer to reach the turn", |f| {
        f.read("received.log").contains("deny").then_some(())
    });
}

#[test]
fn mid_word_then_review_preserves_text() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "mid-word-zq"]);
    pty.keys().write_all(b"HOLDTURN ASKTURN\r").expect("turn");
    fixture.turn_starts("HOLDTURN ASKTURN");
    pty.keys().write_all(b"ma").expect("draft");
    fixture.wait_for("the first part of the draft", |f| {
        f.visible(&pty.output)
            .lines()
            .nth(1)
            .is_some_and(|row| row.contains("ma"))
            .then_some(())
    });
    fixture.release();
    let question = fixture.wait_for("the permission question", |f| {
        let screen = f.visible(&pty.output);
        screen.contains("Allow? [y]es once").then_some(screen)
    });
    assert!(question.contains("[a]lways"), "{question}");
    assert!(!question.contains('!'), "{question}");
    pty.keys().write_all(b"ybe\r!").expect("finish draft");
    let screen = fixture.wait_for("the marker or a response", |f| {
        let screen = f.visible(&pty.output);
        (screen.contains('!') || !f.read("received.log").is_empty()).then_some(screen)
    });
    assert!(screen.contains("maybe!"), "{screen}");
    assert_eq!(fixture.read("received.log"), "");
    pty.keys().write_all(b"\x7f").expect("remove marker");
    fixture.wait_for("the draft and review hint", |f| {
        let screen = f.visible(&pty.output);
        (screen.contains("maybe") && screen.contains("F2 review · ?")).then_some(())
    });
    pty.keys().write_all(b"\x1bOQ").expect("review");
    fixture.wait_for("review ready", |f| {
        f.visible(&pty.output)
            .contains("review: y/n/a + Enter")
            .then_some(())
    });
    pty.keys().write_all(b"y\r").expect("allow");
    fixture.wait_for("the permission response", |f| {
        f.read("received.log").contains("\"allow\"").then_some(())
    });
    fixture.turn_ends();
    let received = fixture.read("received.log");
    assert_eq!(received.lines().count(), 1, "{received}");
    assert_eq!(received.matches("\"allow\"").count(), 1, "{received}");
    fixture.wait_for("the preserved draft", |f| {
        f.visible(&pty.output).contains("maybe").then_some(())
    });
}

#[test]
fn a_question_in_a_prompt_pane_during_a_turn_shows_at_once_with_no_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "ask-zq"]);
    fixture.press(&pty, "ASKTURN\r");
    fixture.turn_starts("ASKTURN");
    fixture.shows(&pty, "Allow? [y]es once");
    assert!(!fixture
        .screen(&pty.output)
        .contains("A question is waiting"));
}

#[test]
fn a_prompt_pane_on_a_terminal_draws_in_the_alternate_screen() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "alt-zq"]);
    let raw = pty.output.lock().map(|bytes| bytes.clone());
    let raw = String::from_utf8_lossy(&raw.unwrap_or_default()).into_owned();
    assert!(raw.contains("\x1b[?1049h"), "{raw:?}");
}

#[test]
fn a_pane_without_a_terminal_keeps_the_inline_prompt() {
    let fixture = Fixture::start();
    let socket = fixture.socket.to_string_lossy().into_owned();
    let pty = Pty::open();
    let mut cmd = command(
        fixture.root(),
        &[
            "chat",
            "--connect",
            &socket,
            "--prompt",
            "--pair",
            "pipe-zq",
        ],
    );
    pty.attach(&mut cmd);
    let child = cmd
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn piped pane");
    fixture.press(&pty, "piped-zq\r");
    fixture.turn_starts("piped-zq");
    fixture.turn_ends();
    fixture.press(&pty, "\x04");
    let out = child.wait_with_output().expect("pane output");
    let shown = String::from_utf8_lossy(&out.stdout);
    assert!(!shown.contains("\x1b[?1049h"), "{shown:?}");
}

#[test]
fn a_stage_command_typed_mid_turn_runs_after_the_turn_ends_not_refused() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.pane_holds_a_turn("stage-zq");
    fixture.press(&pty, "/stage add owed pay-zq\r");
    fixture.queued_screen(&pty);
    fixture.release();
    fixture.turn_ends();
    fixture.wait_for("the stage item", |f| {
        walk(&f.store())
            .contains("/stage add owed pay-zq")
            .then_some(())
    });
}

impl Fixture {
    fn prompt_stays_clear_after(&self, pair: &str, line: &str, shown: &str) {
        let (_child, pty) = self.prompt_pane(&["--pair", pair]);
        self.press(&pty, &format!("{line}\r"));
        let screen = self.wait_for(&format!("{shown:?} outside the draft"), |f| {
            let screen = f.visible(&pty.output);
            let rows: Vec<&str> = screen.lines().collect();
            let outside = rows
                .iter()
                .enumerate()
                .any(|(at, row)| at != 1 && row.contains(shown));
            outside.then_some(screen)
        });
        let rows: Vec<&str> = screen.lines().collect();
        assert!(
            rows.get(39).is_some_and(|row| row.contains(shown)),
            "{screen}"
        );
        assert!(rows[1].trim().is_empty(), "{screen}");
        self.press(&pty, CTRL_T);
        self.wait_for("the result in the reader", |f| {
            let screen = f.visible(&pty.output);
            reader_contains(&screen, shown).then_some(())
        });
    }
}

#[test]
fn a_web_reply_in_a_prompt_pane_stays_out_of_the_draft() {
    Fixture::start().prompt_stays_clear_after("web-zq", "/web stop", "Web stopped.");
}

#[test]
fn a_cell_result_shows_in_the_reader_not_the_draft() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "cell-zq"]);
    fixture.press(&pty, "!false\r");
    fixture.turn_starts("false");
    fixture.turn_ends();
    fixture.press(&pty, "reader-draft-zq");
    fixture.shows_after_the_status_line(&pty, "reader-draft-zq");
    fixture.press(&pty, CTRL_T);
    sleep(SETTLE);
    let screen = fixture.visible(&pty.output);
    assert!(!screen.contains("reader-draft-zq"), "{screen}");
    let rows: Vec<&str> = screen.lines().collect();
    assert!(
        rows[1..rows.len() - 1]
            .iter()
            .any(|row| row.contains("exit 1")),
        "{screen}"
    );
    fixture.press(&pty, ESC);
    let screen = fixture.wait_for("the draft to return", |f| {
        let screen = f.visible(&pty.output);
        screen
            .lines()
            .nth(1)
            .is_some_and(|row| row.contains("reader-draft-zq"))
            .then_some(screen)
    });
    let rows: Vec<&str> = screen.lines().collect();
    assert!(
        !rows[1..rows.len() - 1]
            .iter()
            .any(|row| row.contains("exit 1")),
        "{screen}"
    );
}

#[test]
fn info_opens_the_reader_when_no_output_pane_follows() {
    let fixture = Fixture::start();
    let (_child, pty) = fixture.prompt_pane(&["--pair", "info-reader-zq"]);
    fixture.press(&pty, "/info\r");
    let screen = fixture.wait_for("the pair information", |f| {
        let screen = f.visible(&pty.output);
        screen.contains("pair: info-reader-zq").then_some(screen)
    });
    assert!(
        screen
            .lines()
            .nth(1)
            .is_some_and(|row| row.contains("pair: info-reader-zq")),
        "{screen}"
    );
    fixture.press(&pty, ESC);
    fixture.wait_for("info to close", |f| {
        let screen = f.visible(&pty.output);
        (!screen.contains("pair: info-reader-zq")).then_some(())
    });
}

#[path = "pane_usable.rs"]
mod pane_usable;

impl Fixture {
    fn steers_mid_turn(&self, pair: &str, line: &str) -> (Reaped, Pty) {
        let (child, pane) = self.prompt_pane(&["--pair", pair]);
        self.press(&pane, "/thread open side-zq --new\r");
        self.shows(&pane, "thread side-zq is open");
        self.press(&pane, "HOLDTURN\r");
        self.turn_starts("HOLDTURN");
        self.wait_for("the status line to show the running turn", |f| {
            f.last_status_line(&pane)
                .contains(TURN_RUNNING)
                .then_some(())
        });
        self.press(&pane, &format!("{line}\r"));
        (child, pane)
    }

    fn turn_pids(&self) -> Vec<String> {
        self.read("turn.pids").lines().map(str::to_string).collect()
    }
}

#[test]
fn a_steered_thread_is_the_attached_thread_after_the_turn() {
    let fixture = Fixture::start();
    let (_child, pane) = fixture.steers_mid_turn("steer-a-zq", "/thread switch side-zq");
    fixture.shows(&pane, "steered to side-zq");
    fixture.release();
    fixture.turn_ends();
    fixture.pane_sends(&pane, "after-zq");
    let pids = fixture.turn_pids();
    assert_eq!(pids.len(), 2, "{pids:?}");
    assert_ne!(pids[0], pids[1], "{}", fixture.read("calls.log"));
}

#[test]
fn a_refused_steer_shows_in_the_suffix_and_keeps_the_thread() {
    let fixture = Fixture::start();
    let (_child, pane) = fixture.steers_mid_turn("steer-r-zq", "/thread switch ghost-zq");
    fixture.shows(&pane, "steer refused");
    fixture.release();
    fixture.turn_ends();
    fixture.pane_sends(&pane, "after-zq");
    let pids = fixture.turn_pids();
    assert_eq!(pids.len(), 2, "{pids:?}");
    assert_eq!(pids[0], pids[1]);
}

#[test]
fn surf_during_a_turn_steers_back() {
    let fixture = Fixture::start();
    let (_child, pane) = fixture.steers_mid_turn("surf-b-zq", "/thread switch side-zq");
    fixture.shows(&pane, "steered to side-zq");
    fixture.press(&pane, "/thread surf\r");
    fixture.shows(&pane, "steered to main");
    fixture.release();
    fixture.turn_ends();
    fixture.wait_for("the status line to drop the running turn", |f| {
        let line = f.last_status_line(&pane);
        (line.contains("IDLE") && !line.contains(TURN_RUNNING)).then_some(())
    });
    fixture.press(&pane, "/thread surf\r");
    fixture.shows(&pane, "attached to");
    fixture.pane_sends(&pane, "after-zq");
    let pids = fixture.turn_pids();
    assert_eq!(pids.len(), 2, "{pids:?}");
    assert_ne!(pids[0], pids[1], "{}", fixture.read("calls.log"));
}

#[test]
fn surf_during_a_turn_with_no_earlier_thread_says_so() {
    let fixture = Fixture::start();
    let (_child, pane) = fixture.steers_mid_turn("surf-n-zq", "/thread surf");
    fixture.shows(&pane, "no earlier thread");
    fixture.release();
    fixture.turn_ends();
}
