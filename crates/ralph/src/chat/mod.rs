pub(crate) mod assemble;
mod bounded;
pub(crate) mod cell;
pub(crate) mod client_monitor;
mod config;
#[cfg(test)]
mod corrupt_tests;
mod diff;
mod direct;
mod editor;
pub(crate) mod hold;
pub(crate) mod hold_progress;
mod inbox;
mod keys;
pub(crate) mod mute;
mod nudge;
pub(crate) mod open;
mod pane;
mod prompt;
mod queue;
pub(crate) mod recap;
mod refusal;
mod remote;
pub(crate) mod rerender;
mod resize;
mod rex;
pub(crate) mod route;
mod schedule;
pub(crate) use ralph_server::chat::tag_store;
pub(crate) mod send_it;
mod sent;
pub(crate) mod session;
mod stash;
pub(crate) mod statusbar;
mod suggestion;
mod switch;
mod term_loop;
mod term_status;
pub(crate) mod terminal;
pub(crate) mod thread;
pub(crate) mod thread_cmd;
pub(crate) mod threads_pane;
pub(crate) mod tour;
pub(crate) mod view;
mod workers;

use crate::chat::assemble::{assemble, load_settings, AssembleOptions, Assembled, TurnOutput};
use crate::chat::client_monitor::{client_events, client_sink, watch_headless, watch_input};
use crate::chat::config::editor_command;
use crate::chat::editor::{build_editor, edit_mode as local_edit_mode, history, ChatCompleter};
pub(crate) use crate::chat::inbox::{drop_all, Display};
use crate::chat::keys::Keys;
use crate::chat::mute::Alerts;
use crate::chat::prompt::ChatPrompt;
use crate::chat::resize::{Resize, Watch};
use crate::chat::route::LocalRoute;
use crate::chat::schedule::approve_proposed;
use crate::chat::send_it::InboxTurn;
use crate::chat::stash::DraftStash;
use crate::chat::statusbar::{BarContext, StatusBar};
use crate::chat::suggestion::SuggestionHighlighter;
use crate::chat::switch::chat_exit;
use crate::chat::term_loop::TerminalLoop;
use crate::chat::term_status::{ClearOnDrop, TermStatus};
use crate::cli::{ChatArgs, ChatCommand};
use crate::config::{ConfigSnapshot, FileState, MermaidStyleExt, ThemeWarnings};
use crate::highlight::{Highlighter, ThemeConfig};
use crate::input_theme::suggestion_color;
use crate::markdown::{MarkdownTheme, RolePalette, ThemeRole};
use crate::program_resume::Resumer;
use crate::render::{cap_wrap_width, RenderContext, TerminalSurface};
use crate::signal;
use crate::theme_slots::ResolveColors;
use ralph_core::chat::{resolve_wrap_width, ReplyDisplay};
use ralph_core::chat_cell::resolve_cell_limits;
use ralph_core::chat_close::LoopExit;
use ralph_core::chat_edit_mode::resolve_edit_mode;
use ralph_core::chat_memory::{store_in_use_message, FxModel};
use ralph_core::chat_pair::PairId;
use ralph_core::chat_recap::live_count;
use ralph_core::chat_status::orphan_hint;
use ralph_core::chat_switch::SwitchArgv;
use ralph_core::chat_thread::ThreadId;
use ralph_core::chat_thread_model::build_model_args;
use ralph_core::chat_view::{resolve_view_target, view_host};
use ralph_core::claude_leftovers::claude_dir;
use ralph_core::inbox_alert::AlertConfig;
use ralph_core::mermaid_file::DIAGRAMS_DIR;
use ralph_core::program_resume::{ChatFlags, Departure, ResumeSetting, ResumeTarget};
use ralph_core::program_status::{
    rex_pane, RexBlock, RexPane, StatusSetting, Stdout, REX_BLOCK_ENV,
};
use ralph_core::serve_access::ConnectTarget;
use ralph_server::chat::claim::fresh_seed;
use ralph_server::chat::host::spawn_session_host;
use ralph_server::chat::memory::Store;
use ralph_server::chat::monitor::{ready_ids, RefreshScope};
use ralph_server::chat::suggestion::SuggestionCell;
use ralph_server::chat::workers_remote::RemoteStatus;
use ralph_server::chat::{memory, name};
use ralph_server::config::{resolve_chat_model, AppConfig, ChatHarness, ChatSection, ThemeSection};
use ralph_server::cursor_owner::{acp_alive_ids, resumable_ids};
use ralph_server::paths::absolute_from;
use ralph_server::warn::warn;
use ralph_server::workers::headless::ExitCleanup;
use ralph_server::workers::{canonical_store, running_workers};
use reedline::ExternalPrinter;
#[cfg(test)]
use session::resolve_store;
use session::{
    history_dir, load_custom_prompt, open_chat_dir, print_history, store_dir, PromptOutput,
};
use std::cell::RefCell;
use std::io::{self, IsTerminal};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
pub(crate) use switch::ChatExit;

