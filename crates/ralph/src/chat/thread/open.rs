use super::{
    alloc, claim_closed, config_root, ensure, label_in, read_meta, thread_dir, write_meta,
};
use ralph_core::chat_thread::{open_check, Accepts, FindError, RowState, ThreadId, ThreadLabel};
use ralph_core::chat_thread_auto::{clear_closed, with_auto};
use ralph_core::chat_thread_cmd::OpenOpts;
use ralph_core::chat_thread_model::{build_model_args, with_model};
use ralph_server::chat::thread::find;
use std::io;
use std::path::{Path, PathBuf};

pub(crate) fn prepare_open(store: &Path, opts: &OpenOpts) -> Result<(PathBuf, ThreadId), String> {
    let main = config_root(store);
    let id = if opts.new {
        alloc::open_or_create(&main, &opts.name, true)?
    } else {
        match find(&main, &opts.name, Accepts::OPEN) {
            Ok(id) => {
                claim_closed(&thread_dir(&main, &id), &id).map_err(|e| {
                    format!("{e} Once it is closed, /thread switch {id} moves this chat there.")
                })?;
                id
            }
            Err(FindError::Unknown(_)) => match find(&main, &opts.name, Accepts::PARKED) {
                Ok(id) => return Err(parked_refusal(&label_in(&thread_dir(&main, &id), &id), &id)),
                Err(FindError::Unknown(_)) => alloc::open_or_create(&main, &opts.name, true)?,
                Err(e) => return Err(e.to_string()),
            },
            Err(FindError::WrongState {
                id,
                label,
                state: RowState::Parked,
            }) => return Err(parked_refusal(&label, &id)),
            Err(e) => return Err(e.to_string()),
        }
    };
    if opts.auto.is_some() || opts.model.is_some() {
        let dir = thread_dir(&main, &id);
        let label = label_in(&dir, &id);
        let failed = |e: io::Error| format!("could not open thread {label}: {e}");
        let meta = read_meta(&dir).map_err(failed)?;
        let with_auto = with_auto(&meta, opts.auto);
        let current = with_auto.as_ref().unwrap_or(&meta);
        if let Some(updated) = with_model(current, opts.model.as_deref()).or(with_auto) {
            write_meta(&dir, &updated).map_err(failed)?;
        }
    }
    Ok((main, id))
}

fn parked_refusal(label: &ThreadLabel, id: &ThreadId) -> String {
    format!(
        "thread {label} is parked; `ralph thread revive {id}` opens it again. In main's chat, /thread revive {id} does it."
    )
}

pub(super) fn launch_paths(
    main: &Path,
    id: &ThreadId,
    exe: io::Result<PathBuf>,
    cwd: io::Result<PathBuf>,
) -> Result<(PathBuf, PathBuf), String> {
    match (exe, cwd) {
        (Ok(exe), Ok(cwd)) => Ok((exe, cwd)),
        (Err(e), _) | (_, Err(e)) => Err(format!(
            "could not open thread {}: {e}",
            label_in(&thread_dir(main, id), id)
        )),
    }
}

pub(in crate::chat) fn reopen(
    main: &Path,
    name: &ThreadId,
    model: Option<&str>,
) -> io::Result<Option<String>> {
    let meta = ensure(main, name)?;
    open_check(name, &meta).map_err(io::Error::other)?;
    let cleared = clear_closed(&meta);
    let updated = with_model(cleared.as_ref().unwrap_or(&meta), model).or(cleared);
    if let Some(updated) = &updated {
        write_meta(&thread_dir(main, name), updated)?;
    }
    Ok(updated.unwrap_or(meta).model)
}

