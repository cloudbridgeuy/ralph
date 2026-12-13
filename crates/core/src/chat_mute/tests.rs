use super::*;
use crate::inbox_alert::UnknownFocus;
use chrono::{Duration as ChronoDuration, FixedOffset};

fn zone() -> FixedOffset {
    FixedOffset::east_opt(3600).unwrap()
}

fn now() -> DateTime<Utc> {
    "2026-12-12T13:00:00Z".parse().unwrap()
}

fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

fn config(sound: bool, notification: bool) -> AlertConfig {
    AlertConfig {
        sound,
        notification,
        unknown_focus: UnknownFocus::Alert,
        terminal_status: None,
    }
}

fn timed(scope: MuteScope, end: &str) -> Mute {
    Mute {
        scope,
        end: MuteEnd::At(at(end)),
    }
}

fn open(scope: MuteScope) -> Mute {
    Mute {
        scope,
        end: MuteEnd::Never,
    }
}

fn parts(config: AlertConfig) -> (bool, bool) {
    (config.sound, config.notification)
}

fn time(text: &str) -> NaiveTime {
    NaiveTime::parse_from_str(text, "%H:%M").unwrap()
}

fn start(scope: MuteScope, span: MuteSpan) -> MuteCommand {
    MuteCommand::Start { scope, span }
}

fn apply_now(command: MuteCommand, mute: Option<Mute>) -> Applied {
    apply(command, &config(true, true), mute, now(), &zone())
}

#[test]
fn a_mute_silences_sound_and_notification() {
    let mute = Some(open(MuteScope::All));
    assert_eq!(
        parts(effective(&config(true, true), mute, now())),
        (false, false)
    );
}

#[test]
fn a_sound_mute_keeps_the_notification() {
    let mute = Some(open(MuteScope::Sound));
    assert_eq!(
        parts(effective(&config(true, true), mute, now())),
        (false, true)
    );
}

#[test]
fn no_mute_keeps_the_config() {
    for (sound, notification) in [(true, true), (true, false), (false, true), (false, false)] {
        let config = config(sound, notification);
        assert_eq!(effective(&config, None, now()), config);
    }
}

#[test]
fn a_mute_never_enables_a_config_off_alert() {
    for scope in [MuteScope::All, MuteScope::Sound] {
        for (sound, notification) in [(false, false), (false, true), (true, false)] {
            let after = effective(&config(sound, notification), Some(open(scope)), now());
            assert!(!after.sound || sound, "{scope:?} enabled sound");
            assert!(
                !after.notification || notification,
                "{scope:?} enabled notification"
            );
        }
    }
}

#[test]
fn a_mute_keeps_focus_and_terminal_settings() {
    let base = AlertConfig {
        unknown_focus: UnknownFocus::Silent,
        ..config(true, true)
    };
    let after = effective(&base, Some(open(MuteScope::All)), now());
    assert_eq!(after.unknown_focus, UnknownFocus::Silent);
    assert_eq!(after.terminal_status, None);
}

#[test]
fn a_mute_holds_one_second_before_its_end() {
    let mute = Some(timed(MuteScope::All, "2026-12-12T13:30:00Z"));
    let before = at("2026-12-12T13:29:59Z");
    assert_eq!(live(mute, before), mute);
    assert_eq!(
        parts(effective(&config(true, true), mute, before)),
        (false, false)
    );
    assert!(!lapsed(mute, before));
}

#[test]
fn a_mute_ends_exactly_at_its_end() {
    let mute = Some(timed(MuteScope::All, "2026-12-12T13:30:00Z"));
    let end = at("2026-12-12T13:30:00Z");
    assert_eq!(live(mute, end), None);
    assert_eq!(
        parts(effective(&config(true, true), mute, end)),
        (true, true)
    );
    assert!(lapsed(mute, end));
}