pub(crate) const STORE_ENV: &str = "RALPH_CHAT_STORE";
const PROMPT_ROWS: usize = 256;
pub(crate) use ralph_server::config::{
    CELL_OUTPUT_BYTES_ENV, CELL_OUTPUT_LIMIT_ENV, WRAP_WIDTH_ENV,
};

fn resolve_rex_pane(
    setting: StatusSetting,
    stdout: Stdout,
    env: impl FnOnce(&str) -> Option<String>,
) -> Option<RexPane> {
    rex_pane(setting, stdout, rex_block(env).as_ref())
}

fn rex_block(env: impl FnOnce(&str) -> Option<String>) -> Option<RexBlock> {
    env(REX_BLOCK_ENV).as_deref().and_then(RexBlock::parse)
}

pub(crate) fn reply_style(config: &ThemeConfig) -> (Highlighter, MarkdownTheme) {
    let highlighter = Highlighter::with_config(config.clone()).unwrap_or_else(|e| {
        warn(format!("Failed to load reply theme: {e}"));
        Highlighter::new()
    });
    (highlighter, MarkdownTheme::from_config(Some(config)))
}

pub(crate) fn agent_style(
    theme: &ThemeConfig,
    section: &ThemeSection,
) -> (Highlighter, MarkdownTheme) {
    let agent = section.agent();
    let highlighter =
        Highlighter::with_config(theme.clone().merge_cli(agent.code.as_deref(), false))
            .unwrap_or_else(|e| {
                warn(format!("Failed to load agent theme: {e}"));
                Highlighter::new()
            });
    (
        highlighter,
        MarkdownTheme::new(agent.palette(ThemeRole::Agent).0),
    )
}

fn alert_config(
    args: &ChatArgs,
    chat: &ChatSection,
    terminal_status: Option<RexPane>,
) -> AlertConfig {
    AlertConfig {
        sound: chat.inbox_alert_sound && !args.no_inbox_sound,
        notification: chat.inbox_alert_notification && !args.no_inbox_notification,
        unknown_focus: chat.inbox_alert_unknown_focus,
        terminal_status,
    }
}

fn resume_target(
    thread: Option<ThreadId>,
    model: Option<String>,
    flags: ChatFlags,
) -> ResumeTarget {
    match thread {
        Some(name) => ResumeTarget::Thread { name, model, flags },
        None => ResumeTarget::Main { model, flags },
    }
}

fn departure(exit: &Result<ChatExit, Box<dyn std::error::Error>>, terminated: bool) -> Departure {
    match exit {
        Ok(ChatExit::Closed | ChatExit::ClosedToMain(..)) if !terminated => Departure::UserQuit,
        Ok(ChatExit::Switch(..)) => Departure::Switch,
        _ => Departure::Restart,
    }
}

