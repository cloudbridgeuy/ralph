use crate::chat_thread::{ThreadId, ThreadLabel, THREAD_REPORT_PREFIX};
use crate::program_status::{tmux_wrap, Kind, RexPane, State};
use crate::worker::{Report, Sender};
use serde::{Deserialize, Serialize};

pub const NOTIFICATION_TITLE: &str = "ralph chat";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnknownFocus {
    #[default]
    Alert,
    Silent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlertConfig {
    pub sound: bool,
    pub notification: bool,
    pub unknown_focus: UnknownFocus,
    pub terminal_status: Option<RexPane>,
}

impl AlertConfig {
    pub fn enabled(&self) -> bool {
        self.sound || self.notification
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub sound: bool,
    pub notification: Option<String>,
}

pub fn fresh_reports<'a>(known: &[Report], pending: &'a [Report]) -> Vec<&'a Report> {
    pending
        .iter()
        .filter(|report| !known.contains(report))
        .collect()
}

pub fn inbox_alert(
    fresh: &[&Report],
    terminal: State,
    config: &AlertConfig,
    label_of: &dyn Fn(&ThreadId) -> ThreadLabel,
) -> Option<Alert> {
    let terminal_owns =
        config.terminal_status.is_some() && terminal == State::Blocked(Kind::Question);
    let wanted = config.unknown_focus == UnknownFocus::Alert;
    (wanted && !terminal_owns && !fresh.is_empty() && config.enabled()).then(|| Alert {
        sound: config.sound,
        notification: config
            .notification
            .then(|| notification_body(fresh, label_of)),
    })
}

