use crate::chat_process::SessionKey;
use crate::code_frame::Columns;
use crate::pane_style::{clip, rule_header, Line, Part, RuleHeader, Tone};
use chrono::NaiveTime;
use unicode_width::UnicodeWidthStr;

pub struct ClientNo(pub u64);
pub enum Scope {
    Serve,
    Session(SessionKey),
    Client(ClientNo),
}
#[derive(Clone, Copy)]
pub enum Severity {
    Info,
    Warning,
    Failed,
    Frame,
}
pub enum ServeEvent<'a> {
    Listening(&'a str),
    Config(&'a str),
    AlsoListening(&'a str),
    UrlHint,
}
pub fn severity(event: &ServeEvent<'_>) -> Severity {
    match event {
        ServeEvent::Config(_) => Severity::Warning,
        _ => Severity::Info,
    }
}
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect()
}
pub fn startup(protocol: u32, pid: u32, width: Columns) -> Line {
    rule_header(
        &RuleHeader {
            title: "ralph serve",
            origin: Some(&format!("v{protocol}")),
            tail: Some(&format!("pid {pid}")),
        },
        width,
    )
}
pub fn log_line(at: NaiveTime, scope: &Scope, event: &ServeEvent<'_>, width: Columns) -> Line {
    let time = at.format(if width.0 >= 67 { "%H:%M:%S" } else { "%H:%M" });
    let scope = match scope {
        Scope::Serve => "serve".into(),
        Scope::Session(key) => key.to_string(),
        Scope::Client(ClientNo(n)) => format!("client {n}"),
    };
    let (mark, tone) = match severity(event) {
        Severity::Info => ("●", Tone::Title),
        Severity::Warning => ("!", Tone::Warning),
        Severity::Failed => ("×", Tone::Failed),
        Severity::Frame => ("·", Tone::Dim),
    };
    let (verb, detail) = match event {
        ServeEvent::Config(s) => ("config", *s),
        ServeEvent::Listening(s) => ("listening on", *s),
        ServeEvent::AlsoListening(s) => ("also on", *s),
        ServeEvent::UrlHint => ("run again", "with --print-url for the URL with its token"),
    };
    let lead = format!("{time} {mark} {} {verb} ", clean(&scope));
    if lead.width() > usize::from(width.0) {
        return Line(vec![Part {
            text: clip(&lead, width),
            tone,
        }]);
    }
    let room = width
        .0
        .saturating_sub(u16::try_from(lead.width()).unwrap_or(u16::MAX));
    Line(vec![
        Part { text: lead, tone },
        Part {
            text: clip(&clean(detail), Columns(room)),
            tone: Tone::Plain,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serve_log_fits_widths_and_sanitizes_controls() {
        let at = NaiveTime::from_hms_opt(12, 34, 56).unwrap();
        let event = ServeEvent::Listening("/very/long/漢字\npath\twith\u{1b}[2Jcontrols");
        for w in 0..=80 {
            let row = log_line(at, &Scope::Serve, &event, Columns(w)).plain();
            assert!(row.width() <= usize::from(w), "{w}: {row}");
            assert!(!row.chars().any(char::is_control));
        }
        assert!(log_line(at, &Scope::Serve, &event, Columns(67))
            .plain()
            .starts_with("12:34:56 ● serve listening on "));
        assert!(log_line(at, &Scope::Serve, &event, Columns(40))
            .plain()
            .starts_with("12:34 ● serve listening on "));
        let wide = log_line(
            at,
            &Scope::Serve,
            &ServeEvent::Listening("漢".repeat(60).as_str()),
            Columns(40),
        )
        .plain();
        assert!(wide.ends_with('…'));
        assert!(wide.width() <= 40);
    }
    #[test]
    fn serve_log_header_uses_protocol_and_pid() {
        let text = startup(21, 1234, Columns(67)).plain();
        assert!(text.contains("v21"));
        assert!(text.contains("pid 1234"));
        for w in 0..=67 {
            assert!(startup(21, 1234, Columns(w)).plain().width() <= usize::from(w));
        }
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;
    #[test]
    fn serve_log_preserves_spaces_in_discovery_paths() {
        let path = "/tmp/a  b/socket";
        let row = log_line(
            NaiveTime::MIN,
            &Scope::Serve,
            &ServeEvent::Listening(path),
            Columns(u16::MAX),
        );
        assert!(row.plain().ends_with(path));
    }
}