fn run_connected(
    args: &ChatArgs,
    target: &ConnectTarget,
) -> Result<ChatExit, Box<dyn std::error::Error>> {
    let config = AppConfig::load()?;
    let wrap_cap = || {
        resolve_wrap_width(
            args.wrap_width,
            std::env::var(WRAP_WIDTH_ENV).ok().as_deref(),
            config.chat.wrap_width,
        )
    };
    if args.output {
        cap_wrap_width(wrap_cap()?);
        remote::output::run(target, config, args.follow.as_ref())?;
        return Ok(ChatExit::Quit);
    }
    let resumer = Resumer::from_env(ResumeSetting::from_bool(config.chat.program_resume));
    let pair = match (&args.pair, args.prompt) {
        (Some(id), _) => Some(id.clone()),
        (None, true) => Some(PairId::generate(fresh_seed()?)),
        (None, false) => None,
    };
    if let ConnectTarget::Socket(socket) = target {
        resumer.publish(&ResumeTarget::Connect {
            socket: std::path::absolute(socket).unwrap_or_else(|_| socket.clone()),
            no_inbox_sound: args.no_inbox_sound,
            no_inbox_notification: args.no_inbox_notification,
            pair: pair.clone(),
        });
    }
    let (editor, editor_warnings) = editor_command(
        &config.chat,
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
    );
    editor_warnings.iter().for_each(warn);
    let wrap_cap = wrap_cap()?;
    cap_wrap_width(wrap_cap);
    let setup = remote::PromptSetup {
        prefixes: config.chat.prompt_prefixes,
        recap: config.chat.resume_summary && !args.skip_summary && pair.is_none(),
        wrap_cap,
        thinking: config.chat.thinking,
        pair,
    };
    let alert = alert_config(args, &config.chat, None);
    resumer.leave(remote::run(target, config, alert, editor, setup)?);
    Ok(ChatExit::Quit)
}

fn validated_model_args(
    chat: &mut ChatSection,
    store: &Path,
    thread: Option<&ThreadId>,
    model: Option<&FxModel>,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    if let Some(model) = model.filter(|_| chat.harness != ChatHarness::Fx) {
        resolve_chat_model(chat, build_model_args(Some(model.as_str())))?;
    }
    let args = thread::open::model_args(store, thread, model.map(FxModel::as_str))?;
    if let Some(model) = model.filter(|_| chat.harness == ChatHarness::Fx) {
        chat.fx.model = model.clone();
        Ok(Vec::new())
    } else {
        Ok(args)
    }
}

