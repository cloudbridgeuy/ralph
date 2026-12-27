use crate::chat::assemble::{load_settings, Settings};
use crate::chat::config;
use crate::chat::diff::{self, DiffContext};
use crate::chat::direct;
use crate::chat::inbox::{self, Display};
use crate::chat::mute::Alerts;
use crate::chat::nudge;
use crate::chat::prompt::Columns;
use crate::chat::rerender;
use crate::chat::resize::Resize;
use crate::chat::thread::{self, Memory, ServeLive};
use crate::chat::thread_cmd::{self, ThreadEnv};
use crate::chat::view;
use crate::chat::workers::{self, Ledger};
use crate::config::ConfigSnapshot;
use crate::highlight::{Highlighter, ThemeConfig};
use crate::markdown::{MarkdownTheme, Palette};
use crate::render::{RenderContext, Viewport};
use ralph_core::chat_answer::AnswerTarget;
use ralph_core::chat_help::local_help;
use ralph_core::chat_memory::{history_tool_of, CallSource, MemoryCall};
use ralph_core::chat_pair::INFO_ONLY_IN_PANE;
use ralph_core::chat_stage::view::{view_lines, StageView};
use ralph_core::chat_stage::{stage_text, StageCommand, STAGE_EMPTY_LINE, STAGE_USAGE};
use ralph_core::chat_status::Route;
use ralph_core::chat_surf::Place;
use ralph_core::chat_thread::ThreadId;
use ralph_core::chat_thread_cmd::ThreadOp;
use ralph_core::chat_view::ViewHost;
use ralph_core::diff_command::{DiffArgs, UNCLOSED_DIFF_QUOTE};
use ralph_core::wire::price::PriceOverride;
use ralph_core::worker::{TicketKeys, HANDOFF_TIMEOUT};
use ralph_server::chat::memory::{usage_path, Answer, Store};
use ralph_server::chat::monitor::Monitor;
use ralph_server::chat::schedule;
use ralph_server::chat::stage;
use ralph_server::chat::watch;
use ralph_server::chat::workers_remote::RemoteStatus;
use ralph_server::config::ChangesSection;
use ralph_server::history_log;
use ralph_server::schedule_store::ScheduleStore;
use ralph_server::watches::Watches;
use ralph_server::worker_mcp::Inbox;
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::Path;

const UNUSED_ROWS: u16 = 24;

pub struct LocalRoute<'a> {
    pub gate: &'a ralph_server::subprocess::OutputGate,
    pub inbox: &'a Inbox,
    pub watches: &'a Watches,
    pub schedule: &'a ScheduleStore,
    pub display: &'a Display<'a>,
    pub reply_display: &'a Display<'a>,
    pub changes: &'a ChangesSection,
    pub prices: &'a BTreeMap<String, PriceOverride>,
    pub tickets: &'a TicketKeys,
    pub store: &'a Path,
    pub thread: Option<&'a ThreadId>,
    pub earlier: Option<&'a Place>,
    pub monitor: &'a Monitor,
    pub remote: &'a RemoteStatus,
    pub config: &'a ConfigSnapshot,
    pub columns: Columns,
    pub(super) resize: &'a Resize,
    pub view_host: Option<&'a ViewHost>,
    pub(super) mute: &'a Alerts,
}

pub(super) struct Shared<'a> {
    inbox: &'a Inbox,
    watches: &'a Watches,
    schedule: &'a ScheduleStore,
    pub(super) display: &'a Display<'a>,
    pub(super) store: &'a Path,
    thread: Option<&'a ThreadId>,
    live: Option<&'a ServeLive>,
    pub(super) monitor: &'a Monitor,
    pub(super) remote: &'a RemoteStatus,
    pub(super) width: usize,
}

impl<'a> LocalRoute<'a> {
    fn shared(&self) -> Shared<'a> {
        Shared {
            inbox: self.inbox,
            watches: self.watches,
            schedule: self.schedule,
            display: self.display,
            store: self.store,
            thread: self.thread,
            live: None,
            monitor: self.monitor,
            remote: self.remote,
            width: (self.columns)(),
        }
    }
}