#[test]
fn a_mute_stays_ended_after_its_end() {
    let mute = Some(timed(MuteScope::Sound, "2026-12-12T13:30:00Z"));
    let after = at("2026-12-12T13:30:01Z");
    assert_eq!(live(mute, after), None);
    assert_eq!(
        parts(effective(&config(true, true), mute, after)),
        (true, true)
    );
    assert!(lapsed(mute, after));
}

#[test]
fn an_open_mute_never_lapses() {
    let mute = Some(open(MuteScope::All));
    assert_eq!(live(mute, at("2099-01-01T00:00:00Z")), mute);
    assert!(!lapsed(mute, now()));
    assert!(!lapsed(None, now()));
}

#[test]
fn mute_args_parse_every_form() {
    let cases = [
        ("", start(MuteScope::All, MuteSpan::Open)),
        ("  ", start(MuteScope::All, MuteSpan::Open)),
        (
            " 30m",
            start(MuteScope::All, MuteSpan::For(Duration::from_secs(1800))),
        ),
        (
            " 1h30m",
            start(MuteScope::All, MuteSpan::For(Duration::from_secs(5400))),
        ),
        (
            " until 14:30",
            start(MuteScope::All, MuteSpan::Until(time("14:30"))),
        ),
        (" sound", start(MuteScope::Sound, MuteSpan::Open)),
        (
            " sound 2h",
            start(MuteScope::Sound, MuteSpan::For(Duration::from_secs(7200))),
        ),
        (
            " sound until 01:30",
            start(MuteScope::Sound, MuteSpan::Until(time("01:30"))),
        ),
        (" status", MuteCommand::Status),
    ];
    for (args, want) in cases {
        assert_eq!(parse_mute_args(args), want, "{args:?}");
    }
}

#[test]
fn bad_mute_args_refuse_with_usage() {
    for args in [
        " 0m",
        " 5x",
        " 30",
        " until",
        " until 25:00",
        " until 2pm",
        " until 14:30 extra",
        " status now",
        " sound sound",
        " 30m 2h",
        " loud",
    ] {
        match parse_mute_args(args) {
            MuteCommand::Refused(text) => assert!(text.contains(MUTE_USAGE), "{args:?}: {text}"),
            other => panic!("{args:?} parsed as {other:?}"),
        }
    }
}

#[test]
fn unmute_takes_no_args() {
    assert_eq!(parse_unmute_args(""), MuteCommand::Stop);
    assert_eq!(parse_unmute_args("  "), MuteCommand::Stop);
    assert!(
        matches!(parse_unmute_args(" 30m"), MuteCommand::Refused(text) if text.contains(MUTE_USAGE))
    );
}

#[test]
fn a_duration_mute_ends_after_it() {
    let mute = begin(
        MuteScope::All,
        MuteSpan::For(Duration::from_secs(1800)),
        now(),
        &zone(),
    );
    assert_eq!(mute, Ok(timed(MuteScope::All, "2026-12-12T13:30:00Z")));
}

#[test]
fn an_open_mute_has_no_end() {
    let mute = begin(MuteScope::Sound, MuteSpan::Open, now(), &zone());
    assert_eq!(mute, Ok(open(MuteScope::Sound)));
}

#[test]
fn a_huge_duration_refuses() {
    let span = MuteSpan::For(Duration::from_secs(u64::MAX));
    assert!(begin(MuteScope::All, span, now(), &zone()).is_err());
}

#[test]
fn until_a_later_time_lands_today() {
    let mute = begin(
        MuteScope::All,
        MuteSpan::Until(time("14:30")),
        now(),
        &zone(),
    );
    assert_eq!(mute, Ok(timed(MuteScope::All, "2026-12-12T13:30:00Z")));
}

#[test]
fn until_now_rolls_to_tomorrow() {
    let mute = begin(
        MuteScope::All,
        MuteSpan::Until(time("14:00")),
        now(),
        &zone(),
    );
    assert_eq!(mute, Ok(timed(MuteScope::All, "2026-12-13T13:00:00Z")));
}

#[test]
fn until_a_past_time_rolls_to_tomorrow() {
    let mute = begin(
        MuteScope::Sound,
        MuteSpan::Until(time("13:59")),
        now(),
        &zone(),
    );
    assert_eq!(mute, Ok(timed(MuteScope::Sound, "2026-12-13T12:59:00Z")));
}