pub fn run(
    args: ChatArgs,
    web: &mut crate::web::chat::Web,
) -> Result<(ChatExit, Option<ThreadId>), Box<dyn std::error::Error>> {
    if let Some(socket) = &args.connect {
        return Ok((run_connected(&args, socket)?, None));
    }
    if let Some(ChatCommand::History(history)) = args.command {
        print_history(&history_dir(args.store, args.thread.as_ref())?, &history)?;
        return Ok((chat_exit(LoopExit::History), None));
    }
    signal::ignore_sigttou();
    let (store_dir, resolved_thread) =
        open_chat_dir(args.store.clone(), args.thread.as_ref(), args.new_thread)?;
    std::fs::create_dir_all(&store_dir)?;
    web.retain_root(&store_dir, resolved_thread.as_ref());
    let store_root = canonical_store(store_dir.clone());
    ralph_server::config::set_store_layer(&store_dir);
    let store = Store::new(store_dir.clone());
    let _chat = store
        .claim_chat()?
        .map_err(|holder| store_in_use_message(&store_root, holder))?;
    let mut settings = load_settings(
        &store_dir,
        args.permission_mode.as_deref(),
        args.recent_history_tokens,
    )?;
    settings.loaded.config.chat.fx = ralph_server::config::resolve_chat_effort(
        &settings.loaded.config.chat,
        args.effort.as_ref(),
    )?;
    let model_args = validated_model_args(
        &mut settings.loaded.config.chat,
        &store_dir,
        resolved_thread.as_ref(),
        args.model.as_ref(),
    )?;
    let config = &settings.loaded.config;
    let fork = thread::open_fork(&store_dir)?;
    let flags = config::flag_settings(&args, config.chat.harness);
    let tuning = &settings.tuning;
    let cwd = settings.cwd.clone();
    let wrap_cap = resolve_wrap_width(
        args.wrap_width,
        std::env::var(WRAP_WIDTH_ENV).ok().as_deref(),
        config.chat.wrap_width,
    )?;
    cap_wrap_width(wrap_cap);
    let cell_limits = resolve_cell_limits(
        std::env::var(CELL_OUTPUT_LIMIT_ENV).ok().as_deref(),
        std::env::var(CELL_OUTPUT_BYTES_ENV).ok().as_deref(),
        config.chat.cell_output_limit,
        config.chat.cell_output_bytes,
    )?;
    let chat_config = &config.chat;
    let shown = SuggestionCell::default();
    let theme_config = ThemeConfig::from_config_and_env();
    crate::warn::set_warning_color(theme_config.ui().warning);
    crate::warn::set_notice_color(theme_config.ui().ask_ok);
    let diff_colors = *theme_config.diff();
    let tool_colors = *theme_config.tools();
    let (edit_mode, edit_mode_warning) = resolve_edit_mode(chat_config.edit_mode.as_deref());
    let (view_target, view_warning) = resolve_view_target(chat_config.view.as_deref());
    let view_host = view_host(
        view_target,
        Stdout::from_is_terminal(std::io::stdout().is_terminal()),
        view::rex_host(rex_block(|name| std::env::var(name).ok()), &store_dir),
    );
    let setting_warnings: Vec<String> = config
        .theme
        .deprecations()
        .into_iter()
        .chain(config.theme.warnings())
        .chain(config.changes.warnings())
        .chain(config.mermaid.style.warnings())
        .chain(edit_mode_warning)
        .chain(view_warning)
        .collect();
    setting_warnings.iter().for_each(warn);
    let (agent_highlighter, agent_theme) = agent_style(&theme_config, &config.theme);
    let (reply_highlighter, reply_theme) = reply_style(&theme_config);
    let prompt_files = chat_config.prompt_files(dirs::home_dir().as_deref());
    let surface = TerminalSurface::stdout();
    let color = surface.has_color();
    let (custom_prompt, prompt_warnings) =
        load_custom_prompt(&prompt_files, PromptOutput::Terminal { color });
    prompt_warnings.iter().for_each(warn);
    let thread = fork.as_ref().map(|fork| fork.name.clone());
    let thread_label = fork.as_ref().map(|fork| fork.meta.label(&fork.name));
    let caps = chat_config.capabilities;
    let image_settings = if caps.images {
        crate::render::image::detect(color)
    } else {
        None
    };
    let reply_display = ReplyDisplay::for_terminal(
        &caps.into(),
        image_settings.is_some(),
        color,
        surface.links(),
    );
    let diagrams_dir = store_dir.join(DIAGRAMS_DIR);
    let resize = Arc::new(Resize::default());
    let (gate, sink) = prompt::turn_output(
        &theme_config,
        Arc::clone(&resize),
        (
            ralph_server::config::effective_grants(&config.chat, &store_dir),
            config.chat.permissions_setting().0,
        ),
        caps.spec_ui,
        chat_config.thinking,
    )?;
    let sink = Arc::new(sink.with_diagrams(diagrams_dir.clone()));
    let rex = resolve_rex_pane(
        StatusSetting::from_bool(chat_config.terminal_status),
        Stdout::from_is_terminal(surface.is_tty()),
        |key| std::env::var(key).ok(),
    );
    let alerts = Alerts::stored(alert_config(&args, chat_config, rex), &store_dir);
    let term = Arc::new(TermStatus::new(
        rex,
        chat_config.terminal_title && surface.is_tty(),
    ));
    let assembled = assemble(AssembleOptions {
        store_dir: &store_dir,
        store_root: store_root.clone(),
        settings: &settings,
        fork,
        model_args,
        skills: &args.skills,
        worktree_dir: args.worktree_dir.clone(),
        custom_prompt,
        output: TurnOutput {
            gate,
            sink,
            reply_display,
            show_tools: surface.is_tty(),
        },
        events: client_events(alerts.clone(), Arc::clone(&term)),
    })?;
    let Assembled {
        session,
        guard,
        skill_dirs,
        start_warnings,
        model_args,
        close: _close,
    } = assembled;
    let switch_argv = SwitchArgv {
        store: thread::config_root(&store_dir),
        earlier: args.earlier.clone(),
        recent_history_tokens: args.recent_history_tokens,
        wrap_width: args.wrap_width,
        skills: args.skills.clone(),
        permission_mode: args.permission_mode.clone(),
        worktree_dir: args.worktree_dir.clone(),
        no_inbox_sound: args.no_inbox_sound,
        no_inbox_notification: args.no_inbox_notification,
        skip_summary: args.skip_summary,
    };
    let resumer = Resumer::from_env(ResumeSetting::from_bool(chat_config.program_resume));
    resumer.publish(&resume_target(
        thread.clone(),
        args.model.as_ref().map(|model| model.as_str().to_string()),
        ChatFlags {
            switch: SwitchArgv {
                store: canonical_store(switch_argv.store.clone()),
                ..switch_argv.clone()
            },
            name: args.name.clone(),
        },
    ));
    let monitor = Arc::clone(&session.core);
    let suggestions = session.turn.suggestions.clone();
    let run = session.turn.run.clone();
    let session_name = name::session_name(
        args.name.as_deref(),
        chat_config.name.as_deref(),
        &cwd,
        name::resolved_home().as_deref(),
    );
    let thread_name = thread_label.as_ref().map(|label| label.as_str());
    term.start_title(&ralph_core::chat_name::title_name(
        &session_name,
        thread_name,
    ));
    let _term_clear = ClearOnDrop(Arc::clone(&term));
    let turn = &session.turn;
    monitor.refresh(RefreshScope::Full);
    let running = running_workers(&monitor.store_dir);
    if let Some(hint) = orphan_hint(
        &ready_ids(&monitor.store_dir),
        &running,
        &acp_alive_ids(&monitor.store_dir),
        &resumable_ids(&monitor.store_dir),
    ) {
        println!("{hint}");
    }
    let sent_style = sent::SentStyle::new(
        color.then(|| crate::input_theme::to_reedline(theme_config.ui().ask_header)),
    );
    if chat_config.resume_summary && !args.skip_summary {
        let width = prompt::screen_columns();
        recap::print_recap(
            &store,
            live_count(&running),
            sent_style,
            width,
            &mut io::stdout(),
        )?;
    }
    let at_prompt = Arc::new(AtomicBool::new(false));
    let idle = Arc::new(AtomicBool::new(false));
    let headless = watch_headless(monitor.store_dir.clone());
    let stash = DraftStash::default();
    let exit_stash = stash.clone();
    let exit_store = store_dir.clone();
    watch_input(
        Arc::clone(&at_prompt),
        Arc::clone(&turn.session),
        ExitCleanup::new(monitor.watches.clone(), &headless, guard.0.clone()),
        Arc::clone(&term),
        move || exit_stash.save_before_hard_exit(&exit_store),
    );
    let highlighter = suggestion_color(&config.theme.input.resolve().0, color)
        .map(|suggestion| SuggestionHighlighter::new(shown.clone(), suggestion, sent_style));
    let printer = ExternalPrinter::new(PROMPT_ROWS);
    let prompt_sink = printer.sender();
    let resize_sink = printer.sender();
    let completer = ChatCompleter::local(
        Box::new({
            let monitor = Arc::clone(&monitor);
            move || monitor.status()
        }),
        Some(store_dir.clone()),
        Arc::clone(&monitor.inbox),
    );
    let mut editor = build_editor(
        history(&store_dir)?,
        local_edit_mode(edit_mode),
        highlighter,
        completer,
    )
    .with_submit_highlighter(Box::new(sent_style))
    .with_wrap_width(wrap_cap.map(|cap| u16::try_from(cap).unwrap_or(u16::MAX)))
    .with_external_printer(printer);
    let repaint = editor.repaint_signal();
    let _host = spawn_session_host(
        &session,
        tuning.keepalive_hours,
        Arc::clone(&idle),
        true,
        client_sink(
            Arc::clone(&monitor),
            alerts.clone(),
            Arc::clone(&term),
            move || repaint.request_repaint(),
        ),
    );
    crate::render::image::enable_images(image_settings);
    let (editor_cmd, editor_warnings) = editor_command(
        chat_config,
        std::env::var("VISUAL").ok().as_deref(),
        std::env::var("EDITOR").ok().as_deref(),
    );
    let (empty_submit, empty_warning) = chat_config.empty_submit_setting();
    let late_warnings: Vec<String> = editor_warnings
        .into_iter()
        .chain(tuning.quiet_warning.clone())
        .chain(tuning.reset_warnings.clone())
        .chain(start_warnings)
        .chain(empty_warning)
        .collect();
    late_warnings.iter().for_each(warn);
    let config_snapshot = ConfigSnapshot {
        warnings: [setting_warnings, prompt_warnings, late_warnings].concat(),
        global: FileState::of(settings.global_config.clone()),
        store_file: FileState::of(settings.store_config.clone()),
        store_dir: store_root,
        usage: FileState::of(absolute_from(&memory::usage_path(), &cwd)),
        claude_dir: dirs::home_dir()
            .map(|home| claude_dir(config.claude.config_dir.as_deref(), &home)),
        prompt_file: prompt_files.behaviour.map(FileState::of),
        append_prompts: prompt_files
            .appends
            .into_iter()
            .map(FileState::of)
            .collect(),
        skills: skill_dirs
            .iter()
            .map(|dir| FileState::of(absolute_from(dir, &cwd)))
            .collect(),
        env: config::chat_env(),
        flags,
        rows: settings.loaded.rows,
        effective: settings.loaded.effective,
    };
    let prompt = ChatPrompt {
        monitor: Arc::clone(&monitor),
        color,
        bar: StatusBar::new(
            &config.theme.status,
            chat_config,
            color,
            &BarContext {
                name: &session_name,
                thread: thread_name,
                model_args: &model_args,
                identity: Arc::clone(&turn.identity),
                alerts: alerts.clone(),
            },
        ),
        notice: RefCell::new(None),
        editor: editor_cmd,
        empty_submit,
        sent_style,
        prompt_prefixes: chat_config.prompt_prefixes,
    };
    let links = surface.links();
    let inbox_display = |color| Display {
        ctx: RenderContext::new(&agent_highlighter, color)
            .with_links(links)
            .with_diff(diff_colors)
            .with_tools(tool_colors)
            .with_diagrams(&diagrams_dir, *theme_config.ui()),
        theme: &agent_theme,
        color,
        ui: *theme_config.ui(),
    };
    let reply_display = Display {
        ctx: RenderContext::new(&reply_highlighter, color)
            .with_links(links)
            .with_spec_ui(caps.spec_ui)
            .with_diff(diff_colors)
            .with_tools(tool_colors)
            .with_diagrams(&diagrams_dir, *theme_config.ui()),
        theme: &reply_theme,
        color,
        ui: *theme_config.ui(),
    };
    let remote = RemoteStatus::default();
    let display = inbox_display(color);
    let local_route = LocalRoute {
        gate: &turn.gate,
        inbox: &monitor.inbox,
        watches: &monitor.watches,
        schedule: &monitor.schedule,
        display: &display,
        reply_display: &reply_display,
        changes: &config.changes,
        prices: &config.wire.prices,
        tickets: &config.tickets,
        store: &store_dir,
        thread: resolved_thread.as_ref(),
        earlier: args.earlier.as_ref(),
        monitor: &monitor,
        remote: &remote,
        config: &config_snapshot,
        columns: prompt::screen_columns,
        resize: &resize,
        view_host: view_host.as_ref(),
        mute: &alerts,
    };
    let skills: Vec<String> = turn.skills.iter().map(|skill| skill.name.clone()).collect();
    let keys = Keys {
        skills: &skills,
        gate: &turn.gate,
        monitor: &monitor,
        bar: &prompt.bar,
        edit_mode,
        sent_style,
        color: prompt.color,
        prompt_prefixes: chat_config.prompt_prefixes,
        local: &local_route,
        empty_submit: &prompt.empty_submit,
        store: &store_dir,
        editor: &prompt.editor,
    };
    let inbox_turn = InboxTurn {
        port: &session,
        keys: &keys,
        monitor: &monitor,
    };
    approve_proposed(&monitor.schedule, tuning.watch_timeout);
    let lp = TerminalLoop {
        session: &session,
        prompt: &prompt,
        chat_config,
        store: &store,
        run: &run,
        suggestions: &suggestions,
        shown: &shown,
        watch_timeout: tuning.watch_timeout,
        auto_hold: chat_config.auto_hold,
        color,
        display: &display,
        idle: &idle,
        store_dir: &store_dir,
        thread: resolved_thread.as_ref(),
        web,
        switch_argv,
        shell: cell::ShellState::default(),
        keys: &keys,
        cell_limits,
        in_thread: thread.is_some(),
        shown_plan: None,
        at_prompt: &at_prompt,
        prompt_sink,
        inbox_turn: &inbox_turn,
        inbox_display: &inbox_display,
        local: &local_route,
        editor,
        stash,
        pending: None,
        sending: None,
        offered: None,
        carried: Vec::new(),
        leaving: None,
        announced: Vec::new(),
        resize: &resize,
    };
    let resized = Arc::new(AtomicBool::new(false));
    let _winch = signal::arm_resize(&resized);
    let done = AtomicBool::new(false);
    let watch = Watch {
        resized: &resized,
        done: &done,
        at_prompt: &at_prompt,
        state: &resize,
        store: &store_dir,
        display: &reply_display,
        sink: resize_sink,
    };
    let exit = std::thread::scope(|scope| {
        scope.spawn(|| watch.run());
        let exit = lp.run();
        done.store(true, Ordering::SeqCst);
        resumer.leave(departure(&exit, signal::is_terminated()));
        exit
    })?;
    Ok((exit, resolved_thread))
}