fn notification_body(fresh: &[&Report], label_of: &dyn Fn(&ThreadId) -> ThreadLabel) -> String {
    fresh
        .iter()
        .map(|report| match &report.from {
            Sender::Thread(id) => {
                format!("{THREAD_REPORT_PREFIX}{} {}", label_of(id), report.status)
            }
            from => format!("{from} {}", report.status),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn osc9(body: &str, in_tmux: bool) -> String {
    let clean: String = body.chars().filter(|c| !c.is_control()).collect();
    let osc = format!("\x1b]9;{clean}\x07");
    if in_tmux {
        tmux_wrap(&osc)
    } else {
        osc
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::ReportStatus;
    use crate::worker::WorkerId;

    fn report(worker: &str, status: &str) -> Report {
        Report::from_worker(
            &WorkerId::parse(worker).unwrap(),
            "2026-10-12T00:00:00Z".parse().unwrap(),
            ReportStatus::parse(status).unwrap(),
            "summary".into(),
        )
    }

    fn test_rex_pane() -> RexPane {
        crate::program_status::rex_pane(
            crate::program_status::StatusSetting::Enabled,
            crate::program_status::Stdout::Tty,
            crate::program_status::RexBlock::parse("blk-1").as_ref(),
        )
        .unwrap()
    }

    fn config(unknown_focus: UnknownFocus) -> AlertConfig {
        AlertConfig {
            sound: true,
            notification: true,
            unknown_focus,
            terminal_status: None,
        }
    }

    #[test]
    fn fresh_reports_skips_known() {
        let known = vec![report("a", "done")];
        let pending = vec![report("a", "done"), report("b", "question")];
        assert_eq!(fresh_reports(&known, &pending), vec![&pending[1]]);
        assert!(fresh_reports(&pending, &pending).is_empty());
    }

    #[test]
    fn a_thread_notification_names_the_label() {
        let id = ThreadId::parse("t4").unwrap();
        let at = "2026-10-12T00:00:00Z".parse().unwrap();
        let reports = [Report::thread_closed(&id, at, "closed".into())];
        let fresh: Vec<&Report> = reports.iter().collect();
        let config = config(UnknownFocus::Alert);
        let alert = inbox_alert(&fresh, State::Idle, &config, &|_| {
            ThreadLabel::parse("Auth work").unwrap()
        });
        assert_eq!(
            alert.unwrap().notification,
            Some("thread:Auth work thread-closed".into())
        );
    }

    #[test]
    fn a_report_gets_sound_and_notification() {
        let reports = [report("GUZ-422", "done"), report("GUZ-423", "question")];
        let fresh: Vec<&Report> = reports.iter().collect();
        assert_eq!(
            inbox_alert(
                &fresh,
                State::Idle,
                &config(UnknownFocus::Alert),
                &ThreadLabel::of
            ),
            Some(Alert {
                sound: true,
                notification: Some("GUZ-422 done, GUZ-423 question".into()),
            })
        );
    }

    #[test]
    fn inbox_alert_follows_unknown_focus() {
        let reports = [report("a", "blocked")];
        let fresh: Vec<&Report> = reports.iter().collect();
        let alerts = [UnknownFocus::Alert, UnknownFocus::Silent].map(|setting| {
            inbox_alert(&fresh, State::Idle, &config(setting), &ThreadLabel::of).is_some()
        });
        assert_eq!(alerts, [true, false]);
    }

    #[test]
    fn config_turns_each_part_off() {
        let reports = [report("a", "done")];
        let fresh: Vec<&Report> = reports.iter().collect();
        let sound_only = AlertConfig {
            notification: false,
            ..config(UnknownFocus::Alert)
        };
        assert_eq!(
            inbox_alert(&fresh, State::Idle, &sound_only, &ThreadLabel::of),
            Some(Alert {
                sound: true,
                notification: None
            })
        );
        let notification_only = AlertConfig {
            sound: false,
            ..config(UnknownFocus::Alert)
        };
        assert_eq!(
            inbox_alert(&fresh, State::Idle, &notification_only, &ThreadLabel::of),
            Some(Alert {
                sound: false,
                notification: Some("a done".into())
            })
        );
        let off = AlertConfig {
            sound: false,
            notification: false,
            ..config(UnknownFocus::Alert)
        };
        assert_eq!(
            inbox_alert(&fresh, State::Idle, &off, &ThreadLabel::of),
            None
        );
    }

    #[test]
    fn no_fresh_reports_no_alert() {
        assert_eq!(
            inbox_alert(
                &[],
                State::Idle,
                &config(UnknownFocus::Alert),
                &ThreadLabel::of
            ),
            None
        );
    }

    #[test]
    fn terminal_owns_the_alert_when_it_shows_blocked_question() {
        let reports = [report("a", "done")];
        let fresh: Vec<&Report> = reports.iter().collect();
        let rex = AlertConfig {
            terminal_status: Some(test_rex_pane()),
            ..config(UnknownFocus::Alert)
        };
        assert_eq!(
            inbox_alert(
                &fresh,
                State::Blocked(Kind::Question),
                &rex,
                &ThreadLabel::of
            ),
            None
        );
    }

    #[test]
    fn terminal_status_keeps_the_alert_when_the_terminal_shows_no_question() {
        let reports = [report("a", "done")];
        let fresh: Vec<&Report> = reports.iter().collect();
        let rex = AlertConfig {
            terminal_status: Some(test_rex_pane()),
            ..config(UnknownFocus::Alert)
        };
        for terminal in [State::Working, State::Idle, State::Done] {
            assert!(inbox_alert(&fresh, terminal, &rex, &ThreadLabel::of).is_some());
        }
    }

    #[test]
    fn no_terminal_status_keeps_the_alert_on_blocked_question() {
        let reports = [report("a", "done")];
        let fresh: Vec<&Report> = reports.iter().collect();
        assert!(inbox_alert(
            &fresh,
            State::Blocked(Kind::Question),
            &config(UnknownFocus::Alert),
            &ThreadLabel::of
        )
        .is_some());
    }

    #[test]
    fn osc9_wraps_for_tmux_and_strips_controls() {
        assert_eq!(osc9("a\x07 done", false), "\x1b]9;a done\x07");
        assert_eq!(
            osc9("a done", true),
            "\x1bPtmux;\x1b\x1b]9;a done\x07\x1b\\"
        );
    }
}