pub(crate) struct TypedCommand<'a> {
    pub(crate) monitor: &'a Monitor,
    pub(crate) remote: &'a RemoteStatus,
    pub(crate) store: &'a Path,
    pub(crate) thread: Option<&'a ThreadId>,
    pub(crate) live: Option<&'a ServeLive>,
    pub(crate) width: u16,
    pub(crate) links: ralph_core::program_status::MarkdownLinks,
    pub(crate) line: &'a str,
}

pub(crate) fn run_typed(
    route: Route,
    typed: &TypedCommand,
    out: &mut dyn Write,
    refresh: impl Fn(),
) -> io::Result<Option<String>> {
    let highlighter = Highlighter::new();
    let colors = ThemeConfig::from_config_and_env();
    let theme = MarkdownTheme::from_config(Some(&colors));
    let render = RenderContext::new(&highlighter, true)
        .with_links(typed.links)
        .with_viewport(Viewport::fixed(typed.width, UNUSED_ROWS));
    let display = Display {
        ctx: RenderContext {
            images: None,
            ..render
        },
        theme: &theme,
        color: true,
        ui: *colors.ui(),
    };
    let shared = Shared {
        inbox: &typed.monitor.inbox,
        watches: &typed.monitor.watches,
        schedule: &typed.monitor.schedule,
        display: &display,
        store: typed.store,
        thread: typed.thread,
        live: typed.live,
        monitor: typed.monitor,
        remote: typed.remote,
        width: usize::from(typed.width),
    };
    run_shared(route, &shared, out, refresh, |other, out| match other {
        Route::WorkerCosts(args) => {
            let config = served_settings(typed.store)?.loaded.config;
            let ledger = Ledger {
                usage: &usage_path(),
                prices: &config.wire.prices,
                tickets: &config.tickets,
            };
            workers::costs(&shared, &ledger, args, out)
        }
        Route::Config => {
            let settings = served_settings(typed.store)?;
            config::print(&config::served(settings, typed.store), out)
        }
        other => run_read(other, &shared, out),
    })
    .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", typed.line.trim())))
}

fn served_settings(store: &Path) -> io::Result<Settings> {
    load_settings(store, None, None).map_err(|error| io::Error::other(error.to_string()))
}

pub fn run_local(
    route: Route,
    ctx: &LocalRoute,
    out: &mut dyn Write,
    refresh: impl Fn(),
) -> io::Result<Option<String>> {
    run_shared(route, &ctx.shared(), out, refresh, |other, out| {
        run_shown(other, ctx, out)
    })
}

fn run_shared(
    route: Route,
    ctx: &Shared,
    out: &mut dyn Write,
    refresh: impl Fn(),
    shown: impl FnOnce(Route, &mut dyn Write) -> io::Result<()>,
) -> io::Result<Option<String>> {
    let output = match route {
        Route::DropInbox(id) => inbox::drop_report(&ctx.monitor.scheduled_reports, ctx.inbox, id)?,
        Route::Watch(command) => watch::run(command, ctx.watches),
        Route::Schedule(command) => {
            schedule::run(command, ctx.schedule, ctx.watches, &ctx.monitor.workers)
        }
        Route::Nudge(command) => nudge::run(command, ctx.monitor),
        Route::ThreadOp { op, .. } => run_thread(op, ctx),
        Route::Stage(command) => run_stage(command, ctx),
        other => {
            shown(other, out)?;
            return Ok(None);
        }
    };
    writeln!(out, "{output}")?;
    refresh();
    Ok(Some(output))
}

fn run_stage(command: StageCommand, ctx: &Shared) -> String {
    let store = Store::new(ctx.store.to_path_buf());
    let label = ctx.thread.map(|id| {
        ralph_server::chat::fork::read_meta(ctx.store)
            .ok()
            .map_or_else(
                || ralph_core::chat_thread::ThreadLabel::of(id),
                |m| m.label(id),
            )
    });
    match command {
        StageCommand::Show => {
            stage::view(&store, &ctx.monitor.status(), label.as_ref()).map(|view| {
                stage_shown(
                    view,
                    ctx.width,
                    &ctx.display.theme.palette,
                    ctx.display.color,
                )
            })
        }
        StageCommand::Raw => stage::rendered(ctx.store, &ctx.monitor.status(), label.as_ref())
            .map(|rendered| stage_text(&rendered).to_string()),
        StageCommand::Add(new) => stage::user_add(&store, new),
        StageCommand::Done(id) => stage::user_done(&store, &id),
        StageCommand::Edit { id, text } => stage::user_edit(&store, &id, &text),
        StageCommand::Usage => Ok(STAGE_USAGE.to_string()),
    }
    .unwrap_or_else(|text| text)
}