#[test]
fn until_past_midnight_lands_tomorrow() {
    let late = at("2026-12-12T22:30:00Z");
    let mute = begin(
        MuteScope::All,
        MuteSpan::Until(time("01:30")),
        late,
        &zone(),
    );
    assert_eq!(mute, Ok(timed(MuteScope::All, "2026-12-13T00:30:00Z")));
}

#[test]
fn starting_a_mute_replaces_the_old_one() {
    let old = Some(open(MuteScope::Sound));
    let applied = apply_now(
        start(MuteScope::All, MuteSpan::For(Duration::from_secs(1800))),
        old,
    );
    assert_eq!(
        applied,
        Applied {
            mute: Some(timed(MuteScope::All, "2026-12-12T13:30:00Z")),
            reply: "Muted until 14:30.".into(),
        }
    );
}

#[test]
fn start_replies_name_the_scope_and_end() {
    let cases = [
        (
            start(MuteScope::All, MuteSpan::Open),
            "Muted; /unmute to end it.",
        ),
        (
            start(MuteScope::Sound, MuteSpan::Open),
            "Sound muted; /unmute to end it.",
        ),
        (
            start(MuteScope::Sound, MuteSpan::For(Duration::from_secs(7200))),
            "Sound muted until 16:00.",
        ),
        (
            start(MuteScope::All, MuteSpan::Until(time("14:00"))),
            "Muted until 14:00 tomorrow.",
        ),
        (
            start(
                MuteScope::All,
                MuteSpan::For(Duration::from_secs(72 * 3600)),
            ),
            "Muted until 2026-12-15 14:00.",
        ),
    ];
    for (command, reply) in cases {
        assert_eq!(apply_now(command, None).reply, reply);
    }
}

#[test]
fn unmute_clears_a_live_mute() {
    let applied = apply_now(MuteCommand::Stop, Some(open(MuteScope::All)));
    assert_eq!(applied.mute, None);
    assert_eq!(applied.reply, "Unmuted.");
}

#[test]
fn unmute_without_a_mute_says_so() {
    for mute in [None, Some(timed(MuteScope::All, "2026-12-12T12:00:00Z"))] {
        let applied = apply_now(MuteCommand::Stop, mute);
        assert_eq!(applied.mute, None);
        assert_eq!(applied.reply, "Not muted.");
    }
}

#[test]
fn a_refused_command_keeps_the_mute() {
    let mute = Some(open(MuteScope::Sound));
    let applied = apply_now(MuteCommand::Refused("bad".into()), mute);
    assert_eq!(
        applied,
        Applied {
            mute,
            reply: "bad".into()
        }
    );
}

#[test]
fn status_names_the_mute_and_each_part() {
    let mute = Some(timed(MuteScope::Sound, "2026-12-12T13:30:00Z"));
    assert_eq!(
        apply_now(MuteCommand::Status, mute),
        Applied {
            mute,
            reply: "Sound muted until 14:30. Sound: muted. Notification: on.".into(),
        }
    );
    assert_eq!(
        apply_now(MuteCommand::Status, None).reply,
        "Not muted. Sound: on. Notification: on."
    );
}

#[test]
fn status_shows_config_off_over_a_mute() {
    let text = status_text(
        &config(false, true),
        Some(open(MuteScope::All)),
        MuteSurface::Chat,
        now(),
        &zone(),
    );
    assert_eq!(
        text,
        "Muted; /unmute to end it. Sound: off (config or flag). Notification: muted."
    );
}

#[test]
fn status_drops_a_lapsed_mute() {
    let mute = Some(timed(MuteScope::All, "2026-12-12T12:00:00Z"));
    let applied = apply_now(MuteCommand::Status, mute);
    assert_eq!(applied.mute, None);
    assert_eq!(applied.reply, "Not muted. Sound: on. Notification: on.");
}

