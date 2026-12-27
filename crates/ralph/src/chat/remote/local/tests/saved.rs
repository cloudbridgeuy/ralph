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
