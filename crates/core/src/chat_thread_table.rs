//! `ralph thread ls` and `/thread ls`: the thread rows and their table, built
//! from data the shell collected.

use crate::inbox::age;
use crate::workers_view::{block, dim, markdown, plain, span, table_width, Span, Tone, View};
use chrono::{DateTime, Utc};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadState {
    Open,
    Parked(String),
    Merged(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThreadLive {
    #[default]
    Idle,
    Attached,
    Busy,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveSignals {
    pub served: bool,
    pub busy: bool,
    pub attached: bool,
    pub claimed: bool,
    pub pending_turn: bool,
}

pub fn resolve_live(signals: LiveSignals) -> ThreadLive {
    if signals.served {
        match (signals.busy, signals.attached) {
            (true, _) => ThreadLive::Busy,
            (false, true) => ThreadLive::Attached,
            (false, false) => ThreadLive::Idle,
        }
    } else {
        match (signals.claimed, signals.pending_turn) {
            (true, true) => ThreadLive::Busy,
            (true, false) => ThreadLive::Attached,
            (false, _) => ThreadLive::Idle,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRow {
    pub id: String,
    pub name: String,
    pub state: ThreadState,
    pub live: ThreadLive,
    pub current: bool,
    pub base: usize,
    pub created: String,
    pub last: Option<String>,
    pub messages: usize,
    pub workers: usize,
    pub unread: usize,
}

impl ThreadRow {
    fn rank(&self) -> u8 {
        match (&self.state, self.live) {
            (ThreadState::Open, ThreadLive::Busy) => 0,
            (ThreadState::Open, ThreadLive::Attached) => 1,
            (ThreadState::Open, ThreadLive::Idle) => 2,
            (ThreadState::Parked(_), _) => 3,
            (ThreadState::Merged(_), _) => 4,
        }
    }
}

pub fn sort_rows(rows: &mut [ThreadRow]) {
    rows.sort_by(|a, b| (a.rank(), &a.name, &a.id).cmp(&(b.rank(), &b.name, &b.id)));
}

pub fn filter_rows(rows: &[ThreadRow], merged: bool) -> Vec<ThreadRow> {
    rows.iter()
        .filter(|row| matches!(row.state, ThreadState::Merged(_)) == merged)
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub struct ThreadTableOpts {
    pub now: DateTime<Utc>,
    pub width: usize,
    pub styled: bool,
    pub merged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    Id,
    Name,
    State,
    Fork,
    Created,
    Last,
    Messages,
    Workers,
    Unread,
}

const ALL_COLUMNS: [Column; 9] = [
    Column::Id,
    Column::Name,
    Column::State,
    Column::Fork,
    Column::Created,
    Column::Last,
    Column::Messages,
    Column::Workers,
    Column::Unread,
];
const DROP_ORDER: [Column; 3] = [Column::Last, Column::Unread, Column::Workers];

impl Column {
    fn header(self) -> &'static str {
        match self {
            Column::Id => "ID",
            Column::Name => "NAME",
            Column::State => "STATE",
            Column::Fork => "FORK",
            Column::Created => "CREATED",
            Column::Last => "LAST",
            Column::Messages => "MSGS",
            Column::Workers => "WORKERS",
            Column::Unread => "UNREAD",
        }
    }

    fn cell(self, row: &ThreadRow, now: DateTime<Utc>) -> Vec<Span> {
        let ago = |at: &str| ago(at, now);
        let count = |n: usize, tone: Tone| match n {
            0 => dim("-"),
            n => span(tone, n.to_string()),
        };
        match self {
            Column::Id if row.current => {
                vec![span(Tone::Active, "*"), plain(" "), dim(row.id.as_str())]
            }
            Column::Id => vec![dim(row.id.as_str())],
            Column::Name => vec![span(Tone::Name, row.name.as_str())],
            Column::State => vec![state_span(&row.state, row.live, now)],
            Column::Fork => vec![plain(format!("#{}", row.base))],
            Column::Created => vec![time_span(ago(&row.created))],
            Column::Last => vec![row
                .last
                .as_deref()
                .map_or_else(|| dim("-"), |at| time_span(ago(at)))],
            Column::Messages => vec![plain(row.messages.to_string())],
            Column::Workers => vec![count(row.workers, Tone::Active)],
            Column::Unread => vec![count(row.unread, Tone::Attention)],
        }
    }
}

pub fn ago(at: &str, now: DateTime<Utc>) -> Option<String> {
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|_| format!("{} ago", age(at, now)))
}

fn time_span(ago: Option<String>) -> Span {
    ago.map_or_else(|| dim("-"), plain)
}

fn state_span(state: &ThreadState, live: ThreadLive, now: DateTime<Utc>) -> Span {
    match (state, live) {
        (ThreadState::Open, ThreadLive::Busy) => span(Tone::Active, "busy"),
        (ThreadState::Open, ThreadLive::Attached) => span(Tone::Done, "attached"),
        (ThreadState::Open, ThreadLive::Idle) => plain("open"),
        (ThreadState::Parked(at), _) => span(
            Tone::Attention,
            format!("parked {}", ago(at, now).unwrap_or_else(|| "-".into())),
        ),
        (ThreadState::Merged(at), _) => dim(format!(
            "merged {}",
            ago(at, now).unwrap_or_else(|| "-".into())
        )),
    }
}

fn table(rows: &[ThreadRow], columns: &[Column], opts: &ThreadTableOpts) -> Option<String> {
    let headers: Vec<&str> = columns.iter().map(|c| c.header()).collect();
    let cells: Vec<Vec<Vec<Span>>> = rows
        .iter()
        .map(|row| columns.iter().map(|c| c.cell(row, opts.now)).collect())
        .collect();
    (table_width(&headers, &cells) <= opts.width).then(|| markdown(&headers, &cells, opts.styled))
}

fn blocks(rows: &[ThreadRow], opts: &ThreadTableOpts) -> Vec<Vec<Span>> {
    rows.iter()
        .map(|row| {
            let state = state_span(&row.state, row.live, opts.now);
            let mut title = vec![span(state.tone, "●"), plain(" ")];
            if row.current {
                title.push(span(Tone::Active, "*"));
                title.push(plain(" "));
            }
            title.extend([span(Tone::Name, row.name.as_str()), plain(" · "), state]);
            let labels: Vec<String> = ALL_COLUMNS[3..]
                .iter()
                .map(|c| c.header().to_lowercase())
                .collect();
            let lines: Vec<(&str, Vec<Span>)> = ALL_COLUMNS[3..]
                .iter()
                .zip(&labels)
                .map(|(c, label)| (label.as_str(), c.cell(row, opts.now)))
                .collect();
            block(title, &lines, opts.width)
        })
        .collect::<Vec<_>>()
        .join(&Vec::new())
}

pub fn threads_view(rows: &[ThreadRow], opts: &ThreadTableOpts) -> Option<View> {
    let rows = filter_rows(rows, opts.merged);
    if rows.is_empty() {
        return None;
    }
    let mut columns = ALL_COLUMNS.to_vec();
    loop {
        if let Some(markdown) = table(&rows, &columns, opts) {
            return Some(View::Table(markdown));
        }
        let Some(next) = DROP_ORDER.iter().find(|c| columns.contains(c)) else {
            return Some(View::Text(blocks(&rows, opts)));
        };
        columns.retain(|c| c != next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers_view::{lines_text, TONE_ACTIVE, TONE_DONE, TONE_END};

    pub(super) fn row(name: &str, state: ThreadState) -> ThreadRow {
        ThreadRow {
            id: name.into(),
            name: name.into(),
            state,
            live: ThreadLive::Idle,
            current: false,
            base: 1,
            created: "2026-01-01T00:00:00Z".into(),
            last: None,
            messages: 0,
            workers: 0,
            unread: 0,
        }
    }

    #[test]
    fn rows_sort_open_then_parked_then_merged_then_name() {
        let at = || "2026-01-02T00:00:00Z".to_string();
        let mut rows = vec![
            row("a-merged", ThreadState::Merged(at())),
            row("z-open", ThreadState::Open),
            row("b-parked", ThreadState::Parked(at())),
            row("a-open", ThreadState::Open),
            row("a-parked", ThreadState::Parked(at())),
        ];
        sort_rows(&mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["a-open", "z-open", "a-parked", "b-parked", "a-merged"]
        );
    }

    fn opts(width: usize, styled: bool) -> ThreadTableOpts {
        ThreadTableOpts {
            now: "2026-01-10T00:00:00Z".parse().unwrap(),
            width,
            styled,
            merged: false,
        }
    }

    fn merged_opts(width: usize, styled: bool) -> ThreadTableOpts {
        ThreadTableOpts {
            merged: true,
            ..opts(width, styled)
        }
    }

    fn sample() -> Vec<ThreadRow> {
        let mut api = row("api-design", ThreadState::Open);
        api.base = 12;
        api.created = "2026-01-08T00:00:00Z".into();
        api.last = Some("2026-01-09T21:00:00Z".into());
        api.messages = 14;
        api.workers = 1;
        api.unread = 2;
        let mut old = row(
            "old-idea",
            ThreadState::Parked("2026-01-03T00:00:00Z".into()),
        );
        old.base = 5;
        old.created = "2026-01-01T00:00:00Z".into();
        vec![api, old]
    }

    fn table(width: usize, styled: bool) -> String {
        match threads_view(&sample(), &opts(width, styled)) {
            Some(View::Table(markdown)) => markdown,
            other => panic!("not a table: {other:?}"),
        }
    }

    #[test]
    fn no_rows_make_no_view() {
        assert_eq!(threads_view(&[], &opts(80, false)), None);
    }

    #[test]
    fn the_table_folds_closing_into_state_and_dashes_zeros() {
        assert_eq!(
            table(200, false),
            concat!(
                "| ID | NAME | STATE | FORK | CREATED | LAST | MSGS | WORKERS | UNREAD |\n",
                "| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n",
                "| api-design | api-design | open | #12 | 2d ago | 3h ago | 14 | 1 | 2 |\n",
                "| old-idea | old-idea | parked 7d ago | #5 | 9d ago | `-` | 0 | `-` | `-` |"
            )
        );
    }

    #[test]
    fn colour_marks_the_name_and_the_state() {
        let mut busy = row("working", ThreadState::Open);
        busy.live = ThreadLive::Busy;
        busy.current = true;
        let mut attached = row("chatting", ThreadState::Open);
        attached.live = ThreadLive::Attached;
        let idle = row("api-design", ThreadState::Open);
        let Some(View::Table(styled)) = threads_view(&[busy, attached, idle], &opts(200, true))
        else {
            panic!("not a table");
        };
        assert!(styled.contains("**api-design**"), "{styled}");
        assert!(
            styled.contains(&format!("{TONE_ACTIVE}busy{TONE_END}")),
            "{styled}"
        );
        assert!(
            styled.contains(&format!("{TONE_ACTIVE}*{TONE_END} *working*")),
            "{styled}"
        );
        assert!(
            styled.contains(&format!("{TONE_DONE}attached{TONE_END}")),
            "{styled}"
        );
        assert!(styled.contains("| open |"), "{styled}");
        assert!(styled.contains("*-*"), "{styled}");
    }

    #[test]
    fn narrow_widths_drop_last_then_unread_then_workers() {
        let header = |width| table(width, false).lines().next().unwrap().to_string();
        assert!(header(77).contains("LAST"));
        assert!(!header(76).contains("LAST") && header(76).contains("UNREAD"));
        assert!(!header(69).contains("UNREAD") && header(69).contains("WORKERS"));
        assert!(!header(62).contains("WORKERS") && header(62).contains("MSGS"));
    }

    #[test]
    fn unparsable_times_show_a_dim_dash_and_future_times_clamp() {
        let mut bad = row("bad", ThreadState::Parked("junk".into()));
        bad.created = "".into();
        bad.last = Some("not a time".into());
        let mut gone = row("gone", ThreadState::Merged("?".into()));
        gone.created = "2026-02-01T00:00:00Z".into();
        let rows = [bad, gone];
        let Some(View::Table(active)) = threads_view(&rows, &opts(200, false)) else {
            panic!("not a table");
        };
        assert!(!active.contains('?'), "{active}");
        assert!(
            active.contains("| bad | parked - | #1 | `-` | `-` |"),
            "{active}"
        );
        let Some(View::Table(merged)) = threads_view(&rows, &merged_opts(200, false)) else {
            panic!("not a table");
        };
        assert!(!merged.contains('?'), "{merged}");
        assert!(
            merged.contains("| gone | merged - | #1 | 0s ago |"),
            "{merged}"
        );
    }

    #[test]
    fn below_the_smallest_table_each_thread_gets_a_block() {
        let Some(View::Text(lines)) = threads_view(&sample(), &opts(43, false)) else {
            panic!("not text");
        };
        let text = lines_text(&lines);
        assert!(text.starts_with("● api-design · open\n"), "{text}");
        assert!(text.contains("  created  2d ago"), "{text}");
        assert!(text.contains("● old-idea · parked 7d ago"), "{text}");
        assert!(text.contains("  last     -"), "{text}");
    }

    #[test]
    fn ls_shows_id_and_name() {
        let mut r = row("auth fix", ThreadState::Open);
        r.id = "t1".into();
        let Some(View::Table(markdown)) = threads_view(&[r], &opts(200, false)) else {
            panic!("not a table");
        };
        assert!(markdown.starts_with("| ID | NAME | STATE |"), "{markdown}");
        assert!(markdown.contains("| t1 | auth fix | open |"), "{markdown}");
    }

    #[test]
    fn default_view_omits_merged_threads() {
        let rows = [
            row("live", ThreadState::Open),
            row("paused", ThreadState::Parked("2026-01-03T00:00:00Z".into())),
            row("done", ThreadState::Merged("2026-01-04T00:00:00Z".into())),
        ];
        let Some(View::Table(markdown)) = threads_view(&rows, &opts(200, false)) else {
            panic!("not a table");
        };
        assert!(markdown.contains("| live |"), "{markdown}");
        assert!(markdown.contains("| paused |"), "{markdown}");
        assert!(!markdown.contains("| done |"), "{markdown}");
    }

    #[test]
    fn filter_rows_separates_active_and_merged_threads() {
        let rows = [
            row("live", ThreadState::Open),
            row("paused", ThreadState::Parked("2026-01-03T00:00:00Z".into())),
            row("done", ThreadState::Merged("2026-01-04T00:00:00Z".into())),
        ];
        let active: Vec<String> = filter_rows(&rows, false)
            .into_iter()
            .map(|r| r.name)
            .collect();
        let merged: Vec<String> = filter_rows(&rows, true)
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(active, ["live", "paused"]);
        assert_eq!(merged, ["done"]);
    }

    #[test]
    fn merged_view_lists_only_merged_threads() {
        let rows = [
            row("live", ThreadState::Open),
            row("paused", ThreadState::Parked("2026-01-03T00:00:00Z".into())),
            row("done", ThreadState::Merged("2026-01-04T00:00:00Z".into())),
        ];
        let Some(View::Table(markdown)) = threads_view(&rows, &merged_opts(200, false)) else {
            panic!("not a table");
        };
        assert!(!markdown.contains("| live |"), "{markdown}");
        assert!(!markdown.contains("| paused |"), "{markdown}");
        assert!(
            markdown.contains("| done | done | merged 6d ago |"),
            "{markdown}"
        );
    }

    #[test]
    fn filtered_view_is_none_when_no_rows_match() {
        let only_merged = [row(
            "done",
            ThreadState::Merged("2026-01-04T00:00:00Z".into()),
        )];
        let only_active = [
            row("live", ThreadState::Open),
            row("paused", ThreadState::Parked("2026-01-03T00:00:00Z".into())),
        ];
        assert_eq!(threads_view(&only_merged, &opts(200, false)), None);
        assert_eq!(threads_view(&only_active, &merged_opts(200, false)), None);
    }

    #[test]
    fn resolve_live_precedence_and_stale_pending_turn() {
        assert_eq!(
            resolve_live(LiveSignals {
                served: true,
                busy: true,
                attached: true,
                claimed: true,
                pending_turn: false,
            }),
            ThreadLive::Busy
        );
        assert_eq!(
            resolve_live(LiveSignals {
                served: true,
                busy: false,
                attached: true,
                claimed: true,
                pending_turn: true,
            }),
            ThreadLive::Attached
        );
        // Reopened in serve with no attached client stays Idle despite CHAT flock.
        assert_eq!(
            resolve_live(LiveSignals {
                served: true,
                busy: false,
                attached: false,
                claimed: true,
                pending_turn: false,
            }),
            ThreadLive::Idle
        );
        // Standalone / CLI fallback probes CHAT lock + PENDING_TURN.
        assert_eq!(
            resolve_live(LiveSignals {
                served: false,
                claimed: true,
                pending_turn: true,
                ..LiveSignals::default()
            }),
            ThreadLive::Busy
        );
        assert_eq!(
            resolve_live(LiveSignals {
                served: false,
                claimed: true,
                pending_turn: false,
                ..LiveSignals::default()
            }),
            ThreadLive::Attached
        );
        // Stale PENDING_TURN without a held CHAT lock is ignored.
        assert_eq!(
            resolve_live(LiveSignals {
                served: false,
                claimed: false,
                pending_turn: true,
                ..LiveSignals::default()
            }),
            ThreadLive::Idle
        );
    }

    #[test]
    fn table_shows_busy_attached_open_current_star_and_last() {
        let mut busy = row("working", ThreadState::Open);
        busy.id = "t1".into();
        busy.live = ThreadLive::Busy;
        busy.current = true;
        busy.last = Some("2026-01-09T23:00:00Z".into());

        let mut attached = row("chatting", ThreadState::Open);
        attached.id = "t2".into();
        attached.live = ThreadLive::Attached;

        let mut idle = row("quiet", ThreadState::Open);
        idle.id = "t3".into();

        let rows = [busy, attached, idle];
        let Some(View::Table(md)) = threads_view(&rows, &opts(200, false)) else {
            panic!("not a table");
        };
        assert!(
            md.starts_with(
                "| ID | NAME | STATE | FORK | CREATED | LAST | MSGS | WORKERS | UNREAD |"
            ),
            "{md}"
        );
        assert!(md.contains("| * t1 | working | busy |"), "{md}");
        assert!(md.contains("| t2 | chatting | attached |"), "{md}");
        assert!(md.contains("| t3 | quiet | open |"), "{md}");

        let Some(View::Text(lines)) = threads_view(&rows, &opts(40, false)) else {
            panic!("not text");
        };
        let text = lines_text(&lines);
        assert!(text.starts_with("● * working · busy\n"), "{text}");
        assert!(text.contains("  last     1h ago"), "{text}");
        assert!(text.contains("● chatting · attached\n"), "{text}");
        assert!(text.contains("● quiet · open\n"), "{text}");
    }

    #[test]
    fn rows_sort_busy_attached_open_parked_merged() {
        let at = || "2026-01-02T00:00:00Z".to_string();
        let mut busy = row("z-busy", ThreadState::Open);
        busy.live = ThreadLive::Busy;
        let mut attached = row("m-attached", ThreadState::Open);
        attached.live = ThreadLive::Attached;
        let open = row("a-open", ThreadState::Open);
        let parked = row("a-parked", ThreadState::Parked(at()));
        let merged = row("a-merged", ThreadState::Merged(at()));
        let mut rows = vec![merged, parked, open, attached, busy];
        sort_rows(&mut rows);
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(
            names,
            ["z-busy", "m-attached", "a-open", "a-parked", "a-merged"]
        );
    }
}