#[test]
fn the_marker_shows_the_local_end_time() {
    let mute = Some(timed(MuteScope::All, "2026-12-12T13:30:00Z"));
    assert_eq!(
        marker(mute, now(), &zone()),
        Some(MuteMarker {
            scope: MuteScope::All,
            until: Some(time("14:30")),
        })
    );
}

#[test]
fn the_marker_goes_with_the_mute() {
    let lapsed = Some(timed(MuteScope::All, "2026-12-12T13:00:00Z"));
    assert_eq!(marker(lapsed, now(), &zone()), None);
    assert_eq!(marker(None, now(), &zone()), None);
    assert_eq!(
        marker(Some(open(MuteScope::Sound)), now(), &zone()),
        Some(MuteMarker {
            scope: MuteScope::Sound,
            until: None,
        })
    );
}

#[test]
fn marker_variants_shorten_to_one_word() {
    let cases = [
        (
            MuteScope::All,
            Some(time("14:30")),
            vec!["muted until 14:30", "muted"],
        ),
        (MuteScope::All, None, vec!["muted"]),
        (
            MuteScope::Sound,
            Some(time("09:05")),
            vec!["sound off until 09:05", "sound off"],
        ),
        (MuteScope::Sound, None, vec!["sound off"]),
    ];
    for (scope, until, want) in cases {
        assert_eq!(MuteMarker { scope, until }.variants(), want);
    }
}

#[test]
fn a_fixed_zone_shifts_the_end_time() {
    let mute = begin(
        MuteScope::All,
        MuteSpan::Until(time("14:30")),
        now(),
        &FixedOffset::west_opt(5 * 3600).unwrap(),
    );
    let want = now() + ChronoDuration::hours(6) + ChronoDuration::minutes(30);
    assert_eq!(
        mute,
        Ok(Mute {
            scope: MuteScope::All,
            end: MuteEnd::At(want)
        })
    );
}

#[test]
fn encoded_mutes_restore_to_the_same_mute() {
    for mute in [
        open(MuteScope::All),
        open(MuteScope::Sound),
        timed(MuteScope::All, "2026-12-12T14:30:00Z"),
        timed(MuteScope::Sound, "2026-12-13T08:00:00Z"),
    ] {
        assert_eq!(restore(&encode(mute), now()), Restored::Live(mute));
    }
}

#[test]
fn encoded_mutes_use_the_documented_shape() {
    assert_eq!(encode(open(MuteScope::All)), "{\"scope\":\"all\"}\n");
    assert_eq!(
        encode(timed(MuteScope::Sound, "2026-12-12T14:30:00Z")),
        "{\"scope\":\"sound\",\"until\":\"2026-12-12T14:30:00Z\"}\n"
    );
}

#[test]
fn a_lapsed_file_restores_as_lapsed() {
    let text = "{\"scope\":\"all\",\"until\":\"2026-12-12T13:00:00Z\"}";
    assert_eq!(restore(text, now()), Restored::Lapsed);
}

#[test]
fn bad_json_restores_as_unreadable() {
    for text in [
        "",
        "not json",
        "{\"scope\":\"loud\"}",
        "{\"until\":\"2026-12-12T14:30:00Z\"}",
    ] {
        assert!(
            matches!(restore(text, now()), Restored::Unreadable(_)),
            "{text}"
        );
    }
}

#[test]
fn unknown_fields_are_ignored() {
    let text = "{\"scope\":\"sound\",\"by\":\"cli\"}";
    assert_eq!(restore(text, now()), Restored::Live(open(MuteScope::Sound)));
}

#[test]
fn persist_writes_only_a_changed_mute() {
    let first = open(MuteScope::All);
    let second = open(MuteScope::Sound);
    assert_eq!(persist(None, None), Persist::Keep);
    assert_eq!(persist(Some(first), Some(first)), Persist::Keep);
    assert_eq!(persist(None, Some(first)), Persist::Write(first));
    assert_eq!(persist(Some(first), Some(second)), Persist::Write(second));
}

