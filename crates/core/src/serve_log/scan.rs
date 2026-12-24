use super::*;

fn row(scope: Scope, event: ServeEvent<'_>) -> Line {
    log_line(NaiveTime::MIN, &scope, &event, Columns(100))
}

fn has(line: &Line, text: &str, tone: Tone) -> bool {
    line.0
        .iter()
        .any(|p| p.text.contains(text) && p.tone == tone)
}

#[test]
fn row_tones_and_columns() {
    let session = SessionKey::Main;
    let main = || Scope::Session(session.clone());
    let start = row(
        main(),
        ServeEvent::TurnStarted(&session, PromptDetail::Preview("hello")),
    );
    let reply = row(
        main(),
        ServeEvent::TurnEnded(&session, TurnEnd::Replied, Duration::from_secs(64)),
    );
    let nap = row(main(), ServeEvent::NapStarted);
    let left = row(
        Scope::Client(ClientNo(2)),
        ServeEvent::Client(ClientEvent::Left),
    );
    assert_eq!(start.plain(), "00:00:00  ▶  main      hello");
    assert_eq!(reply.plain(), "00:00:00  ✓  main      replied · 1m 04s");
    assert_eq!(nap.plain(), "00:00:00  ☾  main      nap started");
    assert_eq!(left.plain(), "00:00:00  ●  client 2  left");
    assert!(has(&start, "00:00:00", Tone::Dim));
    assert!(has(&start, "▶", Tone::Active));
    assert!(has(&start, "main", Tone::Title));
    assert!(has(&start, "hello", Tone::Plain));
    assert!(has(&reply, "replied", Tone::Done));
    assert!(has(&reply, "✓", Tone::Done));
    assert!(nap.0.iter().chain(&left.0).all(|p| p.tone == Tone::Dim));
}

#[test]
fn rounded_durations() {
    for (ms, suffix) in [
        (22_500, "23s"),
        (59_499, "59s"),
        (59_500, "1m 00s"),
        (64_001, "1m 04s"),
    ] {
        let nap = row(
            Scope::Session(SessionKey::Main),
            ServeEvent::NapEnded(Duration::from_millis(ms)),
        );
        assert!(
            nap.plain().ends_with(&format!("nap ended · {suffix}")),
            "{nap:?}"
        );
    }
}

#[test]
fn real_failure_and_refusal() {
    let failed = row(Scope::Serve, ServeEvent::Failed(Failure::Close));
    let refused = row(
        Scope::Client(ClientNo(1)),
        ServeEvent::Client(ClientEvent::Refused),
    );
    assert!(has(&failed, "failed", Tone::Failed));
    assert!(has(&refused, "refused", Tone::Warning));
    assert!(has(&failed, "00:00:00", Tone::Dim));
    assert!(has(&refused, "00:00:00", Tone::Dim));
}

#[test]
fn narrow_turn_cleans_controls() {
    let session = SessionKey::Main;
    let event =
        ServeEvent::TurnStarted(&session, PromptDetail::Preview("hello\n\t\u{1b}界\u{2028}"));
    for w in 0..=80 {
        let text = log_line(
            NaiveTime::MIN,
            &Scope::Session(session.clone()),
            &event,
            Columns(w),
        )
        .plain();
        assert!(text.width() <= usize::from(w));
        assert!(!text.chars().any(char::is_control));
        assert!(!text.contains('\u{2028}'));
    }
}

#[test]
fn idle_remote_and_replay_are_visible() {
    for (transport, arrival, mode, expected) in [
        (
            Transport::Tcp,
            Arrival::Joined,
            Detail::Events,
            "joined · tcp",
        ),
        (
            Transport::Unix,
            Arrival::Reconnected,
            Detail::Events,
            "reconnected",
        ),
        (Transport::Unix, Arrival::Joined, Detail::Frames, "joined"),
    ] {
        let mut presence = Presence::new(transport);
        presence.arrival = arrival;
        let events = presence.finish(mode);
        let rows: Vec<_> = events
            .into_iter()
            .map(|e| row(Scope::Client(ClientNo(1)), ServeEvent::Client(e)).plain())
            .collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with(expected));
        assert!(rows[1].ends_with("left"));
    }
    assert!(Presence::new(Transport::Unix)
        .finish(Detail::Events)
        .is_empty());
}

