use crate::chat_spec::Keyword;
use crate::schedule::{
    escape_controls, format_span, watch_id, Task, TaskKind, TaskStatus, SCHEDULE_ID_PREFIX,
};
use crate::schedule_worker::worker_id;
use chrono::{DateTime, FixedOffset, Utc};
use serde::Serialize;

pub const SCHEDULE_USAGE: &str = "Usage: /schedule [list] | cancel <id>. /schedule does not create tasks: the model proposes them and you arm each one at a y/n prompt.";
const NO_TASKS: &str = "No scheduled tasks.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleSub {
    List,
    Cancel,
}

impl Keyword for ScheduleSub {
    const ALL: &'static [Self] = &[ScheduleSub::List, ScheduleSub::Cancel];

    fn word(self) -> &'static str {
        match self {
            ScheduleSub::List => "list",
            ScheduleSub::Cancel => "cancel",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScheduleCommand {
    List,
    Cancel(String),
    Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelStop {
    Watch(String),
    Worker(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelPlan {
    Remove {
        id: String,
        stop: Option<CancelStop>,
    },
    Unknown(String),
}

pub fn parse_schedule_args(args: &str) -> ScheduleCommand {
    let words: Vec<&str> = args.split_whitespace().collect();
    let Some((word, rest)) = words.split_first() else {
        return ScheduleCommand::List;
    };
    match (ScheduleSub::parse(word), rest) {
        (Some(ScheduleSub::List), []) => ScheduleCommand::List,
        (Some(ScheduleSub::Cancel), [id]) => {
            match id.strip_prefix(SCHEDULE_ID_PREFIX).unwrap_or(id) {
                "" => ScheduleCommand::Usage,
                id => ScheduleCommand::Cancel(id.to_string()),
            }
        }
        (Some(ScheduleSub::List | ScheduleSub::Cancel) | None, _) => ScheduleCommand::Usage,
    }
}

pub fn plan_cancel(id: &str, tasks: &[Task]) -> CancelPlan {
    match tasks.iter().find(|task| task.id == id) {
        Some(task) => CancelPlan::Remove {
            id: task.id.clone(),
            stop: (task.status == TaskStatus::Running).then(|| match task.kind {
                TaskKind::Command { .. } => CancelStop::Watch(watch_id(&task.id)),
                TaskKind::Worker { .. } => CancelStop::Worker(worker_id(&task.id)),
            }),
        },
        None => CancelPlan::Unknown(id.to_string()),
    }
}

pub fn cancel_message(plan: &CancelPlan) -> String {
    match plan {
        CancelPlan::Remove { id, stop: None } => format!("Cancelled scheduled task {id}."),
        CancelPlan::Remove {
            id,
            stop: Some(CancelStop::Watch(_)),
        } => format!("Cancelled scheduled task {id} and stopped its running watch."),
        CancelPlan::Remove {
            id,
            stop: Some(CancelStop::Worker(worker)),
        } => format!(
            "Cancelled scheduled task {id}: stopped worker {worker}, kept its branch worker/{worker}."
        ),
        CancelPlan::Unknown(id) => {
            format!("No scheduled task {id}. /schedule list shows the tasks.")
        }
    }
}

pub fn status_label(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Proposed => "proposed",
        TaskStatus::Pending => "armed",
        TaskStatus::Running => "running",
    }
}

fn when_label(task: &Task, now: DateTime<Utc>, offset: FixedOffset) -> String {
    let local = task.at.with_timezone(&offset);
    if local.date_naive() == now.with_timezone(&offset).date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%Y-%m-%d %H:%M").to_string()
    }
}

fn relative_label(task: &Task, now: DateTime<Utc>) -> String {
    let base = remaining_label(task, now);
    match &task.repeat {
        Some(repeat) => format!("{base} ({})", crate::schedule_repeat::repeat_label(repeat)),
        None => base,
    }
}

fn remaining_label(task: &Task, now: DateTime<Utc>) -> String {
    let remaining = (task.at - now).num_seconds();
    let relative = if remaining > 0 {
        format!("in {}", format_span(remaining.unsigned_abs()))
    } else {
        "due".to_string()
    };
    if task.late {
        format!("{relative} late")
    } else {
        relative
    }
}

pub fn kind_label(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::Command { .. } => "cmd",
        TaskKind::Worker { .. } => "worker",
    }
}

fn task_text(task: &Task) -> String {
    match &task.kind {
        TaskKind::Command { command } => command.clone(),
        TaskKind::Worker { brief } => {
            let first = brief.lines().next().unwrap_or_default();
            if task.status == TaskStatus::Running {
                format!("{}: {first}", worker_id(&task.id))
            } else {
                first.to_string()
            }
        }
    }
}

pub fn list_tasks(tasks: &[Task], now: DateTime<Utc>, offset: FixedOffset) -> String {
    if tasks.is_empty() {
        return NO_TASKS.to_string();
    }
    let mut sorted: Vec<&Task> = tasks.iter().collect();
    sorted.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let rows: Vec<[String; 5]> = sorted
        .iter()
        .map(|task| {
            [
                escape_controls(&task.id),
                kind_label(&task.kind).to_string(),
                status_label(task.status).to_string(),
                when_label(task, now, offset),
                relative_label(task, now),
            ]
        })
        .collect();
    let widths: Vec<usize> = (0..5)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .zip(&sorted)
        .map(|(row, task)| {
            format!(
                "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {:<w4$}  {}",
                row[0],
                row[1],
                row[2],
                row[3],
                row[4],
                escape_controls(&task_text(task)),
                w0 = widths[0],
                w1 = widths[1],
                w2 = widths[2],
                w3 = widths[3],
                w4 = widths[4],
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskRow {
    pub id: String,
    pub kind: &'static str,
    pub status: TaskStatus,
    pub at: DateTime<Utc>,
    pub late: bool,
    pub deadline: Option<DateTime<Utc>>,
    pub timeout_secs: Option<u64>,
    pub repeat: Option<String>,
    pub has_follow_up: bool,
}

fn row_kind(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::Command { .. } => "command",
        TaskKind::Worker { .. } => "worker",
    }
}

pub fn task_rows(tasks: &[Task]) -> Vec<TaskRow> {
    let mut sorted: Vec<&Task> = tasks.iter().collect();
    sorted.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    sorted
        .into_iter()
        .map(|task| TaskRow {
            id: task.id.clone(),
            kind: row_kind(&task.kind),
            status: task.status,
            at: task.at,
            late: task.late,
            deadline: task.deadline,
            timeout_secs: task.timeout_secs,
            repeat: task
                .repeat
                .as_ref()
                .and_then(crate::schedule_repeat::repeat_row_label),
            has_follow_up: task.follow_up.is_some(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn offset() -> FixedOffset {
        FixedOffset::east_opt(2 * 3600).unwrap()
    }

    fn task(id: &str, at: &str, status: TaskStatus, late: bool) -> Task {
        Task {
            id: id.into(),
            kind: TaskKind::Command {
                command: format!("echo {id}"),
            },
            follow_up: None,
            at: utc(at),
            timeout_secs: None,
            status,
            late,
            started: None,
            deadline: None,
            repeat: None,
        }
    }

    #[test]
    fn bare_and_list_mean_list() {
        assert_eq!(parse_schedule_args(""), ScheduleCommand::List);
        assert_eq!(parse_schedule_args("  list "), ScheduleCommand::List);
    }

    #[test]
    fn cancel_takes_a_bare_or_prefixed_id() {
        let cancel = |id: &str| ScheduleCommand::Cancel(id.to_string());
        assert_eq!(parse_schedule_args("cancel nightly"), cancel("nightly"));
        assert_eq!(
            parse_schedule_args("cancel schedule:nightly"),
            cancel("nightly")
        );
    }

    #[test]
    fn other_input_is_usage() {
        for args in [
            "cancel",
            "cancel a b",
            "cancel schedule:",
            "list now",
            "start x",
            "x",
        ] {
            assert_eq!(parse_schedule_args(args), ScheduleCommand::Usage, "{args}");
        }
    }

    #[test]
    fn usage_says_the_command_does_not_create_tasks() {
        assert!(SCHEDULE_USAGE.contains("does not create"));
    }

    #[test]
    fn cancel_plan_stops_the_watch_only_for_a_running_task() {
        let tasks = [
            task("a", "2026-01-01T10:00:00Z", TaskStatus::Pending, false),
            task("b", "2026-01-01T10:00:00Z", TaskStatus::Running, false),
        ];
        assert_eq!(
            plan_cancel("a", &tasks),
            CancelPlan::Remove {
                id: "a".into(),
                stop: None
            }
        );
        assert_eq!(
            plan_cancel("b", &tasks),
            CancelPlan::Remove {
                id: "b".into(),
                stop: Some(CancelStop::Watch("schedule:b".into()))
            }
        );
        assert_eq!(plan_cancel("c", &tasks), CancelPlan::Unknown("c".into()));
    }

    #[test]
    fn cancel_plan_stops_the_worker_of_a_running_worker_task() {
        let mut running = task("w", "2026-01-01T10:00:00Z", TaskStatus::Running, false);
        running.kind = TaskKind::Worker {
            brief: "do it".into(),
        };
        let mut pending = running.clone();
        pending.status = TaskStatus::Pending;
        assert_eq!(
            plan_cancel("w", &[running]),
            CancelPlan::Remove {
                id: "w".into(),
                stop: Some(CancelStop::Worker("sched-w".into()))
            }
        );
        assert_eq!(
            plan_cancel("w", &[pending]),
            CancelPlan::Remove {
                id: "w".into(),
                stop: None
            }
        );
        assert_eq!(
            cancel_message(&CancelPlan::Remove {
                id: "w".into(),
                stop: Some(CancelStop::Worker("sched-w".into()))
            }),
            "Cancelled scheduled task w: stopped worker sched-w, kept its branch worker/sched-w."
        );
    }

    #[test]
    fn cancel_messages_differ_by_plan() {
        let plain = cancel_message(&plan_cancel(
            "a",
            &[task(
                "a",
                "2026-01-01T10:00:00Z",
                TaskStatus::Pending,
                false,
            )],
        ));
        let running = cancel_message(&plan_cancel(
            "a",
            &[task(
                "a",
                "2026-01-01T10:00:00Z",
                TaskStatus::Running,
                false,
            )],
        ));
        let unknown = cancel_message(&plan_cancel("z", &[]));
        assert_eq!(plain, "Cancelled scheduled task a.");
        assert_eq!(
            running,
            "Cancelled scheduled task a and stopped its running watch."
        );
        assert_eq!(
            unknown,
            "No scheduled task z. /schedule list shows the tasks."
        );
    }

    #[test]
    fn status_labels_name_each_state() {
        assert_eq!(status_label(TaskStatus::Proposed), "proposed");
        assert_eq!(status_label(TaskStatus::Pending), "armed");
        assert_eq!(status_label(TaskStatus::Running), "running");
    }

    #[test]
    fn empty_list_says_so() {
        assert_eq!(
            list_tasks(&[], utc("2026-01-01T10:00:00Z"), offset()),
            "No scheduled tasks."
        );
    }

    #[test]
    fn list_sorts_by_time_and_shows_local_time_relative_and_late() {
        let now = utc("2026-01-01T10:00:00Z");
        let tasks = [
            task("later", "2026-01-01T11:30:00Z", TaskStatus::Pending, false),
            task("soon", "2026-01-01T10:05:00Z", TaskStatus::Proposed, false),
            task("missed", "2026-01-01T09:00:00Z", TaskStatus::Pending, true),
        ];
        let text = list_tasks(&tasks, now, offset());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "missed  cmd  armed     11:00  due late  echo missed",
                "soon    cmd  proposed  12:05  in 5m     echo soon",
                "later   cmd  armed     13:30  in 1h30m  echo later",
            ]
        );
    }

    #[test]
    fn list_adds_the_date_for_another_day() {
        let now = utc("2026-01-01T10:00:00Z");
        let tasks = [task(
            "t",
            "2026-01-02T08:00:00Z",
            TaskStatus::Running,
            false,
        )];
        assert_eq!(
            list_tasks(&tasks, now, offset()),
            "t  cmd  running  2026-01-02 10:00  in 22h  echo t"
        );
    }

    #[test]
    fn a_task_due_at_the_same_second_is_due_not_in_zero() {
        let now = utc("2026-01-01T10:00:00Z");
        let tasks = [task(
            "t",
            "2026-01-01T10:00:00Z",
            TaskStatus::Pending,
            false,
        )];
        assert!(list_tasks(&tasks, now, offset()).contains("due"));
    }

    #[test]
    fn list_shows_escape_codes_in_the_command() {
        let now = utc("2026-01-01T10:00:00Z");
        let mut t = task("t", "2026-01-01T10:00:00Z", TaskStatus::Pending, false);
        t.kind = TaskKind::Command {
            command: "rm -rf ~\x1b[2K\recho ok".to_string(),
        };
        let text = list_tasks(&[t], now, offset());
        assert!(!text.contains('\x1b') && !text.contains('\r'), "{text:?}");
        assert!(text.ends_with("rm -rf ~\\x1b[2K\\recho ok"), "{text}");
    }

    #[test]
    fn list_shows_the_first_line_of_a_worker_brief() {
        let now = utc("2026-01-01T10:00:00Z");
        let mut t = task("w", "2026-01-01T10:05:00Z", TaskStatus::Pending, false);
        t.kind = TaskKind::Worker {
            brief: "fix the build\nthen the tests".to_string(),
        };
        assert_eq!(
            list_tasks(&[t], now, offset()),
            "w  worker  armed  12:05  in 5m  fix the build"
        );
    }

    #[test]
    fn a_running_worker_shows_its_worker_id() {
        let now = utc("2026-01-01T10:00:00Z");
        let mut t = task("w", "2026-01-01T09:55:00Z", TaskStatus::Running, false);
        t.kind = TaskKind::Worker {
            brief: "fix the build\nthen the tests".to_string(),
        };
        assert_eq!(
            list_tasks(&[t], now, offset()),
            "w  worker  running  11:55  due  sched-w: fix the build"
        );
    }

    #[test]
    fn kinds_are_labelled_cmd_and_worker() {
        assert_eq!(
            kind_label(&TaskKind::Command {
                command: "x".into()
            }),
            "cmd"
        );
        assert_eq!(
            kind_label(&TaskKind::Worker { brief: "x".into() }),
            "worker"
        );
    }

    #[test]
    fn list_shows_the_repeat_after_the_time_left() {
        use crate::schedule_repeat::Repeat;
        let now = utc("2026-01-01T10:00:00Z");
        let mut every = task("a", "2026-01-01T12:00:00Z", TaskStatus::Pending, false);
        every.repeat = Some(Repeat::Every { every_secs: 21600 });
        let mut daily = task("b", "2026-01-01T09:00:00Z", TaskStatus::Pending, true);
        daily.repeat = Some(Repeat::Daily {
            daily: "02:00".to_string(),
        });
        let one_shot = task("c", "2026-01-01T13:00:00Z", TaskStatus::Pending, false);
        let text = list_tasks(&[every, daily, one_shot], now, offset());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "b  cmd  armed  11:00  due late (daily 02:00)  echo b",
                "a  cmd  armed  14:00  in 2h (every 6h)        echo a",
                "c  cmd  armed  15:00  in 3h                   echo c",
            ]
        );
    }

    #[test]
    fn task_rows_sort_by_time_then_id_and_keep_the_shape() {
        use crate::schedule_repeat::Repeat;
        let mut late = task("b", "2026-01-01T09:00:00Z", TaskStatus::Running, true);
        late.repeat = Some(Repeat::Every { every_secs: 21600 });
        late.timeout_secs = Some(60);
        late.deadline = Some(utc("2026-01-01T10:00:00Z"));
        late.follow_up = Some("tell me".to_string());
        let mut worker = task("a", "2026-01-01T09:00:00Z", TaskStatus::Proposed, false);
        worker.kind = TaskKind::Worker {
            brief: "do it".to_string(),
        };
        let later = task("c", "2026-01-02T09:00:00Z", TaskStatus::Pending, false);
        let rows = task_rows(&[later, late, worker]);
        let value = serde_json::to_value(&rows).unwrap();
        assert_eq!(
            value,
            serde_json::json!([
                {"id": "a", "kind": "worker", "status": "proposed", "at": "2026-01-01T09:00:00Z",
                 "late": false, "deadline": null, "timeout_secs": null, "repeat": null,
                 "has_follow_up": false},
                {"id": "b", "kind": "command", "status": "running", "at": "2026-01-01T09:00:00Z",
                 "late": true, "deadline": "2026-01-01T10:00:00Z", "timeout_secs": 60,
                 "repeat": "every 6h", "has_follow_up": true},
                {"id": "c", "kind": "command", "status": "pending", "at": "2026-01-02T09:00:00Z",
                 "late": false, "deadline": null, "timeout_secs": null, "repeat": null,
                 "has_follow_up": false},
            ])
        );
    }

    #[test]
    fn task_rows_drop_command_brief_and_follow_up_text() {
        let mut command = task("a", "2026-01-01T09:00:00Z", TaskStatus::Pending, false);
        command.kind = TaskKind::Command {
            command: "curl /Users/alice/secret.sh".to_string(),
        };
        command.follow_up = Some("follow-up-text".to_string());
        let mut worker = task("b", "2026-01-01T09:00:00Z", TaskStatus::Pending, false);
        worker.kind = TaskKind::Worker {
            brief: "brief-text".to_string(),
        };
        let json = serde_json::to_string(&task_rows(&[command, worker])).unwrap();
        for leak in ["curl", "/Users", "follow-up-text", "brief-text"] {
            assert!(!json.contains(leak), "{leak}");
        }
    }

    #[test]
    fn task_rows_of_nothing_is_empty() {
        assert!(task_rows(&[]).is_empty());
    }
}
