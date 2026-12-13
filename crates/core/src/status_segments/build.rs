use super::*;
use crate::chat_process::{cost_variants, process_variants};
use crate::chat_status::{present_ids, ScheduleState};

pub(super) const MODE_PRIORITY: u8 = 0;
const NAME_PRIORITY: u8 = 1;
const THREAD_PRIORITY: u8 = 2;
const MODEL_PRIORITY: u8 = 3;
const QUEUE_PRIORITY: u8 = 4;
const MAIL_PRIORITY: u8 = 5;
const PROCESS_PRIORITY: u8 = 6;
const COST_PRIORITY: u8 = 7;
const WORKERS_PRIORITY: u8 = 8;
const WATCHES_PRIORITY: u8 = 9;
const SCHEDULE_PRIORITY: u8 = 10;
const STAGE_PRIORITY: u8 = 11;
const MUTE_PRIORITY: u8 = 12;

fn known(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

pub fn model_variants(resolved: Option<&str>, alias: Option<&str>) -> Vec<String> {
    let resolved = known(resolved);
    let mut variants: Vec<String> = Vec::new();
    let candidates = [
        resolved,
        resolved.and_then(|id| id.strip_prefix("claude-")),
        known(alias),
    ];
    for candidate in candidates.into_iter().flatten() {
        if !variants.iter().any(|seen| seen == candidate) {
            variants.push(candidate.to_string());
        }
    }
    variants
}

fn workers_variants(status: &Status) -> Vec<String> {
    let labelled: Vec<String> = status
        .workers
        .iter()
        .map(|w| format!("{} {}", w.id, w.state))
        .collect();
    let present = present_ids(&status.workers);
    let count = present.len();
    let mut variants = vec![format!("workers {}", labelled.join(", "))];
    if count > 0 {
        variants.extend([
            format!("workers {}", present.join(", ")),
            format!("{count} workers"),
            format!("{count}w"),
        ]);
    }
    variants
}

fn watches_variants(status: &Status) -> Vec<String> {
    let count = status.watches.len();
    let names = |with_left: bool| {
        let names: Vec<String> = status
            .watches
            .iter()
            .map(|watch| match (with_left, &watch.left) {
                (true, Some(left)) => format!("{} {}", watch.id, left),
                _ => watch.id.clone(),
            })
            .collect();
        format!("watch {}", names.join(", "))
    };
    vec![
        names(true),
        names(false),
        format!("{count} watches"),
        format!("{count}wt"),
    ]
}

pub(super) fn schedule_variants(schedule: &[ScheduleState]) -> Vec<String> {
    let count = schedule.len();
    let counted = [format!("{count} scheduled"), format!("S{count}")];
    match schedule {
        [] => Vec::new(),
        [only] => [format!("sched {} {}", only.id, only.time)]
            .into_iter()
            .chain(counted)
            .collect(),
        _ => counted.to_vec(),
    }
}

pub fn segments(status: &Status, context: &Context) -> Vec<Segment> {
    let unread = status.unread;
    let current = mode(status);
    let mode = Segment::new(
        Side::Left,
        Kind::Mode(current),
        MODE_PRIORITY,
        vec![current.label().to_string()],
    );
    let queue = status.queue.map(|cell| {
        Segment::new(
            Side::Left,
            Kind::Queue(current),
            QUEUE_PRIORITY,
            queue_variants(cell),
        )
    });
    let hold = status.hold.as_ref().map(|filter| {
        Segment::new(
            Side::Left,
            Kind::Hold(current),
            QUEUE_PRIORITY,
            filter.bar_variants(),
        )
    });
    let mail = (unread > 0).then(|| {
        Segment::new(
            Side::Left,
            Kind::Mail(current),
            MAIL_PRIORITY,
            vec![format!("📬 {unread} unread"), format!("📬 {unread}")],
        )
    });
    let name = (!context.name.is_empty()).then(|| {
        Segment::new(
            Side::Left,
            Kind::Name,
            NAME_PRIORITY,
            vec![context.name.clone()],
        )
    });
    let thread = context.thread.as_ref().map(|thread| {
        Segment::new(
            Side::Left,
            Kind::Thread,
            THREAD_PRIORITY,
            vec![format!("thread {thread}"), format!("⑂ {thread}")],
        )
    });
    let model_forms = model_variants(context.resolved.as_deref(), context.alias.as_deref());
    let model = (!model_forms.is_empty())
        .then(|| Segment::new(Side::Left, Kind::Model, MODEL_PRIORITY, model_forms));
    let workers = (!status.workers.is_empty()).then(|| {
        Segment::new(
            Side::Right,
            Kind::Workers,
            WORKERS_PRIORITY,
            workers_variants(status),
        )
    });
    let watches = (!status.watches.is_empty()).then(|| {
        Segment::new(
            Side::Right,
            Kind::Watches,
            WATCHES_PRIORITY,
            watches_variants(status),
        )
    });
    let schedule = (!status.schedule.is_empty()).then(|| {
        Segment::new(
            Side::Right,
            Kind::Schedule,
            SCHEDULE_PRIORITY,
            schedule_variants(&status.schedule),
        )
    });
    let stage = (status.stage > 0).then(|| {
        Segment::new(
            Side::Right,
            Kind::Stage,
            STAGE_PRIORITY,
            vec![format!("stage {}", status.stage)],
        )
    });
    let mute = context
        .mute
        .map(|marker| Segment::new(Side::Right, Kind::Mute, MUTE_PRIORITY, marker.variants()));
    let process = status.process.as_ref().map(|cell| {
        Segment::new(
            Side::Right,
            Kind::Process(current),
            PROCESS_PRIORITY,
            process_variants(cell),
        )
    });
    let cost = status
        .process
        .as_ref()
        .and_then(|cell| cell.cost.as_ref())
        .map(|cost| {
            Segment::new(
                Side::Right,
                Kind::Cost(current),
                COST_PRIORITY,
                cost_variants(cost),
            )
        });
    [
        Some(mode),
        name,
        thread,
        model,
        queue,
        hold,
        mail,
        workers,
        watches,
        schedule,
        stage,
        mute,
        process,
        cost,
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::*;
    use super::*;
    use crate::chat_hold::HoldFilter;
    use crate::chat_mute::{MuteMarker, MuteScope};
    use crate::chat_process::ProcessCell;
    use crate::status_queue::QueueCell;
    use crate::workers_view::RowState;
    use chrono::NaiveTime;

    #[test]
    fn full_width_shows_every_segment_in_long_form() {
        let all = text(&bar(
            &with_process(),
            &named_context(),
            200,
            Separator::Block,
        ));
        for part in [
            "INBOX",
            "📬 2 unread",
            "ralph-chat",
            "workers GUZ-416 running, GUZ-417 question",
            "T12/30 · ctx 62% · cache 41m · shift ~9 msg",
            "$4.12 (+0.31)",
        ] {
            assert!(all.contains(part), "{part}: {all}");
        }
    }

    #[test]
    fn queue_cell_follows_the_mode_and_outlasts_mail() {
        let status = Status {
            queue: Some(QueueCell {
                running: true,
                count: 2,
                held: false,
            }),
            ..status()
        };
        assert!(line(&status, 200).starts_with(" INBOX  turn running · QUEUED 2  📬 2 unread"));
        assert_eq!(placed_texts(&status, 20), ["INBOX", "▶ Q2", "📬 2"]);
        assert_eq!(placed_texts(&status, 14), ["INBOX", "▶ Q2"]);
    }

    #[test]
    fn hold_cell_names_the_source_in_hold_mode() {
        let status = Status {
            hold: Some(HoldFilter::Source("GUZ-9".into())),
            ..status()
        };
        assert!(line(&status, 200).starts_with(" HOLD  from GUZ-9  📬 2 unread"));
        assert_eq!(placed_texts(&status, 20), ["HOLD", "GUZ-9", "📬 2"]);
        let any = Status {
            hold: Some(HoldFilter::Any),
            ..status
        };
        assert!(line(&any, 200).starts_with(" HOLD  from anyone "));
    }

    #[test]
    fn hold_cell_of_a_set_shrinks_to_its_member_count() {
        let status = Status {
            hold: Some(HoldFilter::Set(vec!["a".into(), "b".into(), "c".into()])),
            ..status()
        };
        assert!(line(&status, 200).starts_with(" HOLD  from a, b, c  📬 2 unread"));
        assert_eq!(placed_texts(&status, 20), ["HOLD", "from 3", "📬 2"]);
    }

    #[test]
    fn no_hold_cell_without_a_hold() {
        assert!(!line(&status(), 200).contains("from"));
    }

    #[test]
    fn no_queue_cell_outside_the_queue_editor() {
        assert!(!line(&status(), 200).contains("turn"));
    }

    #[test]
    fn zero_unread_has_no_mail_segment_at_any_width() {
        let status = Status {
            unread: 0,
            ..with_process()
        };
        for width in 0..200 {
            assert!(!line(&status, width).contains("📬"));
        }
        assert!(line(&status, 200).starts_with(" WORK "));
        assert_eq!(
            line(&status, 24).split_whitespace().collect::<Vec<_>>(),
            ["WORK", "2w", "41m", "$4.12"]
        );
    }

    #[test]
    fn one_unread_keeps_mail_at_every_form() {
        let status = Status {
            unread: 1,
            ..status()
        };
        assert!(line(&status, 200).contains("📬 1 unread"));
        assert!(line(&status, 30).contains("📬 1"));
        assert!(line(&status, 13).contains("📬 1"));
    }

    #[test]
    fn workers_and_watches_are_absent_when_empty() {
        let none = Status {
            workers: Vec::new(),
            ..status()
        };
        let all = line(&none, 200);
        assert!(!all.contains("worker") && !all.contains("watch"));
    }

    #[test]
    fn short_worker_forms_leave_out_gone_workers() {
        let mut status = status();
        status.workers[0].state = RowState::Gone;
        assert_eq!(
            workers_variants(&status),
            [
                "workers GUZ-416 gone, GUZ-417 question",
                "workers GUZ-417",
                "1 workers",
                "1w"
            ]
        );
        status.workers[1].state = RowState::Gone;
        assert_eq!(
            workers_variants(&status),
            ["workers GUZ-416 gone, GUZ-417 gone"]
        );
    }

    #[test]
    fn cost_is_absent_without_a_session_cost() {
        let status = Status {
            process: Some(ProcessCell {
                cost: None,
                ..process()
            }),
            ..status()
        };
        assert!(line(&status, 200).contains("cache 41m"));
        assert!(!line(&status, 200).contains('$'));
        assert!(!line(&Status::default(), 200).contains("cache"));
    }

    #[test]
    fn segment_kinds_run_in_display_order_on_the_right() {
        let all = segments(&with_process(), &context());
        let right: Vec<Kind> = all
            .iter()
            .filter(|s| s.side == Side::Right)
            .map(|s| s.kind)
            .collect();
        assert_eq!(
            right,
            [
                Kind::Workers,
                Kind::Process(Mode::Inbox),
                Kind::Cost(Mode::Inbox)
            ]
        );
        assert_eq!(all[0].kind, Kind::Mode(Mode::Inbox));
        assert_eq!(all[0].priority, 0);
    }

    #[test]
    fn one_scheduled_task_shows_its_id_and_time() {
        assert_eq!(
            schedule_variants(&with_schedule(1).schedule),
            ["sched job1 01:30", "1 scheduled", "S1"]
        );
    }

    #[test]
    fn several_scheduled_tasks_show_a_count() {
        assert_eq!(
            schedule_variants(&with_schedule(3).schedule),
            ["3 scheduled", "S3"]
        );
        assert!(schedule_variants(&[]).is_empty());
    }

    #[test]
    fn schedule_cell_is_absent_without_armed_tasks() {
        assert!(!line(&with_watches(), 200).contains("sched"));
    }

    #[test]
    fn schedule_cell_sits_after_watches_and_priorities_are_distinct() {
        let all = segments(&with_schedule(1), &named_context());
        let priority = |kind| all.iter().find(|s| s.kind == kind).unwrap().priority;
        assert!(priority(Kind::Watches) < priority(Kind::Schedule));
        assert!(priority(Kind::Name) < priority(Kind::Mail(Mode::Inbox)));
        let mut priorities: Vec<u8> = all.iter().map(|s| s.priority).collect();
        priorities.sort_unstable();
        priorities.dedup();
        assert_eq!(priorities.len(), all.len());
    }

    #[test]
    fn schedule_cell_shows_in_the_long_form_and_fits_at_80_columns() {
        let status = with_schedule(1);
        assert!(line(&status, 200).contains("sched job1 01:30"));
        let shown = line(&status, 80);
        assert!(shown.width() <= 80, "{shown}");
        assert!(shown.contains("job1") || shown.contains("scheduled") || shown.contains("S1"));
    }

    #[test]
    fn a_later_day_marker_shows_in_the_long_form_and_fits_at_80_columns() {
        let mut status = with_schedule(1);
        status.schedule[0].time = "01:30+1d".into();
        assert!(line(&status, 200).contains("sched job1 01:30+1d"));
        let shown = line(&status, 80);
        assert!(shown.width() <= 80, "{shown}");
        assert!(shown.contains("job1") || shown.contains("scheduled") || shown.contains("S1"));
    }

    #[test]
    fn empty_name_has_no_name_segment() {
        let all = segments(&status(), &Context::default());
        assert!(all.iter().all(|s| s.kind != Kind::Name));
    }

    #[test]
    fn name_has_one_variant_and_the_second_priority() {
        let all = segments(
            &status(),
            &Context {
                name: "chat".into(),
                ..Context::default()
            },
        );
        let name = all.iter().find(|s| s.kind == Kind::Name).unwrap();
        assert_eq!(name.variants, ["chat"]);
        assert_eq!(name.priority, 1);
    }

    #[test]
    fn main_chat_has_no_thread_segment() {
        let all = segments(&status(), &named_context());
        assert!(all.iter().all(|s| s.kind != Kind::Thread));
    }

    #[test]
    fn thread_has_a_long_and_a_compact_form() {
        let all = segments(&status(), &threaded_context());
        let thread = all.iter().find(|s| s.kind == Kind::Thread).unwrap();
        assert_eq!(thread.variants, ["thread t1", "⑂ t1"]);
        assert_eq!(thread.side, Side::Left);
    }

    #[test]
    fn thread_sits_right_after_the_name_and_drops_just_before_it() {
        let all = segments(&with_process(), &threaded_context());
        let at = |kind| all.iter().position(|s| s.kind == kind).unwrap();
        assert_eq!(at(Kind::Thread), at(Kind::Name) + 1);
        let priority = |kind| all[at(kind)].priority;
        assert!(priority(Kind::Name) < priority(Kind::Thread));
        assert!(priority(Kind::Thread) < priority(Kind::Mail(Mode::Inbox)));
    }

    #[test]
    fn thread_keeps_priorities_distinct() {
        let all = segments(&with_schedule(1), &threaded_context());
        let mut priorities: Vec<u8> = all.iter().map(|s| s.priority).collect();
        priorities.sort_unstable();
        priorities.dedup();
        assert_eq!(priorities.len(), all.len());
    }

    #[test]
    fn name_sits_right_after_the_mode_segment() {
        let status = with_process();
        let all = segments(&status, &named_context());
        assert_eq!(all[0].kind, Kind::Mode(Mode::Inbox));
        assert_eq!(all[1].kind, Kind::Name);
        assert_eq!(all[1].side, Side::Left);
        let shown = text(&bar(&status, &named_context(), 200, Separator::Block));
        assert!(
            shown.starts_with(" INBOX  ralph-chat  📬 2 unread"),
            "{shown}"
        );
    }

    #[test]
    fn model_variants_strip_claude_prefix_and_keep_alias() {
        assert_eq!(
            model_variants(Some("claude-haiku-4-5"), Some("haiku")),
            ["claude-haiku-4-5", "haiku-4-5", "haiku"]
        );
        assert_eq!(
            model_variants(Some("claude-haiku-4-5"), Some("haiku-4-5")),
            ["claude-haiku-4-5", "haiku-4-5"]
        );
        assert_eq!(model_variants(Some("gpt-x"), None), ["gpt-x"]);
    }

    #[test]
    fn model_variants_alias_only_before_first_turn() {
        assert_eq!(model_variants(None, Some("haiku")), ["haiku"]);
    }

    #[test]
    fn model_variants_empty_when_unknown() {
        assert!(model_variants(None, None).is_empty());
        assert!(model_variants(Some(" "), Some("")).is_empty());
    }

    #[test]
    fn segments_omit_model_when_unknown() {
        let all = segments(&status(), &threaded_context());
        assert!(all.iter().all(|s| s.kind != Kind::Model));
    }

    #[test]
    fn model_sits_after_thread_before_queue() {
        let status = Status {
            queue: Some(QueueCell {
                running: true,
                count: 1,
                held: false,
            }),
            ..with_process()
        };
        let all = segments(&status, &modeled_context());
        let at = |kind| all.iter().position(|s| s.kind == kind).unwrap();
        assert_eq!(at(Kind::Model), at(Kind::Thread) + 1);
        assert_eq!(at(Kind::Queue(Mode::Inbox)), at(Kind::Model) + 1);
        let model = &all[at(Kind::Model)];
        assert_eq!((model.priority, model.side), (3, Side::Left));
        let shown = text(&bar(&status, &modeled_context(), 200, Separator::Bar));
        assert!(
            shown.starts_with(" INBOX │ ralph-chat │ thread t1 │ claude-haiku-4-5 │"),
            "{shown}"
        );
    }

    #[test]
    fn shifted_priorities_stay_in_display_order() {
        let status = Status {
            queue: Some(QueueCell {
                running: true,
                count: 1,
                held: false,
            }),
            ..with_schedule(1)
        };
        let all = segments(&status, &modeled_context());
        let priority = |kind| all.iter().find(|s| s.kind == kind).unwrap().priority;
        assert_eq!(
            [
                priority(Kind::Queue(Mode::Inbox)),
                priority(Kind::Mail(Mode::Inbox)),
                priority(Kind::Process(Mode::Inbox)),
                priority(Kind::Cost(Mode::Inbox)),
                priority(Kind::Workers),
                priority(Kind::Watches),
                priority(Kind::Schedule),
            ],
            [4, 5, 6, 7, 8, 9, 10]
        );
        let mut priorities: Vec<u8> = all.iter().map(|s| s.priority).collect();
        priorities.sort_unstable();
        priorities.dedup();
        assert_eq!(priorities.len(), all.len());
    }

    #[test]
    fn stage_count_is_hidden_at_zero_and_shown_at_three() {
        assert!(!line(&status(), 200).contains("stage"));
        let counted = Status {
            stage: 3,
            ..with_schedule(1)
        };
        assert!(line(&counted, 200).contains("stage 3"));
    }

    #[test]
    fn stage_count_drops_before_any_other_right_segment() {
        let counted = Status {
            stage: 3,
            ..with_schedule(1)
        };
        let all = segments(&counted, &context());
        for width in 1..=200 {
            let kinds: Vec<Kind> = layout(&all, width, Separator::Block)
                .iter()
                .map(|placed| all[placed.segment].kind)
                .collect();
            if kinds.contains(&Kind::Stage) {
                assert!(kinds.contains(&Kind::Schedule), "{width}: {kinds:?}");
            }
        }
    }

    fn muted(until: Option<&str>) -> Context {
        Context {
            mute: Some(MuteMarker {
                scope: MuteScope::All,
                until: until.and_then(|clock| NaiveTime::parse_from_str(clock, "%H:%M").ok()),
            }),
            ..named_context()
        }
    }

    fn kinds_at(all: &[Segment], width: usize) -> Vec<Kind> {
        layout(all, width, Separator::Block)
            .iter()
            .map(|placed| all[placed.segment].kind)
            .collect()
    }

    #[test]
    fn the_mute_marker_sits_right_with_the_top_priority() {
        let all = segments(&status(), &muted(Some("14:30")));
        let mute = all.iter().find(|s| s.kind == Kind::Mute).unwrap();
        assert_eq!(mute.variants, ["muted until 14:30", "muted"]);
        assert_eq!((mute.priority, mute.side), (12, Side::Right));
        assert!(text(&bar(&status(), &muted(None), 200, Separator::Block)).contains("muted"));
    }

    #[test]
    fn no_mute_has_no_marker() {
        let all = segments(&with_process(), &named_context());
        assert!(all.iter().all(|s| s.kind != Kind::Mute));
    }

    #[test]
    fn the_mute_marker_drops_before_every_other_segment() {
        let full = Status {
            stage: 3,
            ..with_schedule(1)
        };
        let all = segments(&full, &muted(Some("14:30")));
        let every = kinds_at(&all, 400);
        assert!(every.contains(&Kind::Mute));
        for width in 1..=400 {
            let kinds = kinds_at(&all, width);
            if kinds.len() < every.len() {
                assert!(!kinds.contains(&Kind::Mute), "{width}: {kinds:?}");
            }
        }
    }

    #[test]
    fn a_timed_marker_shortens_before_it_drops() {
        let all = segments(&with_schedule(1), &muted(Some("14:30")));
        let short = (1..=400).find(|width| {
            let shown = text(&bar(
                &with_schedule(1),
                &muted(Some("14:30")),
                *width,
                Separator::Block,
            ));
            shown.contains("muted") && !shown.contains("until")
        });
        assert!(short.is_some());
        assert!(kinds_at(&all, 400).contains(&Kind::Mute));
    }
}