#[test]
fn first_write_reason_survives_later_broken_pipes() {
    for first in [
        ErrorKind::WouldBlock,
        ErrorKind::TimedOut,
        ErrorKind::BrokenPipe,
        ErrorKind::ConnectionReset,
    ] {
        for second in [ErrorKind::BrokenPipe, ErrorKind::TimedOut] {
            let mut cut = FirstCut::default();
            let event = cut.record(first, None).unwrap();
            assert!(cut.record(second, None).is_none());
            assert!(cut.record(ErrorKind::BrokenPipe, None).is_none());
            let line = row(Scope::Client(ClientNo(1)), ServeEvent::Client(event));
            let reason = if matches!(first, ErrorKind::WouldBlock | ErrorKind::TimedOut) {
                "took nothing for 2 seconds"
            } else {
                "client gone"
            };
            assert!(has(&line, reason, Tone::Warning));
            assert!(!line.0.iter().any(|part| part.tone == Tone::Failed));
        }
    }
}

#[test]
fn only_concurrent_prompts_identify_the_sender() {
    let key = SessionKey::Main;
    for count in 0..=2 {
        let scope = turn_scope(&key, ClientNo(9), count);
        let start = row(
            scope,
            ServeEvent::TurnStarted(&key, PromptDetail::Preview("hello")),
        );
        let end = row(
            turn_scope(&key, ClientNo(9), count),
            ServeEvent::TurnEnded(&key, TurnEnd::Replied, Duration::ZERO),
        );
        for text in [start.plain(), end.plain()] {
            assert!(text.contains("  main      "));
            assert_eq!(text.contains("client 9"), count > 1);
        }
    }
}

#[test]
fn discovery_and_replay_preserve_the_pane_role() {
    for steps in [
        vec![Activity::Discover, Activity::Replay],
        vec![Activity::Replay, Activity::Discover],
    ] {
        let mut presence = Presence::new(Transport::Unix);
        for step in steps {
            assert!(presence.observe(step).is_none());
        }
        let arrival = presence
            .observe(Activity::Paired(PairRole::Output, Arrival::Joined))
            .unwrap();
        assert!(matches!(
            arrival,
            ClientEvent::Connected(Arrival::Reconnected, Endpoint::Pane(PairRole::Output))
        ));
        assert!(presence.observe(Activity::Act).is_none());
        assert!(matches!(
            presence.finish(Detail::Frames).as_slice(),
            [ClientEvent::Left]
        ));
    }
}

#[test]
fn a_switch_warning_stays_visible_and_distinct_from_a_cut() {
    let warning = ServeEvent::Warned("cannot hand over thread");
    assert!(matches!(severity(&warning), Severity::Warning));
    let line = row(Scope::Session(SessionKey::Main), warning);
    assert!(has(&line, "cannot hand over thread", Tone::Warning));
    assert!(CutReason::peer(ErrorKind::InvalidData).is_none());
}

#[test]
fn review_2263_thread_names_respect_width() {
    for name in ["sendit-1478", "sendit-1479"] {
        let key = SessionKey::Thread(crate::chat_thread::ThreadId::parse(name).unwrap());
        let scope = Scope::Session(key.clone());
        let event = ServeEvent::TurnStarted(&key, PromptDetail::Preview("hello"));
        for width in [u16::MAX, 67] {
            let text = log_line(NaiveTime::MIN, &scope, &event, Columns(width)).plain();
            assert!(text.contains(name), "{text}");
        }
        let text = log_line(NaiveTime::MIN, &scope, &event, Columns(66)).plain();
        assert!(text.contains("sendit-1…"), "{text}");
    }
}