#[test]
fn persist_removes_when_the_mute_ends() {
    assert_eq!(persist(Some(open(MuteScope::All)), None), Persist::Remove);
}

#[test]
fn mute_path_uses_the_root_store_for_a_thread() {
    let root = std::path::Path::new("/repo/.ralph");
    assert_eq!(mute_path(root), root.join(MUTE_FILE));
    assert_eq!(mute_path(&root.join("threads/t3")), root.join(MUTE_FILE));
}

#[test]
fn summary_says_none_without_a_mute() {
    assert_eq!(
        mute_summary(&config(true, true), None, now(), &zone()),
        "mute: none"
    );
}

#[test]
fn summary_shows_config_off_over_a_runtime_mute() {
    let mute = Some(open(MuteScope::All));
    assert_eq!(
        mute_summary(&config(false, true), mute, now(), &zone()),
        "mute: sound off [config], notification muted [runtime]"
    );
}

#[test]
fn summary_names_the_runtime_end() {
    let mute = Some(timed(MuteScope::Sound, "2026-12-12T13:30:00Z"));
    assert_eq!(
        mute_summary(&config(true, true), mute, now(), &zone()),
        "mute: sound muted [runtime until 14:30], notification on [config]"
    );
}

#[test]
fn summary_ignores_a_lapsed_mute() {
    let mute = Some(timed(MuteScope::All, "2026-12-12T13:00:00Z"));
    assert_eq!(
        mute_summary(&config(true, false), mute, now(), &zone()),
        "mute: sound on [config], notification off [config]"
    );
}

fn cli(words: &[&str], sound: bool) -> Result<MuteAction, MuteError> {
    parse_cli_mute(words, sound)
}

fn begin_action(scope: MuteScope, span: MuteSpan) -> MuteAction {
    MuteAction::Start { scope, span }
}

#[test]
fn cli_mute_words_map_to_actions() {
    let half_hour = MuteSpan::For(Duration::from_secs(1800));
    let until = MuteSpan::Until(time("14:30"));
    let cases: [(&[&str], bool, MuteAction); 11] = [
        (&[], false, begin_action(MuteScope::All, MuteSpan::Open)),
        (&[], true, begin_action(MuteScope::Sound, MuteSpan::Open)),
        (&["on"], false, begin_action(MuteScope::All, MuteSpan::Open)),
        (
            &["on"],
            true,
            begin_action(MuteScope::Sound, MuteSpan::Open),
        ),
        (&["30m"], false, begin_action(MuteScope::All, half_hour)),
        (
            &["on", "30m"],
            true,
            begin_action(MuteScope::Sound, half_hour),
        ),
        (
            &["until", "14:30"],
            false,
            begin_action(MuteScope::All, until),
        ),
        (
            &["on", "until", "14:30"],
            true,
            begin_action(MuteScope::Sound, until),
        ),
        (&["off"], false, MuteAction::Stop),
        (&["status"], false, MuteAction::Status),
        (
            &["until", "14:30"],
            true,
            begin_action(MuteScope::Sound, until),
        ),
    ];
    for (words, sound, action) in cases {
        assert_eq!(cli(words, sound), Ok(action), "{words:?} sound={sound}");
    }
}

#[test]
fn cli_mute_errors_are_typed() {
    let cases: [(&[&str], bool, MuteError); 11] = [
        (&["off"], true, MuteError::SoundNeedsStart),
        (&["status"], true, MuteError::SoundNeedsStart),
        (&["sound"], false, MuteError::UseSoundFlag),
        (&["on", "sound"], false, MuteError::UseSoundFlag),
        (&["off", "now"], false, MuteError::ExtraWords("now".into())),
        (
            &["status", "a", "b"],
            false,
            MuteError::ExtraWords("a b".into()),
        ),
        (&["until"], false, MuteError::MissingUntilTime),
        (
            &["until", "25:00"],
            false,
            MuteError::BadClock("25:00".into()),
        ),
        (&["30x"], false, MuteError::BadDuration("30x".into())),
        (&["30m", "2h"], false, MuteError::NotAMute("30m 2h".into())),
        (&["on", "on"], false, MuteError::BadDuration("on".into())),
    ];
    for (words, sound, error) in cases {
        assert_eq!(cli(words, sound), Err(error), "{words:?} sound={sound}");
    }
}