pub(super) fn stage_shown(
    view: Option<StageView>,
    width: usize,
    palette: &Palette,
    color: bool,
) -> String {
    let width = if color { width } else { usize::MAX };
    view.map_or_else(
        || STAGE_EMPTY_LINE.to_string(),
        |view| workers::paint_lines(&view_lines(&view, width), palette, color),
    )
}

fn run_thread(op: Result<ThreadOp, String>, ctx: &Shared) -> String {
    let main = thread::config_root(ctx.store);
    let fetched = (matches!(&op, Ok(ThreadOp::Ls { .. })) && ctx.live.is_none())
        .then(|| thread::serve_live_for(&main))
        .flatten();
    let served = ctx.live.or(fetched.as_ref());
    let env = ThreadEnv {
        store_dir: ctx.store,
        current: ctx.thread,
        harness: ralph_core::chat_thread_model::ThreadHarness::from_caps(&ctx.monitor.caps),
        live: &|id| thread::probe_live(&main, served, id),
        mid_turn: true,
        width: ctx.width,
        display: Some(ctx.display),
        notice: &|_| {},
        curate: &|prompt, curator| crate::run_curator(prompt, curator),
    };
    op.and_then(|op| {
        thread_cmd::run(&op, &env, &mut |_| None, &|name| {
            thread::thread_workers(&main, name)
        })
    })
    .unwrap_or_else(|text| text)
}

pub(super) fn history_call(
    store: &Path,
    call: &MemoryCall,
    source: CallSource,
) -> Result<Answer, String> {
    Memory::open(store)
        .inspect_err(|message| {
            history_log::record_refusal(store, history_tool_of(&call.tool), message, source);
        })?
        .call(call, source)
}

fn run_read(route: Route, ctx: &Shared, out: &mut dyn Write) -> io::Result<()> {
    match route {
        Route::ListInbox(listing) => inbox::list(ctx.inbox, listing, out),
        Route::PeekInbox(pick) => inbox::peek(ctx.inbox, pick, ctx.display, ctx.width, out),
        Route::InboxUsage => inbox::usage(out),
        Route::History(call) => {
            let text = history_call(ctx.store, &call, CallSource::Slash)
                .map_or_else(|e| e, |answer| answer.text);
            writeln!(out, "{text}")
        }
        Route::HistoryRefused { tool, message } => {
            history_log::record_refusal(ctx.store, tool, &message, CallSource::Slash);
            writeln!(out, "{message}")
        }
        Route::Workers(id) => workers::run(ctx, id.as_deref(), out),
        Route::Direct(direct) => direct::run(direct, ctx, out),
        _ => Err(io::Error::other("ralph serve has no code to run it")),
    }
}