pub(crate) fn model_args(
    store: &Path,
    thread: Option<&ThreadId>,
    model: Option<&str>,
) -> io::Result<Vec<String>> {
    thread.map_or(Ok(Vec::new()), |name| {
        let stored = reopen(&super::config_root(store), name, model)?;
        Ok(build_model_args(stored.as_deref()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::thread::{claim_closed, park_thread, pull_thread, read_meta, revive_thread};
    use ralph_core::chat_thread::{AutoMode, Merged, Parked, ThreadMeta, ThreadRef};

    fn name(s: &str) -> ThreadId {
        ThreadId::parse(s).unwrap()
    }

    fn model_opts(n: &str, model: Option<&str>) -> OpenOpts {
        OpenOpts {
            model: model.map(str::to_string),
            ..opts(n, None)
        }
    }

    fn opts(n: &str, auto: Option<AutoMode>) -> OpenOpts {
        OpenOpts {
            name: ThreadRef::parse(n).unwrap(),
            new: false,
            auto,
            model: None,
        }
    }

    fn auth_work(root: &Path) -> ThreadId {
        let auth = name("auth");
        let label = ralph_core::chat_thread::ThreadLabel::parse("Auth work").unwrap();
        let meta = ThreadMeta {
            name: Some(label),
            ..ensure(root, &auth).unwrap()
        };
        write_meta(&thread_dir(root, &auth), &meta).unwrap();
        auth
    }

    #[test]
    fn opening_a_parked_thread_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let auth = auth_work(root.path());
        park_thread(root.path(), &auth, Vec::new).unwrap();
        let refused = prepare_open(root.path(), &opts("auth", None)).unwrap_err();
        assert!(
            refused.starts_with("thread Auth work is parked;"),
            "{refused}"
        );
        assert!(
            refused.contains("/thread revive auth does it."),
            "{refused}"
        );
    }

    #[test]
    fn opening_a_parked_thread_by_label_refuses_like_by_id() {
        let root = tempfile::tempdir().unwrap();
        let auth = auth_work(root.path());
        park_thread(root.path(), &auth, Vec::new).unwrap();
        let by = |typed: &str| prepare_open(root.path(), &opts(typed, None)).map(|(_, id)| id);
        assert_eq!(by("Auth work"), by("auth"));
    }

    fn stored(root: &Path, id: &ThreadId) -> ThreadMeta {
        read_meta(&thread_dir(root, id)).unwrap()
    }

    #[test]
    fn prepare_open_stores_auto_on_a_fresh_thread() {
        for auto in [AutoMode::Merge, AutoMode::Drop] {
            let root = tempfile::tempdir().unwrap();
            let (_, id) = prepare_open(root.path(), &opts("fresh", Some(auto))).unwrap();
            assert_eq!(stored(root.path(), &id).auto, Some(auto));
        }
    }

    #[test]
    fn prepare_open_overwrites_auto_on_an_existing_thread() {
        let root = tempfile::tempdir().unwrap();
        let id = name("t");
        ensure(root.path(), &id).unwrap();
        prepare_open(root.path(), &opts("t", Some(AutoMode::Merge))).unwrap();
        prepare_open(root.path(), &opts("t", Some(AutoMode::Drop))).unwrap();
        assert_eq!(stored(root.path(), &id).auto, Some(AutoMode::Drop));
    }

    #[test]
    fn prepare_open_without_auto_keeps_existing_auto() {
        let root = tempfile::tempdir().unwrap();
        let (_, new_id) = prepare_open(root.path(), &opts("new", None)).unwrap();
        assert_eq!(stored(root.path(), &new_id).auto, None);
        let old = name("old");
        ensure(root.path(), &old).unwrap();
        prepare_open(root.path(), &opts("old", Some(AutoMode::Merge))).unwrap();
        prepare_open(root.path(), &opts("old", None)).unwrap();
        assert_eq!(stored(root.path(), &old).auto, Some(AutoMode::Merge));
    }

    #[test]
    fn prepare_open_refuses_merged_parked_and_in_use_without_writing() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path();
        for (n, mark) in [("merged", 0), ("parked", 1)] {
            let id = name(n);
            let dir = thread_dir(main, &id);
            let mut meta = ensure(main, &id).unwrap();
            if mark == 0 {
                meta.merged = Some(Merged {
                    at: "t".to_string(),
                    digest: "d".to_string(),
                    landed: None,
                });
            } else {
                meta.parked = Some(Parked {
                    at: "t".to_string(),
                });
            }
            write_meta(&dir, &meta).unwrap();
            assert!(prepare_open(main, &opts(n, Some(AutoMode::Drop))).is_err());
            assert_eq!(stored(main, &id).auto, None);
        }
        let busy = name("busy");
        ensure(main, &busy).unwrap();
        let _claim = claim_closed(&thread_dir(main, &busy), &busy).unwrap();
        assert!(prepare_open(main, &opts("busy", Some(AutoMode::Drop))).is_err());
        assert_eq!(stored(main, &busy).auto, None);
    }

    #[test]
    fn prepare_open_stores_a_model_and_a_later_model_overrides_it() {
        let root = tempfile::tempdir().unwrap();
        let (_, id) = prepare_open(root.path(), &model_opts("t", Some("haiku"))).unwrap();
        assert_eq!(stored(root.path(), &id).model.as_deref(), Some("haiku"));
        prepare_open(root.path(), &model_opts("t", Some("opus"))).unwrap();
        assert_eq!(stored(root.path(), &id).model.as_deref(), Some("opus"));
        prepare_open(root.path(), &model_opts("t", None)).unwrap();
        assert_eq!(stored(root.path(), &id).model.as_deref(), Some("opus"));
    }

    #[test]
    fn prepare_open_stores_model_and_auto_together() {
        let root = tempfile::tempdir().unwrap();
        let both = OpenOpts {
            auto: Some(AutoMode::Drop),
            ..model_opts("t", Some("haiku"))
        };
        let (_, id) = prepare_open(root.path(), &both).unwrap();
        let meta = stored(root.path(), &id);
        assert_eq!(meta.model.as_deref(), Some("haiku"));
        assert_eq!(meta.auto, Some(AutoMode::Drop));
    }

    #[test]
    fn prepare_open_refuses_a_model_change_while_the_thread_chat_is_open() {
        let root = tempfile::tempdir().unwrap();
        let (_, id) = prepare_open(root.path(), &model_opts("busy", Some("opus"))).unwrap();
        let _claim = claim_closed(&thread_dir(root.path(), &id), &id).unwrap();
        assert!(prepare_open(root.path(), &model_opts("busy", Some("haiku"))).is_err());
        assert_eq!(stored(root.path(), &id).model.as_deref(), Some("opus"));
    }

    #[test]
    fn reopen_returns_the_stored_model() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(reopen(root.path(), &name("plain"), None).unwrap(), None);
        let (_, id) = prepare_open(root.path(), &model_opts("t", Some("haiku"))).unwrap();
        assert_eq!(
            reopen(root.path(), &id, None).unwrap().as_deref(),
            Some("haiku")
        );
        assert_eq!(
            reopen(root.path(), &id, Some("opus")).unwrap().as_deref(),
            Some("opus")
        );
        assert_eq!(stored(root.path(), &id).model.as_deref(), Some("opus"));
    }

    #[test]
    fn park_revive_and_pull_keep_the_model() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path();
        let (_, id) = prepare_open(main, &model_opts("t", Some("haiku"))).unwrap();
        park_thread(main, &id, Vec::new).unwrap();
        assert_eq!(stored(main, &id).model.as_deref(), Some("haiku"));
        revive_thread(main, &id).unwrap();
        assert_eq!(stored(main, &id).model.as_deref(), Some("haiku"));
        pull_thread(main, &id).unwrap();
        assert_eq!(stored(main, &id).model.as_deref(), Some("haiku"));
    }

    #[test]
    fn a_thread_starts_with_an_empty_stage_and_a_dropped_name_does_not_inherit_one() {
        use ralph_core::chat_stage::{Item, Kind, Stage};
        use ralph_server::chat::stage::{load, save};
        let root = tempfile::tempdir().unwrap();
        let main = root.path();
        let item = Item {
            id: "s1".to_string(),
            kind: Kind::Decision,
            reference: None,
            text: "merge?".to_string(),
            created: "t".to_string(),
            turn: 0,
        };
        let stage = Stage {
            items: vec![item],
            last: 1,
        };
        save(main, &stage).unwrap();
        let dir = thread_dir(main, &name("t"));
        reopen(main, &name("t"), None).unwrap();
        assert_eq!(load(&dir).unwrap(), Stage::default());
        save(&dir, &stage).unwrap();
        crate::chat::thread::drop_thread(main, &name("t"), Vec::new).unwrap();
        reopen(main, &name("t"), None).unwrap();
        assert_eq!(load(&dir).unwrap(), Stage::default());
        assert_eq!(load(main).unwrap(), stage);
    }

    #[test]
    fn a_missing_launch_path_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let auth = auth_work(root.path());
        let refused = launch_paths(
            root.path(),
            &auth,
            Err(io::Error::other("gone")),
            Ok(PathBuf::new()),
        )
        .unwrap_err();
        assert_eq!(refused, "could not open thread Auth work: gone");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_open_option_write_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let auth = auth_work(root.path());
        read_only(&thread_dir(root.path(), &auth));
        let refused = prepare_open(root.path(), &opts("auth", Some(AutoMode::Merge))).unwrap_err();
        assert!(
            refused.starts_with("could not open thread Auth work: "),
            "{refused}"
        );
    }

    #[cfg(unix)]
    fn read_only(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join(ralph_core::chat_thread::THREAD_FILE);
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o400)).unwrap();
    }
}