#[test]
fn mute_errors_keep_the_chat_wording() {
    let cases = [
        (
            MuteError::MissingUntilTime,
            "until needs a time like 14:30.",
        ),
        (
            MuteError::BadClock("2pm".into()),
            "'2pm' is not a time like 14:30.",
        ),
        (
            MuteError::BadDuration("5x".into()),
            "'5x' is not a duration like 30m, 2h or 1h30m.",
        ),
        (MuteError::NotAMute("a b".into()), "'a b' is not a mute."),
        (MuteError::TooLong, "That mute is too long."),
        (
            MuteError::NoSuchClock(time("02:30")),
            "02:30 does not exist in the local time zone today or tomorrow.",
        ),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn decide_reports_a_huge_duration_as_too_long() {
    let span = MuteSpan::For(Duration::from_secs(u64::MAX));
    let decided = decide(begin_action(MuteScope::All, span), None, now(), &zone());
    assert_eq!(decided, Err(MuteError::TooLong));
}

#[test]
fn decide_names_each_outcome() {
    let live = Some(open(MuteScope::All));
    let lapsed = Some(timed(MuteScope::All, "2026-12-12T12:00:00Z"));
    let cases = [
        (
            begin_action(MuteScope::Sound, MuteSpan::Open),
            None,
            Some(open(MuteScope::Sound)),
            MuteOutcome::Started(open(MuteScope::Sound)),
        ),
        (MuteAction::Stop, live, None, MuteOutcome::Unmuted),
        (MuteAction::Stop, lapsed, None, MuteOutcome::AlreadyUnmuted),
        (MuteAction::Status, live, live, MuteOutcome::Status(live)),
        (MuteAction::Status, lapsed, None, MuteOutcome::Status(None)),
    ];
    for (action, before, mute, outcome) in cases {
        assert_eq!(
            decide(action, before, now(), &zone()),
            Ok(MuteDecision { mute, outcome })
        );
    }
}

fn shown(outcome: MuteOutcome, config: AlertConfig, surface: MuteSurface) -> String {
    format_outcome(&outcome, &config, surface, now(), &zone())
}

#[test]
fn chat_surface_replies_are_unchanged() {
    let all = open(MuteScope::All);
    let on = config(true, true);
    let cases = [
        (MuteOutcome::Started(all), on, "Muted; /unmute to end it."),
        (MuteOutcome::Unmuted, on, "Unmuted."),
        (MuteOutcome::AlreadyUnmuted, on, "Not muted."),
        (
            MuteOutcome::Status(Some(all)),
            config(false, true),
            "Muted; /unmute to end it. Sound: off (config or flag). Notification: muted.",
        ),
    ];
    for (outcome, config, text) in cases {
        assert_eq!(shown(outcome, config, MuteSurface::Chat), text);
    }
}

#[test]
fn cli_surface_names_ralph_mute_off_and_config() {
    let sound = open(MuteScope::Sound);
    let timed = timed(MuteScope::All, "2026-12-12T13:30:00Z");
    let on = config(true, true);
    let cases = [
        (
            MuteOutcome::Started(sound),
            on,
            "Sound muted; ralph mute off to end it.",
        ),
        (MuteOutcome::Started(timed), on, "Muted until 14:30."),
        (MuteOutcome::Unmuted, on, "Unmuted."),
        (
            MuteOutcome::Status(Some(sound)),
            config(true, false),
            "Sound muted; ralph mute off to end it. Sound: muted. Notification: off (config).",
        ),
        (
            MuteOutcome::Status(None),
            on,
            "Not muted. Sound: on. Notification: on.",
        ),
    ];
    for (outcome, config, text) in cases {
        assert_eq!(shown(outcome, config, MuteSurface::Cli), text);
    }
}