#[cfg(test)]
mod model_persistence_tests {
    use super::*;
    use crate::cli::{Cli, Commands};
    use clap::Parser;
    use ralph_core::chat_thread::ThreadRef;
    use ralph_core::chat_thread_cmd::OpenOpts;

    #[test]
    fn rejected_thread_model_does_not_change_stored_metadata() {
        let root = tempfile::tempdir().unwrap();
        let opts = OpenOpts {
            name: ThreadRef::parse("auth").unwrap(),
            new: false,
            auto: None,
            model: Some("haiku".into()),
        };
        let (_, id) = thread::open::prepare_open(root.path(), &opts).unwrap();
        let dir = thread::thread_dir(root.path(), &id);
        let Some(Commands::Chat(args)) =
            Cli::try_parse_from(["ralph", "chat", "--thread", "auth", "--model", "gpt-5"])
                .unwrap()
                .command
        else {
            panic!("expected chat")
        };
        let before = thread::read_meta(&dir).unwrap().model;
        assert_eq!(before.as_deref(), Some("haiku"));
        let mut chat = ChatSection::default();
        let error = validated_model_args(&mut chat, root.path(), Some(&id), args.model.as_ref())
            .unwrap_err();
        assert!(error.to_string().contains("claude"));
        assert_eq!(thread::read_meta(&dir).unwrap().model, before);
    }
}

