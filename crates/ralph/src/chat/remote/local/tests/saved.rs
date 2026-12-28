use super::*;
use ralph_core::tour::BriefNotice;
use std::fs;

type Test = Result<(), Box<dyn Error>>;

fn complete() -> Vec<ServerMsg> {
    let mut frames = vec![tour_started(false)];
    frames.extend(chunked(&tour_bundle(BriefNotice::Used)));
    frames.push(tour_done());
    frames
}

fn saves(config: &Path) -> Vec<PathBuf> {
    fs::read_dir(config.join("tours"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

#[test]
fn late_cancel_saves_without_playing() {
    for cancel in [CtrlC::BeforeReply, CtrlC::OnUsage] {
        let result = tour_against(&complete(), cancel, Ok(()));
        assert!(result.played.is_empty());
        assert_eq!(saves(result.config.path()).len(), 1, "{}", result.output);
        assert!(result.output.contains("Saved locally · /tour open "));
    }
}

#[test]
fn skipped_source_never_reaches_disk() -> Test {
    let mut frames = complete();
    let notice = "Skipped .env: possible secret";
    if let Some(ServerMsg::TourDone { notices, .. }) = frames.last_mut() {
        notices.push(notice.into());
    }
    let result = tour_against(&frames, CtrlC::Never, Ok(()));
    let paths = saves(result.config.path());
    assert_eq!(paths.len(), 1, "no checked copy with skip notices");
    assert!(fs::read_to_string(paths[0].join("notices.json"))?.contains(notice));
    assert!(!fs::read_to_string(paths[0].join("bundle.json"))?.contains(".env"));
    let mut raw: serde_json::Value = serde_json::from_str(&tour_bundle(BriefNotice::Used))?;
    for (path, text) in [(".env", "sensitive"), ("extra", "password=private")] {
        let files = raw["evidence"]["files"]
            .as_array_mut()
            .ok_or("missing files")?;
        files.truncate(1);
        files.push(serde_json::json!({"path":path,"before":text,"after":null}));
        let mut unsafe_frames = vec![tour_started(false)];
        unsafe_frames.extend(chunked(&raw.to_string()));
        unsafe_frames.push(tour_done());
        let refused = tour_against(&unsafe_frames, CtrlC::Never, Ok(()));
        assert!(refused.played.is_empty());
        assert!(saves(refused.config.path()).is_empty());
        assert!(!refused.output.contains(text));
    }
    Ok(())
}

#[test]
fn only_complete_checked_results_publish() -> Test {
    use ralph_core::tour::saved::TourId;
    let frames = complete();
    for count in 0..=frames.len() {
        let result = tour_against(&frames[..count], CtrlC::Never, Ok(()));
        assert_eq!(result.sent, [tour_request()]);
        let records = saves(result.config.path());
        assert_eq!(records.len(), usize::from(count == frames.len()));
        if let Some(dir) = records.first() {
            let id = dir
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("missing id")?;
            assert_eq!(TourId::parse(id)?.to_string(), id);
        }
    }
    let mut invalid = complete();
    if let Some(ServerMsg::TourDone { notices, .. }) = invalid.last_mut() {
        notices.push("untrusted\nnotice".into());
    }
    let mut altered = tour_bundle(BriefNotice::Used);
    altered = altered.replacen("changed", "forged", 1);
    let mut wrong = vec![tour_started(false)];
    wrong.extend(chunked(&altered));
    wrong.push(tour_done());
    for frames in [invalid, wrong] {
        let result = tour_against(&frames, CtrlC::Never, Ok(()));
        assert!(result.played.is_empty());
        assert!(saves(result.config.path()).is_empty());
        assert_eq!(result.sent, [tour_request()]);
    }
    Ok(())
}

use crate::chat::editor::{completion_test_completer, ChatCompleter};
use crate::chat::remote::{editor::remote_completer, handle::handle_in};
use crate::chat::schedule::Keyboard;
use crate::chat::tour::store::{Publication, Recording, Store};
use ralph_core::tour::{
    saved::{ChatOrigin, TourId},
    CheckedBundle,
};
use std::io::Read;

fn seed(config: &Path, project: &Path) -> Result<TourId, Box<dyn Error>> {
    let mut found = None;
    Recording::prepare(
        Store::new(config),
        &WorkerId::parse("w1")?,
        ChatOrigin::local(project, None),
    )?
    .finish(
        &CheckedBundle::decode(&tour_bundle(BriefNotice::Used))?,
        &["Skipped private".into()],
        |status| {
            if let Publication::Saved(id) = status {
                found = Some(*id)
            }
        },
        |_| Ok(()),
    )?;
    found.ok_or_else(|| "save failed".into())
}

fn both() -> [ChatCompleter; 2] {
    let (session, _server) = pair_session(Duration::from_secs(2));
    [
        completion_test_completer(Arc::new(Mutex::new("w1"))),
        remote_completer(session.stream.clone(), session.target.clone(), None),
    ]
}

#[test]
fn tab_completes_local_ids_for_open_and_delete_in_both_clients() -> Test {
    let config = tempfile::tempdir()?;
    let id = seed(config.path(), Path::new("/first"))?.to_string();
    let cases = [
        ("/to", "/tour"),
        ("/tour o", "open"),
        ("/tour d", "delete"),
        ("/tour l", "list"),
        ("/tour s", "search"),
        ("/tour w", "worker"),
    ];
    let mut seen = Vec::new();
    for client in both() {
        for (line, value) in cases {
            let hits = client.suggest_in(line, line.len(), config.path())?;
            seen.push(hits.len() == 1 && hits[0].value == value);
        }
        for verb in ["open", "delete"] {
            for prefix in ["", &id[..8]] {
                let start = format!("/tour {verb} ");
                let line = format!("{start}{prefix}");
                let hits = client.suggest_in(&line, line.len(), config.path())?;
                seen.push(
                    hits.len() == 1
                        && hits[0].value == id
                        && hits[0].span.start == start.len()
                        && hits[0].span.end == line.len()
                        && hits[0].append_whitespace == (verb == "delete"),
                );
            }
        }
    }
    assert!(seen.iter().all(|ok| *ok), "{seen:?}");
    Ok(())
}

#[test]
fn only_delete_after_an_id_offers_yes() -> Test {
    let config = tempfile::tempdir()?;
    let id = seed(config.path(), Path::new("/first"))?;
    for client in both() {
        for (verb, prefix, expected) in [
            ("delete", "", true),
            ("delete", "--y", true),
            ("open", "--y", false),
            ("delete", "--x", false),
        ] {
            let line = format!("/tour {verb} {id} {prefix}");
            let hits = client.suggest_in(&line, line.len(), config.path())?;
            assert_eq!(
                hits.iter().map(|s| s.value.as_str()).collect::<Vec<_>>(),
                if expected { vec!["--yes"] } else { vec![] }
            );
        }
        let line = "/tour delete abc --";
        assert!(client
            .suggest_in(line, line.len(), config.path())?
            .is_empty());
    }
    Ok(())
}

#[test]
fn terminal_forms_stop_completion() -> Test {
    let config = tempfile::tempdir()?;
    let id = seed(config.path(), Path::new("/first"))?;
    for client in both() {
        for form in [
            "list w1".to_owned(),
            "search".to_owned(),
            "search phrase".to_owned(),
            format!("open {id}"),
            format!("delete {id} --yes"),
            "worker w1".into(),
        ] {
            for tail in ["", "--", "./"] {
                let line = format!("/tour {form} {tail}");
                assert!(
                    client
                        .suggest_in(&line, line.len(), config.path())?
                        .is_empty(),
                    "{line}"
                );
            }
        }
    }
    Ok(())
}

type Playback = Vec<(String, Vec<String>)>;

fn submitted(config: &Path, line: &str) -> Result<(String, Playback), Box<dyn Error>> {
    let (mut session, mut server) = pair_session(Duration::from_secs(2));
    let captured = Arc::new(Mutex::new(String::new()));
    session.printer = Arc::new(Recorder(captured.clone()));
    let mut played = Vec::new();
    let flow = handle_in(
        &session,
        line,
        &mut Keyboard { editor: &[] },
        config,
        |checked, notices, _| {
            played.push((checked.encode(), notices.to_vec()));
            Ok(())
        },
    )?;
    assert_eq!(flow, Flow::Continue);
    server.set_nonblocking(true)?;
    assert!(server
        .read(&mut [0; 1])
        .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock));
    let output = captured.lock().map_err(|_| "capture failed")?.clone();
    Ok((output, played))
}

#[test]
fn bad_forms_never_delete_or_spend() -> Test {
    let config = tempfile::tempdir()?;
    let id = seed(config.path(), Path::new("/first"))?;
    for args in [
        format!("delete {id}"),
        format!("delete {id} --yes extra"),
        format!("open {id} --yes"),
        "list --yes".into(),
        "delete ../ --yes".into(),
        "worker w1 extra".into(),
    ] {
        let (output, played) = submitted(config.path(), &format!("/tour {args}"))?;
        assert!(played.is_empty());
        assert_eq!(saves(config.path()).len(), 1);
        assert!(output.contains("/tour delete"), "{output}");
        if args == format!("delete {id}") {
            assert!(output.contains(&format!("/tour delete {id} --yes")))
        }
    }
    let (deleted, _) = submitted(config.path(), &format!("/tour delete {id} --yes"))?;
    assert!(deleted.contains(&id.to_string()));
    assert!(saves(config.path()).is_empty());
    assert!(submitted(config.path(), "/tour list")?
        .0
        .contains("No saved tours on this machine"));
    Ok(())
}

#[test]
fn two_projects_share_one_local_list() -> Test {
    let config = tempfile::tempdir()?;
    let first = seed(config.path(), Path::new("/first"))?;
    let second = seed(config.path(), Path::new("/second"))?;
    let (out, _) = submitted(config.path(), "/tour list")?;
    for (id, path) in [(first, "/first"), (second, "/second")] {
        assert!(out.contains(&id.to_string()), "{out}");
        let key = ralph_core::chat_socket::StoreKey::of(Path::new(path));
        let meta = config
            .path()
            .join("tours")
            .join(id.to_string())
            .join("meta.json");
        assert!(fs::read_to_string(meta)?.contains(key.as_str()));
        assert!(
            out.contains("local · main") && !out.contains(key.as_str()),
            "{out}"
        );
    }
    submitted(config.path(), &format!("/tour delete {first} --yes"))?;
    assert_eq!(
        saves(config.path()),
        [config.path().join("tours").join(second.to_string())]
    );
    Ok(())
}

#[test]
fn reopen_needs_no_checkout() -> Test {
    let config = tempfile::tempdir()?;
    let checkout = tempfile::tempdir()?;
    let id = seed(config.path(), checkout.path())?;
    checkout.close()?;
    let (_, played) = submitted(config.path(), &format!("/tour open {id}"))?;
    assert_eq!(
        played,
        [(
            tour_bundle(BriefNotice::Used),
            vec!["Skipped private".into()]
        )]
    );
    assert_eq!(saves(config.path()).len(), 1);
    Ok(())
}

#[test]
fn saved_lists_never_relay_text() -> Test {
    let config = tempfile::tempdir()?;
    seed(config.path(), Path::new("/private"))?;
    let (out, played) = submitted(config.path(), "/tour list")?;
    assert!(
        out.contains("Review release notes before publishing"),
        "{out}"
    );
    assert!(!out.contains("The old text"));
    assert!(played.is_empty());
    for args in ["search WORDING w1 review", "list w1"] {
        let (found, played) = submitted(config.path(), &format!("/tour {args}"))?;
        assert_eq!(found, out);
        assert!(played.is_empty());
    }
    Ok(())
}

#[test]
fn both_clients_complete_saved_workers_and_stop_after_search() -> Test {
    let config = tempfile::tempdir()?;
    for _ in 0..2 {
        let id = seed(config.path(), Path::new("/closed"))?;
        let path = config
            .path()
            .join("tours")
            .join(id.to_string())
            .join("meta.json");
        let mut meta: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        meta["worker"] = serde_json::json!("closed-worker");
        fs::write(path, serde_json::to_vec(&meta)?)?;
    }
    for client in both() {
        for line in ["/tour list ", "/tour list cl"] {
            let hits = client.suggest_in(line, line.len(), config.path())?;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].value, "closed-worker");
            assert!(!hits[0].append_whitespace);
            assert_eq!(hits[0].span.start, "/tour list ".len());
        }
        for line in [
            "/tour list w",
            "/tour list closed-worker ",
            "/tour search ",
            "/tour search cl",
        ] {
            assert!(client
                .suggest_in(line, line.len(), config.path())?
                .is_empty());
        }
    }
    Ok(())
}