fn run_shown(route: Route, ctx: &LocalRoute, out: &mut dyn Write) -> io::Result<()> {
    match route {
        read @ (Route::ListInbox(_)
        | Route::PeekInbox(_)
        | Route::InboxUsage
        | Route::History(_)
        | Route::HistoryRefused { .. }
        | Route::Workers(_)
        | Route::Direct(_)) => run_read(read, &ctx.shared(), out)?,
        Route::Tour(ralph_core::tour::command::TourCommand::Worker(worker)) => {
            let cwd = std::env::current_dir()?;
            let origin = thread::config_root(ctx.store)
                .canonicalize()
                .map(|path| ralph_core::tour::saved::ChatOrigin::local(&path, ctx.thread))
                .unwrap_or(ralph_core::tour::saved::ChatOrigin::Unavailable);
            crate::chat::tour::run(ctx.store, &cwd, &worker, out, origin)?;
        }
        Route::Tour(command) => {
            let output = super::tour::manage(
                &command,
                &ralph_server::config::config_dir(),
                super::prompt::screen_columns(),
                super::tour::replay,
            );
            if !output.is_empty() {
                writeln!(out, "{output}")?;
            }
        }
        Route::Diff(DiffArgs::Target(target)) => diff::run(
            &DiffContext {
                changes: ctx.changes,
                store: ctx.store,
            },
            target,
        ),
        Route::Diff(DiffArgs::Usage(usage)) => writeln!(out, "{usage}")?,
        Route::Diff(DiffArgs::UnclosedQuote) => writeln!(out, "{UNCLOSED_DIFF_QUOTE}")?,
        Route::WorkerCosts(args) => {
            let ledger = Ledger {
                usage: &usage_path(),
                prices: ctx.prices,
                tickets: ctx.tickets,
            };
            workers::costs(&ctx.shared(), &ledger, args, out)?;
        }
        Route::Answer(answer) => {
            let message = answer.and_then(|answer| {
                let target = AnswerTarget::parse(&answer.worker).map_err(|e| e.to_string())?;
                if target == AnswerTarget::Chat {
                    return Ok(ctx
                        .gate
                        .answer_permission(&answer.request, &answer.option)
                        .report(ctx.store));
                }
                ralph_server::workers::answer_permission(
                    ctx.store,
                    HANDOFF_TIMEOUT,
                    &answer.worker,
                    &answer.request,
                    &answer.option,
                )
                .map_err(|error| error.to_string())
            });
            writeln!(out, "{}", message.unwrap_or_else(|error| error))?;
        }
        Route::Help(topic) => write!(
            out,
            "{}",
            local_help(
                topic.as_ref(),
                (ctx.columns)(),
                ctx.store,
                &ralph_server::config::config_path(),
            )
        )?,
        Route::Config => config::print(ctx.config, out)?,
        Route::Web(_) => writeln!(out, "{}", ralph_core::chat_help::WEB_HELP)?,
        Route::Mute(command) => writeln!(out, "{}", ctx.mute.run(command))?,
        Route::Info => writeln!(out, "{INFO_ONLY_IN_PANE}")?,
        Route::Mistyped(typo) => writeln!(out, "{}", typo.notice())?,
        Route::View(args) => view::run(&args, ctx.reply_display, ctx.view_host),
        Route::Rerender(n) => rerender::run(&n, ctx.store, ctx.reply_display, ctx.resize),
        Route::Switch {
            parsed: Err(usage), ..
        }
        | Route::CloseThread {
            parsed: Err(usage), ..
        } => writeln!(out, "{usage}")?,
        Route::Send(_)
        | Route::Switch { .. }
        | Route::Surf { .. }
        | Route::ThreadOp { .. }
        | Route::CloseThread { .. }
        | Route::Shell(_)
        | Route::Open(_)
        | Route::ReadInbox(_)
        | Route::DropAllInbox
        | Route::Hold(_)
        | Route::SendIt(_)
        | Route::Stage(_)
        | Route::DropInbox(_)
        | Route::Watch(_)
        | Route::Schedule(_)
        | Route::Nudge(_)
        | Route::Ignore => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi::{fg, BOLD};
    use crate::chat::thread::thread_dir;
    use crate::highlight::Highlighter;
    use crate::markdown::MarkdownTheme;
    use crate::render::RenderContext;
    use crate::ui_theme::UiColors;
    use ralph_core::chat_memory::{history_path, parse_tool_call};
    use ralph_core::chat_stage::view::{stage_view, StageInput, StageView};
    use ralph_core::chat_stage::{Item, Kind};
    use ralph_core::chat_status::Status;
    use serde_json::{json, Value};

    fn owed_view() -> StageView {
        let items = [Item {
            id: "s1".to_string(),
            kind: Kind::Owed,
            reference: None,
            text: "send the note to the reviewer and link the screenshots".to_string(),
            created: "2026-01-01T00:00:00Z".to_string(),
            turn: 0,
        }];
        stage_view(&StageInput {
            items: &items,
            status: &Status::default(),
            thread: None,
            log_len: 0,
            merges: &[],
        })
        .unwrap()
    }

    fn shown_with(view: Option<StageView>, width: usize, color: bool) -> String {
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, color),
            theme: &theme,
            color,
            ui: UiColors::default(),
        };
        stage_shown(view, width, &display.theme.palette, color)
    }

    #[test]
    fn stage_show_prints_plain_unwrapped_lines_without_colour() {
        assert_eq!(
            shown_with(Some(owed_view()), 40, false),
            "Stage\n\nOpen\n  ● s1  owed      send the note to the reviewer and link the screenshots · ~30 turns left"
        );
    }

    #[test]
    fn stage_show_paints_tones_and_wraps_to_the_width_with_colour() {
        let text = shown_with(Some(owed_view()), 40, true);
        let palette = MarkdownTheme::default().palette;
        assert!(text.contains(&format!("{BOLD}Stage")), "{text:?}");
        assert!(text.contains(&format!("{}●", fg(palette.link))), "{text:?}");
        assert!(text.lines().count() > 4, "{text:?}");
    }

    #[test]
    fn an_empty_stage_still_prints_the_empty_line() {
        assert_eq!(shown_with(None, 80, true), "Stage: empty");
    }

    fn with_ctx<R>(dir: &Path, columns: Columns, run: impl FnOnce(&LocalRoute) -> R) -> R {
        use crate::config::FileState;
        use crate::highlight::Highlighter;
        use crate::markdown::MarkdownTheme;
        use crate::render::RenderContext;
        use crate::ui_theme::UiColors;
        use ralph_server::chat::keepalive::Stamp;
        use ralph_server::chat::session::{open_core, tuning, CoreParts};
        use ralph_server::config::AppConfig;
        use ralph_server::workers::Workers;
        use std::sync::{atomic::AtomicBool, Arc};

        let config = AppConfig::default();
        let tuning = tuning(&config.chat, None).unwrap();
        let monitor = open_core(CoreParts {
            store_dir: dir,
            store_root: dir.to_path_buf(),
            chat: &config.chat,
            tuning: &tuning,
            workers: Workers::new(dir.to_path_buf(), "ralph".into(), None),
            live: Arc::new(AtomicBool::new(false)),
            last_ping: Stamp::default(),
            run: String::new(),
            caps: ralph_core::chat_backend::CLAUDE,
        });
        let highlighter = Highlighter::new();
        let theme = MarkdownTheme::default();
        let display = Display {
            ctx: RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: UiColors::default(),
        };
        let file = FileState::of(dir.to_path_buf());
        let snapshot = ConfigSnapshot {
            warnings: vec![],
            global: file.clone(),
            store_file: file.clone(),
            store_dir: dir.to_path_buf(),
            usage: file,
            claude_dir: None,
            prompt_file: None,
            append_prompts: vec![],
            skills: vec![],
            env: vec![],
            flags: vec![],
            rows: vec![],
            effective: None,
        };
        let remote = RemoteStatus::default();
        let gate = ralph_server::subprocess::OutputGate::new();
        let ctx = LocalRoute {
            gate: &gate,
            inbox: &monitor.inbox,
            watches: &monitor.watches,
            schedule: &monitor.schedule,
            display: &display,
            reply_display: &display,
            changes: &config.changes,
            prices: &config.wire.prices,
            tickets: &config.tickets,
            store: dir,
            thread: None,
            earlier: None,
            monitor: &monitor,
            remote: &remote,
            config: &snapshot,
            columns,
            resize: &Resize::default(),
            view_host: None,
            mute: &Alerts::off(),
        };
        run(&ctx)
    }

    #[test]
    fn local_answer_routes_to_the_worker_handoff() {
        let dir = tempfile::tempdir().unwrap();
        with_ctx(dir.path(), || 80, |ctx| local_answer(ctx, dir.path()));
    }

    fn local_answer(ctx: &LocalRoute, dir: &Path) {
        use ralph_core::chat_status::{route_input, EmptySubmit};
        let mut out = Vec::new();
        let route = route_input(
            "/answer missing req once",
            0,
            &EmptySubmit::Inbox,
            &Default::default(),
        );
        run_local(route, ctx, &mut out, || {}).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "worker missing is not a running Cursor, Codex, claude or opencode worker\n"
        );
        let mut out = Vec::new();
        let route = route_input(
            "/answer missing req",
            0,
            &EmptySubmit::Inbox,
            &Default::default(),
        );
        run_local(route, ctx, &mut out, || {}).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Usage: /answer <worker> <request> <option>\n"
        );

        let mut out = Vec::new();
        let route = route_input(
            "/answer @chat stale once",
            0,
            &EmptySubmit::Inbox,
            &Default::default(),
        );
        run_local(route, ctx, &mut out, || {}).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "No matching main chat permission request.\n"
        );

        let files = ralph_core::worker::HandoffFiles::opencode(dir, "A");
        ralph_server::cursor_owner::write_file(&files.owner, "").unwrap();
        let host = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if let Ok(body) = std::fs::read_to_string(&files.answer) {
                    std::fs::remove_file(&files.answer).unwrap();
                    return body;
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let mut out = Vec::new();
        let route = route_input(
            "/answer A req once",
            0,
            &EmptySubmit::Inbox,
            &Default::default(),
        );
        run_local(route, ctx, &mut out, || {}).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "Answered the permission request of worker A.\n"
        );
        let answer = ralph_core::worker::PermissionAnswer::decode(&host.join().unwrap()).unwrap();
        assert_eq!(
            (answer.request_id.as_str(), answer.option_id.as_str()),
            ("req", "once")
        );
    }

    fn written(line: &str) -> String {
        use ralph_core::chat_status::{route_input, EmptySubmit};
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        with_ctx(
            dir.path(),
            || 80,
            |ctx| {
                let route = route_input(line, 0, &EmptySubmit::Inbox, &Default::default());
                run_local(route, ctx, &mut out, || {}).unwrap();
            },
        );
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn the_worker_list_goes_to_the_writer_it_is_given() {
        assert!(written("/workers").contains("No live workers."));
    }

    #[test]
    fn the_cost_table_goes_to_the_writer_it_is_given() {
        use ralph_core::worker_costs::args::CostsArgs;
        let dir = tempfile::tempdir().unwrap();
        let usage = dir.path().join("usage.jsonl");
        let row = json!({
            "kind": "nap", "harness": "claude", "model": "hermetic-model-7",
            "cost_usd": 0.5, "input_tokens": 1, "output_tokens": 2,
            "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0,
            "at": chrono::Utc::now().to_rfc3339(),
        });
        std::fs::write(&usage, format!("{row}\n")).unwrap();
        let mut out = Vec::new();
        with_ctx(
            dir.path(),
            || 80,
            |ctx| {
                let ledger = Ledger {
                    usage: &usage,
                    prices: ctx.prices,
                    tickets: ctx.tickets,
                };
                workers::costs(&ctx.shared(), &ledger, CostsArgs::default(), &mut out).unwrap();
            },
        );
        assert!(String::from_utf8(out).unwrap().contains("hermetic-model-7"));
    }

    fn worker_with_a_long_status(dir: &Path) {
        let owner = ralph_core::worker::HandoffFiles::opencode(dir, "GUZ-1").owner;
        ralph_server::cursor_owner::write_file(&owner, "").unwrap();
        let status = ralph_core::worker::status_path(dir, "GUZ-1");
        std::fs::create_dir_all(status.parent().unwrap()).unwrap();
        let words = "reading the tests and the fixtures before the change ".repeat(4);
        std::fs::write(status, format!("2026-01-01T00:55:00Z\n{words}\n")).unwrap();
    }

    #[test]
    fn the_worker_list_is_laid_out_for_the_width_of_the_given_columns() {
        use ralph_core::chat_status::{route_input, EmptySubmit};
        let dir = tempfile::tempdir().unwrap();
        worker_with_a_long_status(dir.path());
        let listed_at = |columns: Columns| {
            let mut out = Vec::new();
            with_ctx(dir.path(), columns, |ctx| {
                let route = route_input(
                    "/workers GUZ-1",
                    0,
                    &EmptySubmit::Inbox,
                    &Default::default(),
                );
                run_local(route, ctx, &mut out, || {}).unwrap();
            });
            String::from_utf8(out).unwrap()
        };
        let narrow = listed_at(|| 30);
        let wide = listed_at(|| 240);
        assert!(narrow.contains("GUZ-1") && wide.contains("GUZ-1"));
        assert_ne!(narrow, wide);
    }

    fn served(dir: &Path, width: u16, line: &str) -> Result<String, String> {
        use ralph_core::chat_status::{route_input, EmptySubmit};
        let mut out = Vec::new();
        with_ctx(
            dir,
            || 80,
            |ctx| {
                ctx.monitor
                    .refresh(ralph_server::chat::monitor::RefreshScope::Fast);
                let typed = TypedCommand {
                    monitor: ctx.monitor,
                    remote: ctx.remote,
                    store: ctx.store,
                    thread: None,
                    live: None,
                    width,
                    links: Default::default(),
                    line,
                };
                let route = route_input(line, 0, &EmptySubmit::Inbox, &Default::default());
                run_typed(route, &typed, &mut out, || {}).map_err(|error| error.to_string())
            },
        )?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[test]
    fn a_served_worker_list_is_laid_out_for_the_clients_width() {
        let dir = tempfile::tempdir().unwrap();
        worker_with_a_long_status(dir.path());
        for line in ["/workers", "/workers GUZ-1"] {
            let widest = |width| {
                served(dir.path(), width, line).map(|text| {
                    crate::frame::strip_ansi(&text)
                        .lines()
                        .map(|line| line.chars().count())
                        .max()
                })
            };
            let (narrow, wide) = (widest(60), widest(240));
            assert!(matches!(narrow, Ok(Some(1..=60))), "{line} {narrow:?}");
            assert!(matches!(wide, Ok(Some(61..=240))), "{line} {wide:?}");
        }
    }

    #[test]
    fn a_served_direct_message_is_delivered_once_and_recorded_once() {
        use ralph_core::chat_local::CommandRecord;
        use ralph_core::chat_status::{route_input, EmptySubmit};
        let dir = tempfile::tempdir().unwrap();
        let files = ralph_core::worker::HandoffFiles::opencode(dir.path(), "GUZ-1");
        ralph_server::cursor_owner::write_file(&files.owner, "").unwrap();
        let busy = ralph_core::worker::activity_path(dir.path(), "GUZ-1");
        ralph_server::cursor_owner::write_file(&busy, "1 running").unwrap();
        let line = "@GUZ-1 run tests";
        let printed = served(dir.path(), 80, line);
        assert_eq!(printed, Ok("Sent to worker GUZ-1; busy.\n".to_string()));
        let queued = std::fs::read_dir(&files.prompt).unwrap().count();
        let (entries, _) = Store::new(dir.path().to_path_buf()).load().unwrap();
        let route = route_input(line, 0, &EmptySubmit::Inbox, &Default::default());
        let row = CommandRecord::for_route(&route, line).row("sent");
        assert_eq!((queued, entries.len(), row.is_some()), (1, 1, false));
        assert!(entries[0].text.contains("run tests"));
    }

    #[test]
    fn a_direct_message_to_an_unknown_worker_goes_to_the_writer_it_is_given() {
        assert!(written("@GUZ-1 run tests").contains("no workers running"));
    }

    #[test]
    fn the_config_view_goes_to_the_writer_it_is_given() {
        assert!(written("/config").contains("Merged config"));
    }

    #[test]
    fn a_served_command_with_no_code_to_run_it_is_an_error_that_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut out = Vec::new();
        let ran = with_ctx(
            dir.path(),
            || 80,
            |ctx| {
                let typed = TypedCommand {
                    monitor: ctx.monitor,
                    remote: ctx.remote,
                    store: ctx.store,
                    thread: None,
                    live: None,
                    width: 80,
                    links: Default::default(),
                    line: "/help",
                };
                run_typed(Route::Help(None), &typed, &mut out, || {})
            },
        );
        assert_eq!(
            ran.map_err(|error| error.to_string()),
            Err("/help: ralph serve has no code to run it".to_string())
        );
    }

    fn recall() -> MemoryCall {
        parse_tool_call("recall", &json!({"pattern": "x"})).unwrap()
    }

    fn rows(store: &Path) -> Vec<Value> {
        std::fs::read_to_string(history_path(store))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_failed_open_of_an_existing_store_logs_an_error_row() {
        let root = tempfile::tempdir().unwrap();
        let auth = ThreadId::parse("auth").unwrap();
        let thread = thread_dir(&root.path().join("chat"), &auth);
        std::fs::create_dir_all(&thread).unwrap();
        let err = history_call(&thread, &recall(), CallSource::Slash).unwrap_err();
        let rows = rows(&thread);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["event"], "call");
        assert_eq!(rows[0]["tool"], "recall");
        assert_eq!(rows[0]["source"], "slash");
        assert_eq!(rows[0]["outcome"], "error");
        assert_eq!(rows[0]["error"], err);
    }

    #[test]
    fn a_failed_open_of_a_missing_store_logs_nothing_and_creates_nothing() {
        let root = tempfile::tempdir().unwrap();
        let auth = ThreadId::parse("auth").unwrap();
        let thread = thread_dir(&root.path().join("chat"), &auth);
        assert!(history_call(&thread, &recall(), CallSource::Cli).is_err());
        assert!(!thread.exists());
        assert!(!root.path().join("chat").exists());
    }
}
