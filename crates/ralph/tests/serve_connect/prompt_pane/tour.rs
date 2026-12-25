use super::super::cross_host::{held_writer_pids, tour_fixture, tour_story, writer_calls};
use super::*;

const WIDE: (u16, u16) = (80, 24);
const NARROW: (u16, u16) = (44, 30);
const SIGN: &str = "Writing tour… Ctrl-C cancels";
const READY_NVIM: &str = r#"{"path":"/stub/nvim","version":{"major":0,"minor":12,"patch":0}}"#;
const OLD_NVIM: &str = r#"{"path":"/stub/nvim","version":{"major":0,"minor":11,"patch":0}}"#;

struct TourPane {
    fixture: Fixture,
    _child: Reaped,
    pty: Pty,
    rows: usize,
}

impl TourPane {
    fn open((columns, rows): (u16, u16), nvim: &str) -> Self {
        let fixture = tour_fixture("claude", &tour_story().to_string());
        let root = fixture.root().display().to_string();
        fs::write(fixture.root().join("nvim.json"), nvim).expect("nvim reply");
        fixture.script(
            "nvim",
            &format!(
                ": > '{root}/nvim.started'\nwhile [ -e '{root}/nvim.hold' ]; do sleep 0.05; done\ncat '{root}/nvim.json' >&2\n"
            ),
        );
        fixture.script(
            "rex",
            &format!(
                "case \"$1\" in whoami) printf '%s\\n' '{{\"session_id\":\"s\",\"window_id\":\"w\"}}'; exit 0;; esac\n: > '{root}/player.opened'\nwhile [ -e '{root}/player.hold' ]; do sleep 0.05; done\nexit 1\n"
            ),
        );
        let (child, pty) = fixture.prompt_pane(&[]);
        let size = libc::winsize {
            ws_row: rows,
            ws_col: columns,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe { libc::ioctl(pty.master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
        assert_eq!(rc, 0, "resize failed");
        let pane = Self {
            fixture,
            _child: child,
            pty,
            rows: usize::from(rows),
        };
        pane.sees("the resized pane", |pane| !pane.footer().trim().is_empty());
        pane
    }

    fn touch(&self, name: &str) {
        fs::write(self.fixture.root().join(name), "").expect("touch");
    }

    fn remove(&self, name: &str) {
        fs::remove_file(self.fixture.root().join(name)).expect("remove");
    }

    fn made(&self, name: &str) {
        self.fixture
            .wait_for(name, |f| f.root().join(name).exists().then_some(()));
    }

    fn type_keys(&self, keys: &str) {
        self.pty.keys().write_all(keys.as_bytes()).expect("keys");
    }

    fn screen(&self) -> String {
        self.fixture.visible(&self.pty.output)
    }

    fn footer(&self) -> String {
        let screen = self.screen();
        screen
            .lines()
            .nth(self.rows - 1)
            .unwrap_or_default()
            .to_string()
    }

    fn working_seconds(&self) -> Option<u64> {
        let status = self.fixture.last_status_line(&self.pty);
        let (_, after) = status.split_once("WORK ")?;
        after.split_once('s')?.0.parse().ok()
    }

    fn signed(&self) -> bool {
        self.working_seconds().is_some() && self.footer().contains(SIGN)
    }

    fn sees(&self, what: &str, check: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !check(self) {
            assert!(
                Instant::now() < end,
                "timed out waiting for {what}\n{}",
                self.screen()
            );
            sleep(POLL);
        }
    }

    fn ends_with(&self, notice: &str) {
        self.sees(notice, |pane| {
            pane.footer().contains(notice) && pane.working_seconds().is_none()
        });
        assert!(!self.screen().contains(SIGN), "{}", self.screen());
    }
}

fn finished_tour(size: (u16, u16), notice: &str) {
    let pane = TourPane::open(size, READY_NVIM);
    for hold in ["nvim.hold", "writer.hold", "player.hold"] {
        pane.touch(hold);
    }
    pane.fixture.press(&pane.pty, "/tour worker A\r");
    pane.made("nvim.started");
    pane.sees("the sign while the tour is prepared", TourPane::signed);
    let first = pane.working_seconds();
    pane.sees("the timer to run", |pane| pane.working_seconds() > first);
    pane.type_keys("draft-zq");
    pane.sees("the draft", |pane| pane.screen().contains("draft-zq"));
    pane.remove("nvim.hold");
    let pids = held_writer_pids(&pane.fixture);
    pane.sees("the sign while the tour is written", TourPane::signed);
    assert!(pane.screen().contains("draft-zq"), "{}", pane.screen());
    println!("{size:?}\n{}", pane.screen());
    unsafe { libc::kill(pids[1], libc::SIGTERM) };
    pane.made("player.opened");
    pane.sees("the sign to clear before playback opens", |pane| {
        pane.working_seconds().is_none() && !pane.screen().contains(SIGN)
    });
    assert!(pane.screen().contains("draft-zq"), "{}", pane.screen());
    pane.remove("player.hold");
    pane.ends_with(notice);
    assert!(pane.screen().contains("draft-zq"), "{}", pane.screen());
}

#[test]
fn tour_sign_runs_until_playback_and_keeps_the_draft_at_80_columns() {
    finished_tour(WIDE, "Tour from claude failed");
}

#[test]
fn tour_sign_runs_until_playback_and_keeps_the_draft_at_44_columns() {
    finished_tour(NARROW, "Tour failed: Tour from claude");
}

#[test]
fn ctrl_c_under_the_sign_cancels_while_writing() {
    for size in [WIDE, NARROW] {
        let pane = TourPane::open(size, READY_NVIM);
        pane.touch("writer.hold");
        pane.fixture.press(&pane.pty, "/tour worker A\r");
        held_writer_pids(&pane.fixture);
        pane.sees("the sign", TourPane::signed);
        pane.type_keys(CTRL_C);
        pane.ends_with("Tour cancelled. A charge");
        assert_eq!(writer_calls(&pane.fixture), 1);
    }
}

#[test]
fn ctrl_c_under_the_sign_cancels_before_the_writer() {
    let pane = TourPane::open(WIDE, READY_NVIM);
    pane.touch("ticket.hold");
    pane.fixture.press(&pane.pty, "/tour worker A\r");
    pane.made("ticket.started");
    pane.sees("the sign", TourPane::signed);
    pane.type_keys(CTRL_C);
    sleep(Duration::from_millis(500));
    pane.remove("ticket.hold");
    pane.ends_with("Tour cancelled before the writer started.");
    assert_eq!(writer_calls(&pane.fixture), 0);
}

#[test]
fn a_refused_player_clears_the_sign() {
    let pane = TourPane::open(WIDE, OLD_NVIM);
    pane.touch("nvim.hold");
    pane.fixture.press(&pane.pty, "/tour worker A\r");
    pane.made("nvim.started");
    pane.sees("the sign", TourPane::signed);
    pane.remove("nvim.hold");
    pane.ends_with("Tour failed: /tour needs Neovim 0.12");
    assert_eq!(writer_calls(&pane.fixture), 0);
}