#[cfg(test)]
mod rex_status_tests {
    use super::resolve_rex_pane;
    use ralph_core::program_status::{StatusSetting, Stdout};

    #[test]
    fn rex_pane_with_rex_block_enables_terminal_status() {
        let env = |key: &str| match key {
            "REX_BLOCK" => Some("blk-1".to_string()),
            "REX_SERVER" => Some("/tmp/rex.sock".to_string()),
            "TERM_PROGRAM" => Some("rex".to_string()),
            _ => None,
        };
        assert!(resolve_rex_pane(StatusSetting::Enabled, Stdout::Tty, env).is_some());
    }

    #[test]
    fn empty_or_missing_rex_block_disables_terminal_status() {
        let empty = |key: &str| (key == "REX_BLOCK").then(String::new);
        assert_eq!(
            resolve_rex_pane(StatusSetting::Enabled, Stdout::Tty, empty),
            None
        );

        let missing = |key: &str| match key {
            "REX_SERVER" => Some("/tmp/rex.sock".to_string()),
            "TERM_PROGRAM" => Some("rex".to_string()),
            _ => None,
        };
        assert_eq!(
            resolve_rex_pane(StatusSetting::Enabled, Stdout::Tty, missing),
            None
        );
    }
}

#[cfg(test)]
mod tests;
