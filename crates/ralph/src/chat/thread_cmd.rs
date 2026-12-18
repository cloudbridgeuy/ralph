use crate::chat::inbox::Display;
use crate::chat::schedule::Keyboard;
use crate::chat::thread::landing::set_landed;
use crate::chat::thread::{
    config_root, drop_precheck, drop_thread, label_in, listing, merge_precheck, merge_thread,
    open_thread, park_thread, pull_thread, revive_thread, rows, thread_dir, view_thread, ListProbe,
};
use crate::cli::MERGE_TIMEOUT_SECS;
use crate::Curator;
use ralph_core::chat_local::local_record;
use ralph_core::chat_memory::CallSite;
use ralph_core::chat_memory::Role;
use ralph_core::chat_status::{live_ids, Listed};
use ralph_core::chat_thread::{
    empty_chat_list_message, Accepts, AutoMode, ThreadId, ThreadLabel, THREADS_DIR, THREAD_FILE,
};
use ralph_core::chat_thread_auto::{settle_ask, settle_busy, settle_done};
use ralph_core::chat_thread_cmd::{
    check_open_model, drop_answer, drop_question, merge_answer, mid_turn_refusal, op_refusal,
    parked_message, pull_mid_turn_message, revived_message, view_posted_message, ThreadOp,
    VIEW_FLAG,
};
use ralph_core::chat_thread_model::ThreadHarness;
use ralph_core::chat_thread_table::ThreadLive;
use ralph_server::chat::ask::yes_no;
use ralph_server::chat::memory::Store;
use ralph_server::chat::thread::find;
use ralph_server::warn::warn_if_err;
use std::path::Path;

pub(crate) struct ThreadEnv<'a> {
    pub store_dir: &'a Path,
    pub current: Option<&'a ThreadId>,
    pub harness: ThreadHarness,
    pub live: &'a dyn Fn(&ThreadId) -> ThreadLive,
    pub mid_turn: bool,
    pub width: usize,
    pub display: Option<&'a Display<'a>>,
    pub notice: &'a dyn Fn(&str),
    pub curate: &'a dyn Fn(&str, &Curator) -> Result<String, String>,
}

