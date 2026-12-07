use super::editing::SETTLE;
use super::*;

const NAMED: &str = "[chat]\nname = \"BARNAME\"\n";
const XTERM: (&str, &str) = ("TERM", "xterm-256color");
const PNG: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\
    \x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00:~\x9b\
    U\x00\x00\x00\x0aIDATx\xdac`\x00\x00\x00\
    \x02\x00\x01\xe5'\xde\xfc\x00\x00\x00\x00IEND\xae\
    B`\x82";

impl Fixture {
    fn raw(&self, pty: &Pty) -> String {
        let bytes = pty.output.lock().expect("output").clone();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn raw_shows(&self, pty: &Pty, text: &str) {
        self.wait_for(&format!("raw {text:?}"), |f| {
            f.raw(pty).contains(text).then_some(())
        });
    }
}

fn bars(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .filter(|line| line.contains("BARNAME"))
        .collect()
}

#[test]
fn the_bar_shows_the_session_cost_after_a_turn() {
    let fixture = Fixture::start_with(NAMED);
    let (_child, pty) = fixture.attach_as(XTERM.1);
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
    let (_child, pty) = fixture.attach_as(XTERM.1);
    fixture.enter(&pty, "COSTLY", "$0.25");
    fixture.enter(&pty, "/thread open side --new", "thread side is open");
    fixture.enter(&pty, "/thread switch side", "attached to");
    fixture.wait_for("the bar of the thread", |f| {
        let screen = f.screen(&pty.output);
        let bar = bars(&screen).pop()?;
        (bar.contains("thread side") && !bar.contains("$0.25")).then_some(())
    });
    fixture.enter(&pty, "/thread switch main", "main");
    fixture.wait_for("the bar of main", |f| {
        let screen = f.screen(&pty.output);
        let bar = bars(&screen).pop()?;
        (bar.contains("$0.25") && !bar.contains("thread side")).then_some(())
    });
}

#[test]
fn a_bar_update_keeps_a_half_typed_draft() {
    let fixture = Fixture::start_with(NAMED);
    let (_child, pty) = fixture.attach_as(XTERM.1);
    fixture.press(&pty, "half-");
    fixture.frame(json!({"type": "send", "thread": null, "text": "COSTLY"}));
    sleep(SETTLE * 6);
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.read("turns.log").contains("half-typed"));
}

#[test]
fn an_inbox_report_shows_its_header_and_markdown() {
    let fixture = Fixture::start();
    fixture.report(&fixture.store(), "w1", "see **bold-zq**");
    let (_child, pty) = fixture.attach_as(XTERM.1);
    let from = pty.output.lock().expect("output").len();
    fixture.enter(&pty, "/inbox", REPLY);
    let screen = fixture.screen_from(&pty.output, from);
    assert!(screen.contains("see bold-zq"), "{screen}");
    let header = screen.lines().find(|line| line.contains("w1"));
    assert!(header.is_some_and(|line| line.contains("──")), "{screen}");
}

#[test]
fn the_terminal_status_and_title_follow_the_session_until_exit() {
    let fixture = Fixture::start_with(NAMED);
    let env = [XTERM, ("REX_BLOCK", "block:test")];
    let (mut child, pty) = fixture.attach_with(Pty::open(), &[], &env);
    fixture.raw_shows(&pty, "\x1b]2;ralph · BARNAME\x07");
    fixture.raw_shows(&pty, "\x1b]7501;state=idle");
    fixture.enter(&pty, "hello", REPLY);
    fixture.raw_shows(&pty, "\x1b]7501;state=working");
    fixture.raw_shows(&pty, "\x1b]7501;state=done");
    fixture.press(&pty, "\x04");
    assert!(child.0.wait().expect("client").success());
    fixture.raw_shows(&pty, "\x1b]7501;state=clear");
    fixture.raw_shows(&pty, "\x1b[23;0t");
}

#[test]
fn the_start_recap_prints_once_unless_skipped() {
    let mut fixture = Fixture::start();
    fixture.client(&[("recap-zq", REPLY)]);
    let screen = fixture.client(&[("next", REPLY)]);
    assert_eq!(screen.matches("  you: recap-zq").count(), 1, "{screen}");
    let (_child, pty) = fixture.attach_with(Pty::open(), &["--skip-summary"], &[XTERM]);
    let screen = fixture.screen(&pty.output);
    assert!(!screen.contains("  you: "), "{screen}");
    assert_eq!(fixture.read("turns.log").lines().count(), 2);
}

#[test]
fn a_resize_at_the_prompt_redraws_the_last_reply() {
    let fixture = Fixture::start();
    let (child, pty) = fixture.attach_as(XTERM.1);
    fixture.enter(&pty, "hello", REPLY);
    fixture.press(&pty, "half-");
    pty.resize(70);
    let pid = libc::pid_t::try_from(child.0.id()).expect("pid");
    unsafe { libc::kill(pid, libc::SIGWINCH) };
    fixture.shows(&pty, "re-rendered at 70 cols");
    fixture.enter(&pty, "typed", REPLY);
    assert!(fixture.read("turns.log").contains("half-typed"));
}

#[test]
fn a_reply_shows_a_local_image_inline() {
    let fixture = Fixture::start();
    fs::write(fixture.root().join("pic.png"), PNG).expect("picture");
    let pty = Pty::open();
    let probe = pty.answer_the_graphics_probe();
    let (_child, pty) = fixture.attach_with(pty, &[], &[XTERM]);
    probe.join().expect("probe");
    fixture.enter(&pty, "PICTURE", REPLY);
    fixture.raw_shows(&pty, "\x1b_Ga=T");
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

    fn answer_the_graphics_probe(&self) -> std::thread::JoinHandle<()> {
        let (output, mut keys) = (self.output.clone(), self.keys());
        std::thread::spawn(move || {
            let end = Instant::now() + DEADLINE;
            while Instant::now() < end {
                let bytes = output.lock().expect("output").clone();
                if bytes.windows(3).any(|w| w == b"\x1b[c") {
                    keys.write_all(b"\x1b_Gi=31;OK\x1b\\\x1b[?62c")
                        .expect("answer");
                    return;
                }
                sleep(POLL);
            }
        })
    }
}
