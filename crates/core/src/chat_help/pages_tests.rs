use super::*;
use crate::chat_hold::HoldFilter;
use crate::chat_process::SessionCost;
use crate::chat_status::{ScheduleState, Status, WatchState, WorkerActivity, WorkerState};
use crate::status_queue::QueueCell;
use crate::status_segments::{segments, Context};
use crate::workers_view::RowState;

fn every_field_status() -> Status {
    Status {
        unread: 2,
        workers: vec![WorkerState {
            id: "w1".into(),
            state: RowState::Live(WorkerActivity::Running),
        }],
        watches: vec![WatchState {
            id: "watch:w1".into(),
            left: None,
        }],
        schedule: vec![ScheduleState {
            id: "nightly".into(),
            time: "23:00".into(),
        }],
        process: Some(ProcessCell {
            cost: Some(SessionCost {
                total: 4.12,
                delta: Some(0.31),
                missing: false,
            }),
            ..EXAMPLE_PROCESS
        }),
        queue: Some(QueueCell {
            running: true,
            count: 1,
            held: false,
        }),
        hold: Some(HoldFilter::Any),
        stage: 1,
        ..Status::default()
    }
}

#[test]
fn help_status_lists_fields_in_the_order_the_bar_draws_them() {
    let context = Context {
        name: "ralph".into(),
        thread: Some("spike".into()),
        alias: Some("haiku".into()),
        resolved: None,
    };
    let drawn: Vec<&str> = segments(&every_field_status(), &context)
        .iter()
        .map(|segment| segment_help(segment.kind).0)
        .collect();
    let listed: Vec<&str> = SEGMENTS.iter().map(|kind| segment_help(*kind).0).collect();
    assert_eq!(listed, drawn);
}

#[test]
fn help_keys_names_the_keys_that_leave_a_hold() {
    let text = help_topic(Some("keys")).unwrap_or_default();
    assert!(
        text.contains("\nKeys during /hold\n  Ctrl-Q, Ctrl-D, Ctrl-C  "),
        "{text}"
    );
}