pub(crate) fn run(
    op: &ThreadOp,
    env: &ThreadEnv,
    confirm: &mut impl FnMut(&str) -> Option<bool>,
    running_of: &impl Fn(&ThreadId) -> Vec<Listed>,
) -> Result<String, String> {
    if let Some(refusal) = op_refusal(env.current.is_some(), op) {
        return Err(refusal);
    }
    if let Some(refusal) = env.mid_turn.then(|| mid_turn_refusal(op)).flatten() {
        return Err(refusal);
    }
    let main = config_root(env.store_dir);
    match op {
        ThreadOp::Ls { merged } => {
            let probe = ListProbe {
                workers: &|name| live_ids(&running_of(name)).len(),
                live: env.live,
                current: env.current,
            };
            let listed = rows(&main, &probe).map_err(|e| format!("could not list threads: {e}"))?;
            let display = env.display.ok_or("thread listing needs a terminal")?;
            let empty = empty_chat_list_message(*merged);
            Ok(listing(&listed, display, env.width, empty, *merged))
        }
        ThreadOp::Open(opts) => {
            if let Some(model) = opts.model.as_deref() {
                check_open_model(env.harness, model)?;
            }
            open_thread(env.store_dir, opts)
        }
        ThreadOp::Pull(name) => {
            let id = find(&main, name, Accepts::OPEN).map_err(|e| e.to_string())?;
            pull_thread(&main, &id).map(|message| match env.mid_turn {
                true => pull_mid_turn_message(&message),
                false => message,
            })
        }
        ThreadOp::Park(name) => {
            let id = find(&main, name, Accepts::OPEN).map_err(|e| e.to_string())?;
            park_thread(&main, &id, || running_of(&id))
                .map(|()| parked_message(&label_in(&thread_dir(&main, &id), &id), &id))
        }
        ThreadOp::Revive(name) => {
            let id = find(&main, name, Accepts::PARKED).map_err(|e| e.to_string())?;
            revive_thread(&main, &id)
                .map(|()| revived_message(&label_in(&thread_dir(&main, &id), &id)))
        }
        ThreadOp::Drop(name) => {
            let id = find(&main, name, Accepts::OPEN_OR_PARKED).map_err(|e| e.to_string())?;
            drop_precheck(&main, &id, &running_of(&id))?;
            let label = label_in(&thread_dir(&main, &id), &id);
            if !drop_answer(confirm(&drop_question(&label)))? {
                return Ok("drop cancelled.".to_string());
            }
            drop_thread(&main, &id, || running_of(&id))
                .map(|dropped| dropped.to_string())
                .map_err(|refused| refused.line(&label))
        }
        ThreadOp::Merge { name, view: true } => {
            let id = find(&main, name, Accepts::OPEN).map_err(|e| e.to_string())?;
            let label = label_in(&thread_dir(&main, &id), &id);
            view_thread(&main, &id, || running_of(&id))
                .map(|message| view_posted_message(&label, &message))
        }
        ThreadOp::Merge { name, view: false } => {
            let id = find(&main, name, Accepts::OPEN).map_err(|e| e.to_string())?;
            merge_precheck(&main, &id, &running_of(&id))?;
            let dir = thread_dir(&main, &id);
            let label = label_in(&dir, &id);
            let named = label.with_id(id.as_str());
            if !merge_answer(confirm(&settle_ask(&named, AutoMode::Merge)))? {
                return Ok("merge cancelled.".to_string());
            }
            (env.notice)(&settle_busy(&named, AutoMode::Merge));
            let curator = Curator {
                kind: CallSite::Merge,
                store: &dir,
                run: None,
                timeout: MERGE_TIMEOUT_SECS,
            };
            merge_thread(&main, &id, || running_of(&id), &mut |prompt: &str| {
                (env.curate)(prompt, &curator)
            })
            .map(|message| settle_done(&named, AutoMode::Merge, &message))
        }
    }
}

pub(crate) fn merge_line(name: &ThreadId, view: bool) -> String {
    match view {
        true => format!("/thread merge {name} {VIEW_FLAG}"),
        false => format!("/thread merge {name}"),
    }
}

pub(crate) fn record_cli_merge(
    main: &Path,
    name: &ThreadId,
    label: &ThreadLabel,
    line: &str,
    output: &str,
) {
    let kept = Path::new(THREADS_DIR).join(name.as_str()).join(THREAD_FILE);
    let store = Store::new(main.to_path_buf());
    let appended = store.append_id(Role::User, &local_record(line, output));
    let id = appended.as_ref().ok().copied();
    warn_if_err(
        appended,
        format!(
            "Failed to record the thread merge; the merge text is in {} under the store",
            kept.display()
        ),
    );
    land(main, Some((name.clone(), label.clone())), id);
}

pub(super) fn merge_target(
    main: &Path,
    op: &Result<ThreadOp, String>,
) -> Option<(ThreadId, ThreadLabel)> {
    let Ok(ThreadOp::Merge { name, .. }) = op else {
        return None;
    };
    let id = find(main, name, Accepts::OPEN).ok()?;
    let label = label_in(&thread_dir(main, &id), &id);
    Some((id, label))
}

pub(crate) fn append_row(store: &Store, row: &str) -> Option<usize> {
    let appended = store.append_id(Role::User, row);
    let id = appended.as_ref().ok().copied();
    warn_if_err(appended, "Failed to record the command");
    id
}

pub(super) fn land(main: &Path, merged: Option<(ThreadId, ThreadLabel)>, id: Option<usize>) {
    if let (Some((thread_id, label)), Some(row_id)) = (merged, id) {
        warn_if_err(
            set_landed(main, &thread_id, &label, row_id),
            "Failed to record where the merge landed",
        );
    }
}

pub(super) fn confirm(question: &str) -> Option<bool> {
    yes_no(&mut Keyboard { editor: &[] }, || question.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::fg;
    use crate::chat::thread::{ensure, read_meta};
    use crate::chat::workers::{paint_tones, table_theme};
    use crate::highlight::Highlighter;
    use crate::markdown::MarkdownTheme;
    use crate::render::text::render_prose;
    use crate::render::{RenderContext, Viewport};
    use crate::ui_theme::UiColors;
    use ralph_core::chat_thread::ThreadLabel;
    use ralph_core::chat_thread::ThreadMeta;
    use ralph_core::chat_thread::ThreadRef;
    use ralph_core::chat_thread_log::DROPPED_FILE;
    use ralph_core::chat_thread_table::{threads_view, ThreadTableOpts};
    use ralph_core::worker::HarnessId;
    use ralph_core::workers_view::View;

    #[test]
    fn the_merge_line_names_the_thread_and_the_view_flag() {
        let auth = ThreadId::parse("auth").unwrap();
        assert_eq!(merge_line(&auth, false), "/thread merge auth");
        assert_eq!(merge_line(&auth, true), "/thread merge auth --view");
    }

    #[test]
    fn a_cli_merge_appends_one_row_with_the_digest() {
        let auth = ThreadId::parse("auth").unwrap();
        for view in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let main = root.path().join("chat");
            let before = Store::new(main.clone()).log_len().unwrap();
            let line = merge_line(&auth, view);
            record_cli_merge(
                &main,
                &auth,
                &ThreadLabel::of(&auth),
                &line,
                "merged thread auth\n[digest] Picked x. #auth:0",
            );
            let store = Store::new(main.clone());
            assert_eq!(store.log_len().unwrap(), before + 1);
            let (entries, _) = store.load().unwrap();
            let row = &entries[before].text;
            assert!(row.starts_with(&line), "{row}");
            assert!(row.contains("Picked x. #auth:0"), "{row}");
        }
    }

    #[test]
    fn a_cli_merge_records_the_row_it_landed_on() {
        let auth = ThreadId::parse("auth").unwrap();
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let store = Store::new(main.clone());
        store.append(Role::User, "one").unwrap();
        store.append(Role::User, "two").unwrap();
        ensure(&main, &auth).unwrap();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        let message = view_thread(&main, &auth, Vec::new).unwrap();
        record_cli_merge(
            &main,
            &auth,
            &ThreadLabel::of(&auth),
            &merge_line(&auth, true),
            &view_posted_message(&ThreadLabel::of(&auth), &message),
        );
        let landed = read_meta(&thread_dir(&main, &auth))
            .unwrap()
            .merged
            .unwrap()
            .landed;
        assert_eq!(landed, Some(2));
        assert_eq!(store.log_len().unwrap(), 3);
    }

    fn labeled(main: &Path, id: &ThreadId) {
        let dir = thread_dir(main, id);
        let meta = read_meta(&dir).unwrap();
        let name = Some(ralph_core::chat_thread::ThreadLabel::parse("Auth work").unwrap());
        crate::chat::thread::write_meta(&dir, &ThreadMeta { name, ..meta }).unwrap();
    }

    #[test]
    fn a_confirmed_drop_names_the_label_not_the_id() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        labeled(&main, &auth);
        let result = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut |_| Some(true), &idle)
        });
        assert_eq!(result, Ok("dropped thread Auth work".to_string()));
    }

    #[test]
    fn a_confirmed_merge_names_the_label_not_the_id() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        labeled(&main, &auth);
        let env = ThreadEnv {
            store_dir: &main,
            current: None,
            harness: ThreadHarness::Claude,
            live: &|_| ThreadLive::Idle,
            mid_turn: false,
            width: 200,
            display: None,
            notice: &|_| {},
            curate: &|_, _| Ok("Picked x. #auth:0".to_string()),
        };
        let result = run(&merge_auth(), &env, &mut |_: &str| Some(true), &idle).unwrap();
        assert!(
            result.starts_with("merged Auth work (auth) into main"),
            "{result}"
        );
    }

    #[test]
    fn the_merge_notice_names_the_label() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        labeled(&main, &auth);
        let noticed = std::cell::RefCell::new(Vec::new());
        let env = ThreadEnv {
            store_dir: &main,
            current: None,
            harness: ThreadHarness::Claude,
            live: &|_| ThreadLive::Idle,
            mid_turn: false,
            width: 200,
            display: None,
            notice: &|text| noticed.borrow_mut().push(text.to_string()),
            curate: &|_, _| Ok("Picked x. #auth:0".to_string()),
        };
        run(&merge_auth(), &env, &mut |_: &str| Some(true), &idle).unwrap();
        let noticed = noticed.borrow();
        assert!(noticed[0].starts_with("merging Auth work ("), "{noticed:?}");
    }

    fn auth_work() -> (tempfile::TempDir, std::path::PathBuf, ThreadId) {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        labeled(&main, &auth);
        (root, main, auth)
    }

    fn said(main: &Path, op: ThreadOp) -> Result<String, String> {
        with_env(main, false, |env| run(&op, env, &mut |_| Some(true), &idle))
    }

    fn landed_after_a_chat_merge(typed: &str) -> (Option<usize>, Option<usize>) {
        let (_root, main, auth) = auth_work();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        let op = ThreadOp::Merge {
            name: ThreadRef::parse(typed).unwrap(),
            view: true,
        };
        let target = merge_target(&main, &Ok(op.clone()));
        let text = said(&main, op).unwrap();
        let row = Store::new(main.clone()).append_id(Role::User, &text).ok();
        land(&main, target, row);
        let meta = read_meta(&thread_dir(&main, &auth)).unwrap();
        (meta.merged.unwrap().landed, row)
    }

    #[test]
    fn a_chat_merge_by_id_records_its_landing() {
        let (landed, row) = landed_after_a_chat_merge("auth");
        assert_eq!(landed, row);
    }

    #[test]
    fn a_chat_merge_by_label_records_its_landing() {
        let (landed, row) = landed_after_a_chat_merge("Auth work");
        assert_eq!(landed, row);
    }

    #[test]
    fn a_park_names_the_label_and_hints_the_id() {
        let (_root, main, auth) = auth_work();
        assert_eq!(
            said(&main, ThreadOp::Park(ThreadRef::of(&auth))),
            Ok("parked thread Auth work; `ralph thread revive auth` opens it again".to_string())
        );
    }

    #[test]
    fn a_revive_names_the_label() {
        let (_root, main, auth) = auth_work();
        said(&main, ThreadOp::Park(ThreadRef::of(&auth))).unwrap();
        assert_eq!(
            said(&main, ThreadOp::Revive(ThreadRef::of(&auth))),
            Ok("revived thread Auth work".to_string())
        );
    }

    #[test]
    fn a_pull_names_the_label() {
        let (_root, main, auth) = auth_work();
        Store::new(main.clone()).append(Role::User, "one").unwrap();
        assert_eq!(
            said(&main, ThreadOp::Pull(ThreadRef::of(&auth))),
            Ok("pulled thread Auth work: fork point #0 -> #1, 1 new main message.".to_string())
        );
    }

    #[test]
    fn a_pull_with_nothing_new_names_the_label() {
        let (_root, main, auth) = auth_work();
        assert_eq!(
            said(&main, ThreadOp::Pull(ThreadRef::of(&auth))),
            Ok("thread Auth work is already at main's end (#0).".to_string())
        );
    }

    #[test]
    fn a_view_names_the_label_read_before_the_merge_clears_it() {
        let (_root, main, auth) = auth_work();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        let view = ThreadOp::Merge {
            name: ThreadRef::of(&auth),
            view: true,
        };
        let posted = said(&main, view).unwrap();
        assert!(
            posted.starts_with("posted thread Auth work's memory view to main's log."),
            "{posted}"
        );
    }

    fn asked(main: &Path, op: &ThreadOp) -> String {
        let mut question = String::new();
        with_env(main, false, |env| {
            let mut decline = |text: &str| {
                question = text.to_string();
                Some(false)
            };
            run(op, env, &mut decline, &idle)
        })
        .unwrap();
        question
    }

    #[test]
    fn the_drop_question_names_the_label() {
        let (_root, main, _auth) = auth_work();
        let question = asked(&main, &drop_auth());
        assert!(question.starts_with("Drop thread Auth work?"), "{question}");
    }

    #[test]
    fn the_merge_question_names_the_label() {
        let (_root, main, auth) = auth_work();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        let question = asked(&main, &merge_auth());
        assert!(
            question.starts_with("merge Auth work (auth) into main?"),
            "{question}"
        );
    }

    #[test]
    fn an_empty_view_names_the_label() {
        let (_root, main, auth) = auth_work();
        let view = ThreadOp::Merge {
            name: ThreadRef::of(&auth),
            view: true,
        };
        assert_eq!(
            said(&main, view),
            Err("thread Auth work has no messages to post.".to_string())
        );
    }

    #[cfg(unix)]
    fn refused_write(main: &Path, auth: &ThreadId, op: ThreadOp) -> String {
        use std::os::unix::fs::PermissionsExt;
        let file = thread_dir(main, auth).join(ralph_core::chat_thread::THREAD_FILE);
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o400)).unwrap();
        said(main, op).unwrap_err()
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_merge_write_names_the_label() {
        let (_root, main, auth) = auth_work();
        Store::new(thread_dir(&main, &auth))
            .append(Role::User, "side")
            .unwrap();
        let view = ThreadOp::Merge {
            name: ThreadRef::of(&auth),
            view: true,
        };
        let refused = refused_write(&main, &auth, view);
        assert!(
            refused.starts_with("could not merge thread Auth work: "),
            "{refused}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_park_write_names_the_label() {
        let (_root, main, auth) = auth_work();
        let refused = refused_write(&main, &auth, ThreadOp::Park(ThreadRef::of(&auth)));
        assert!(
            refused.starts_with("could not park thread Auth work: "),
            "{refused}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_revive_write_names_the_label() {
        let (_root, main, auth) = auth_work();
        said(&main, ThreadOp::Park(ThreadRef::of(&auth))).unwrap();
        let refused = refused_write(&main, &auth, ThreadOp::Revive(ThreadRef::of(&auth)));
        assert!(
            refused.starts_with("could not revive thread Auth work: "),
            "{refused}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_pull_write_names_the_label() {
        let (_root, main, auth) = auth_work();
        Store::new(main.clone()).append(Role::User, "one").unwrap();
        let refused = refused_write(&main, &auth, ThreadOp::Pull(ThreadRef::of(&auth)));
        assert!(
            refused.starts_with("could not pull thread Auth work: "),
            "{refused}"
        );
    }

    #[test]
    fn a_chat_drop_leaves_a_tombstone() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let dropped = with_env(&main, false, |env| {
            run(
                &ThreadOp::Drop(ThreadRef::of(&auth)),
                env,
                &mut |_| Some(true),
                &|_| Vec::new(),
            )
        });
        assert!(dropped.unwrap().contains("auth"));
        let text = std::fs::read_to_string(main.join(THREADS_DIR).join(DROPPED_FILE)).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains(r#""name":"auth""#));
    }

    #[test]
    fn only_a_merge_op_names_a_thread_to_land() {
        let (_root, main, auth) = auth_work();
        let typed = ThreadRef::parse("Auth work").unwrap();
        let merge = Ok(ThreadOp::Merge {
            name: typed.clone(),
            view: false,
        });
        let target = merge_target(&main, &merge).unwrap();
        assert_eq!(target.0, auth);
        assert_eq!(target.1.as_str(), "Auth work");
        assert_eq!(merge_target(&main, &Ok(ThreadOp::Drop(typed))), None);
        assert_eq!(
            merge_target(&main, &Ok(ThreadOp::Ls { merged: false })),
            None
        );
        assert_eq!(merge_target(&main, &Err("bad".to_string())), None);
    }

    #[test]
    fn the_merge_precheck_refuses_before_any_question() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        let unknown = merge_precheck(&main, &auth, &[]).unwrap_err();
        assert!(unknown.starts_with("no thread auth"), "{unknown}");
        ensure(&main, &auth).unwrap();
        assert_eq!(merge_precheck(&main, &auth, &[]), Ok(()));
        let busy =
            merge_precheck(&main, &auth, &[Listed::headless("w1", HarnessId::Claude)]).unwrap_err();
        assert!(busy.contains("running workers (w1)"), "{busy}");
        let held = Store::new(thread_dir(&main, &auth))
            .claim_chat()
            .unwrap()
            .unwrap();
        let open = merge_precheck(&main, &auth, &[]).unwrap_err();
        assert!(open.contains("in use"), "{open}");
        drop(held);
        assert_eq!(merge_precheck(&main, &auth, &[]), Ok(()));
    }

    fn with_env<R>(main: &Path, in_thread: bool, check: impl FnOnce(&ThreadEnv) -> R) -> R {
        with_mode(main, in_thread, false, check)
    }

    fn with_mode<R>(
        main: &Path,
        in_thread: bool,
        mid_turn: bool,
        check: impl FnOnce(&ThreadEnv) -> R,
    ) -> R {
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, true),
            theme: &theme,
            color: true,
            ui: UiColors::default(),
        };
        let current = in_thread.then(|| ThreadId::parse("auth").unwrap());
        check(&ThreadEnv {
            store_dir: main,
            current: current.as_ref(),
            harness: ThreadHarness::Claude,
            live: &|_| ThreadLive::Idle,
            mid_turn,
            width: 200,
            display: Some(&display),
            notice: &|_| {},
            curate: &|_, _| Err("no curator in this test".to_string()),
        })
    }

    #[test]
    fn ls_in_a_chat_prints_a_table_with_the_chat_display() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, true).with_viewport(Viewport::fixed(200, 40)),
            theme: &theme,
            color: true,
            ui: UiColors::default(),
        };
        let env = ThreadEnv {
            store_dir: &main,
            current: None,
            harness: ThreadHarness::Claude,
            live: &|_| ThreadLive::Idle,
            mid_turn: false,
            width: 200,
            display: Some(&display),
            notice: &|_| {},
            curate: &|_, _| Err("no curator in this test".to_string()),
        };
        let text = run(
            &ThreadOp::Ls { merged: false },
            &env,
            &mut |_: &str| None,
            &idle,
        )
        .unwrap();
        assert!(text.contains('│'), "{text}");
        assert!(!text.contains("| NAME |"), "{text}");
        // Paint the same table at a fixed width, as the /workers painted test does.
        let opts = ThreadTableOpts {
            now: chrono::Utc::now(),
            width: 200,
            styled: true,
            merged: false,
        };
        let mut listed = rows(&main, &ListProbe::idle(&|_| 0)).unwrap();
        listed[0].live = ThreadLive::Attached;
        let Some(View::Table(md)) = threads_view(&listed, &opts) else {
            panic!("not a table");
        };
        let skin = table_theme(&theme).skin;
        let painted = paint_tones(&render_prose(&skin, &md, 200), &theme.palette);
        assert!(painted.contains("NAME"), "{painted}");
        assert!(painted.contains("auth"), "{painted}");
        assert!(
            painted.contains(&format!("{}attached", fg(theme.palette.done))),
            "{painted:?}"
        );
    }

    fn idle(_: &ThreadId) -> Vec<Listed> {
        Vec::new()
    }

    fn merge_auth() -> ThreadOp {
        ThreadOp::Merge {
            name: ThreadRef::parse("auth").unwrap(),
            view: false,
        }
    }

    #[test]
    fn a_declined_merge_cancels_after_one_question() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let mut asked = 0;
        let mut confirm = |_: &str| {
            asked += 1;
            Some(false)
        };
        let result = with_env(&main, false, |env| {
            run(&merge_auth(), env, &mut confirm, &idle)
        });
        assert_eq!(result, Ok("merge cancelled.".to_string()));
        assert_eq!(asked, 1);
    }

    #[test]
    fn the_merge_notice_goes_to_the_callback() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let noticed = std::cell::RefCell::new(Vec::new());
        let env = ThreadEnv {
            store_dir: &main,
            current: None,
            harness: ThreadHarness::Claude,
            live: &|_| ThreadLive::Idle,
            mid_turn: false,
            width: 200,
            display: None,
            notice: &|text| noticed.borrow_mut().push(text.to_string()),
            curate: &|_, _| Ok("Picked x.".to_string()),
        };
        let _ = run(&merge_auth(), &env, &mut |_: &str| Some(true), &idle);
        assert_eq!(
            *noticed.borrow(),
            vec![settle_busy("auth", AutoMode::Merge)]
        );
    }

    #[test]
    fn an_aborted_merge_question_is_refused_not_cancelled() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let refusal = with_env(&main, false, |env| {
            run(&merge_auth(), env, &mut |_: &str| None, &idle)
        })
        .unwrap_err();
        assert!(refusal.starts_with("merge aborted"), "{refusal}");
    }

    #[test]
    fn merging_an_unknown_thread_refuses_without_asking() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let refusal = with_env(&main, false, |env| {
            run(&merge_auth(), env, &mut confirm, &idle)
        })
        .unwrap_err();
        assert!(refusal.starts_with("no thread auth"), "{refusal}");
    }

    #[test]
    fn merging_from_a_thread_refuses_without_asking() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let refusal = with_env(&main, true, |env| {
            run(&merge_auth(), env, &mut confirm, &idle)
        })
        .unwrap_err();
        assert!(
            refusal.contains("Run /thread main, then /thread merge <name>."),
            "{refusal}"
        );
    }

    fn drop_auth() -> ThreadOp {
        ThreadOp::Drop(ThreadRef::parse("auth").unwrap())
    }

    #[test]
    fn a_confirmed_drop_deletes_the_thread_after_one_question() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let mut asked = 0;
        let mut confirm = |question: &str| {
            asked += 1;
            assert!(question.contains("cannot be undone"), "{question}");
            Some(true)
        };
        let result = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut confirm, &idle)
        });
        assert_eq!(result, Ok("dropped thread auth".to_string()));
        assert_eq!(asked, 1);
        assert!(!thread_dir(&main, &auth).exists());
    }

    #[test]
    fn a_declined_drop_keeps_the_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let result = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut |_: &str| Some(false), &idle)
        });
        assert_eq!(result, Ok("drop cancelled.".to_string()));
        assert!(thread_dir(&main, &auth).exists());
    }

    #[test]
    fn an_aborted_drop_question_is_refused_and_keeps_the_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let refusal = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut |_: &str| None, &idle)
        })
        .unwrap_err();
        assert!(refusal.starts_with("drop aborted"), "{refusal}");
        assert!(thread_dir(&main, &auth).exists());
    }

    #[test]
    fn a_drop_that_the_thread_state_refuses_never_asks() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let unknown = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut confirm, &idle)
        })
        .unwrap_err();
        assert!(unknown.starts_with("no thread auth"), "{unknown}");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let busy = with_env(&main, false, |env| {
            run(&drop_auth(), env, &mut confirm, &|_: &ThreadId| {
                vec![Listed::headless("w1", HarnessId::Claude)]
            })
        })
        .unwrap_err();
        assert!(busy.contains("has workers (w1)"), "{busy}");
        let in_thread = with_env(&main, true, |env| {
            run(&drop_auth(), env, &mut confirm, &idle)
        })
        .unwrap_err();
        assert!(
            in_thread.contains("Run /thread main, then /thread drop <name>."),
            "{in_thread}"
        );
    }

    #[test]
    fn a_mid_turn_drop_is_refused_without_asking_and_keeps_the_thread() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let refusal = with_mode(&main, false, true, |env| {
            run(&drop_auth(), env, &mut confirm, &idle)
        })
        .unwrap_err();
        assert_eq!(Some(refusal), mid_turn_refusal(&drop_auth()));
        assert!(thread_dir(&main, &auth).exists());
    }

    #[test]
    fn a_mid_turn_pull_flags_the_reply_in_flight_and_an_idle_pull_does_not() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let pull = ThreadOp::Pull(ThreadRef::of(&auth));
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let idle_pull = with_mode(&main, false, false, |env| {
            run(&pull, env, &mut confirm, &idle)
        })
        .unwrap();
        let mid_pull = with_mode(&main, false, true, |env| {
            run(&pull, env, &mut confirm, &idle)
        })
        .unwrap();
        assert_eq!(mid_pull, pull_mid_turn_message(&idle_pull));
    }

    #[test]
    fn park_and_revive_give_the_same_result_mid_turn_as_at_the_prompt() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let park = ThreadOp::Park(ThreadRef::of(&auth));
        let revive = ThreadOp::Revive(ThreadRef::of(&auth));
        for mid_turn in [false, true] {
            let parked = with_mode(&main, false, mid_turn, |env| {
                run(&park, env, &mut confirm, &idle)
            });
            assert_eq!(parked, Ok(parked_message(&ThreadLabel::of(&auth), &auth)));
            let revived = with_mode(&main, false, mid_turn, |env| {
                run(&revive, env, &mut confirm, &idle)
            });
            assert_eq!(revived, Ok(revived_message(&ThreadLabel::of(&auth))));
        }
        let ls = with_mode(&main, false, true, |env| {
            run(&ThreadOp::Ls { merged: false }, env, &mut confirm, &idle)
        });
        assert!(ls.unwrap().contains("auth"));
    }

    #[test]
    fn revive_opens_a_parked_thread_and_refuses_one_that_is_not_parked() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let auth = ThreadId::parse("auth").unwrap();
        ensure(&main, &auth).unwrap();
        let revive = ThreadOp::Revive(ThreadRef::of(&auth));
        let mut confirm = |_: &str| -> Option<bool> { panic!("must not ask") };
        let not_parked =
            with_env(&main, false, |env| run(&revive, env, &mut confirm, &idle)).unwrap_err();
        assert_eq!(not_parked, "thread auth is not parked.");
        let park = ThreadOp::Park(ThreadRef::of(&auth));
        with_env(&main, false, |env| run(&park, env, &mut confirm, &idle)).unwrap();
        let revived = with_env(&main, false, |env| run(&revive, env, &mut confirm, &idle));
        assert_eq!(revived, Ok("revived thread auth".to_string()));
    }

    #[test]
    fn a_worker_that_starts_during_the_question_refuses_the_merge() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        ensure(&main, &ThreadId::parse("auth").unwrap()).unwrap();
        let lookups = std::cell::Cell::new(0);
        let running_of = |_: &ThreadId| {
            lookups.set(lookups.get() + 1);
            if lookups.get() == 1 {
                Vec::new()
            } else {
                vec![Listed::headless("w1", HarnessId::Claude)]
            }
        };
        let refusal = with_env(&main, false, |env| {
            run(&merge_auth(), env, &mut |_: &str| Some(true), &running_of)
        })
        .unwrap_err();
        assert!(refusal.contains("running workers (w1)"), "{refusal}");
        assert_eq!(lookups.get(), 2);
    }

    #[test]
    fn park_by_duplicate_name_refuses_with_ids() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().join("chat");
        let name = ralph_core::chat_thread::ThreadRef::parse("auth fix").unwrap();
        crate::chat::thread::alloc::open_or_create(&main, &name, false).unwrap();
        crate::chat::thread::alloc::open_or_create(&main, &name, true).unwrap();
        let park = ThreadOp::Park(name);
        let err = with_env(&main, false, |env| {
            run(&park, env, &mut |_: &str| None, &|_| Vec::new())
        })
        .unwrap_err();
        assert_eq!(err, "2 threads are named 'auth fix': t1, t2. Use the id.");
    }
}
