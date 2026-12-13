use crate::chat::thread;
use crate::config::{load_for_chat, ChatLoad};
use crate::signal;
use ralph_core::chat::{CustomPrompt, ReplyImages};
use ralph_core::chat_process::{run_id, SessionKey};
use ralph_core::chat_thread_model::build_model_args;
use ralph_core::claude_leftovers::claude_dir;
use ralph_core::claude_md::{
    chat_project_excludes, claude_md_paths, git_root, inline_claude_md, Layout, Loaded,
};
use ralph_core::snapshot::snapshots_enabled;
use ralph_core::turn_event::TurnSink;
use ralph_core::worker::{AgyLaunchMode, ClaudeMode, ATTACHMENTS_DIR};
use ralph_server::chat::agy::{acp_servers, AgySlot};
use ralph_server::chat::backend::{ChatBackend, ClaudeSlot};
use ralph_server::chat::fork::Fork;
use ralph_server::chat::fx::{FxChatMcp, FxSlot};
use ralph_server::chat::keepalive::Stamp;
use ralph_server::chat::memory::Store;
use ralph_server::chat::send_it::SendIt;
use ralph_server::chat::session::{
    open_core, serve, tuning, CoreParts, Emit, Session, Tuning, Wiring, WiringConfig,
};
use ralph_server::chat::snapshots::TurnSnapshots;
use ralph_server::chat::socket::serve::SocketGuard;
use ralph_server::chat::suggestion::SuggestionCell;
use ralph_server::chat::turn::Turn;
use ralph_server::config::{
    ignored_extras, memory_pass_notes, resolve_chat_model, ChatModel, ChatPermissionMode,
    CHAT_AGY_DEFAULT_PERMISSION_MODE, CHAT_DEFAULT_PERMISSION_MODE,
};
use ralph_server::invoke::Isolation;
use ralph_server::paths::{absolute_from, config_path};
use ralph_server::subprocess::OutputGate;
use ralph_server::watches::CloseGuard;
use ralph_server::workers::{running_workers, Workers};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};

pub(crate) struct Settings {
    pub exe: PathBuf,
    pub cwd: PathBuf,
    pub global_config: PathBuf,
    pub store_config: PathBuf,
    pub loaded: ChatLoad,
    pub permission_mode: ChatPermissionMode,
    pub tuning: Tuning,
}

impl Settings {
    fn claude_permission_mode(&self) -> ClaudeMode {
        match self.permission_mode {
            ChatPermissionMode::Claude(mode) => mode,
            ChatPermissionMode::Agy(_) | ChatPermissionMode::Fx(_) => CHAT_DEFAULT_PERMISSION_MODE,
        }
    }

    fn agy_launch_mode(&self) -> AgyLaunchMode {
        match self.permission_mode {
            ChatPermissionMode::Agy(mode) => mode,
            ChatPermissionMode::Claude(_) | ChatPermissionMode::Fx(_) => {
                AgyLaunchMode::Interactive(CHAT_AGY_DEFAULT_PERMISSION_MODE)
            }
        }
    }
}

pub(crate) fn load_settings(
    store_dir: &Path,
    permission_mode: Option<&str>,
    recent_history_tokens: Option<usize>,
) -> Result<Settings, Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let cwd = std::env::current_dir()?;
    let global_config = absolute_from(&config_path(), &cwd);
    let store_config = thread::store_config_path(store_dir);
    let loaded = load_for_chat(&global_config, &store_config)?;
    let permission_mode = loaded.config.active_chat_permission_mode(
        permission_mode,
        std::env::var(ralph_server::invoke::CHAT_PERMISSION_MODE_ENV)
            .ok()
            .as_deref(),
    )?;
    let tuning = tuning(&loaded.config.chat, recent_history_tokens)?;
    Ok(Settings {
        exe,
        cwd,
        global_config,
        store_config,
        loaded,
        permission_mode,
        tuning,
    })
}

pub(crate) struct TurnOutput {
    pub gate: Arc<OutputGate>,
    pub sink: Arc<dyn TurnSink>,
    pub reply_images: ReplyImages,
    pub show_tools: bool,
}

pub(crate) struct AssembleOptions<'a> {
    pub store_dir: &'a Path,
    pub store_root: PathBuf,
    pub settings: &'a Settings,
    pub fork: Option<Fork>,
    pub model_args: Vec<String>,
    pub skills: &'a [PathBuf],
    pub worktree_dir: Option<String>,
    pub custom_prompt: CustomPrompt,
    pub output: TurnOutput,
    pub events: Emit,
}

pub(crate) struct Assembled {
    pub session: Session,
    pub guard: SocketGuard,
    pub skill_dirs: Vec<PathBuf>,
    pub start_warnings: Vec<String>,
    pub model_args: Vec<String>,
    pub close: CloseGuard,
}

pub(crate) fn assemble(options: AssembleOptions) -> Result<Assembled, Box<dyn std::error::Error>> {
    let (store_dir, settings) = (options.store_dir, options.settings);
    std::fs::create_dir_all(store_dir.join(ATTACHMENTS_DIR))?;
    let config = &settings.loaded.config;
    let wiring = Wiring::open(&WiringConfig {
        store_dir,
        exe: &settings.exe,
        config,
        cli_skills: options.skills,
        home: dirs::home_dir().as_deref(),
    })?;
    assemble_with_wiring(options, wiring)
}

fn assemble_with_wiring(
    options: AssembleOptions,
    mut wiring: Wiring,
) -> Result<Assembled, Box<dyn std::error::Error>> {
    let (store_dir, settings) = (options.store_dir, options.settings);
    let config = &settings.loaded.config;
    let chat_config = &config.chat;
    let isolation = Isolation::for_chat(
        chat_config,
        &settings.cwd,
        config.claude.config_dir.as_deref(),
    );
    let live = Arc::new(AtomicBool::new(false));
    let key = options.fork.as_ref().map_or(SessionKey::Main, |fork| {
        SessionKey::Thread(fork.name.clone())
    });
    let run = run_id(std::process::id(), &key, chrono::Utc::now());
    let last_ping: Stamp = Arc::default();
    let (backend, model_args): (Arc<dyn ChatBackend>, Vec<String>) =
        match resolve_chat_model(chat_config, options.model_args)? {
            ChatModel::Claude(model_args) => (
                Arc::new(ClaudeSlot {
                    system_prompt_file: wiring.system_prompt_file.clone(),
                    permission_mode: settings.claude_permission_mode(),
                    mcp_args: std::mem::take(&mut wiring.mcp_args),
                    plugin_args: std::mem::take(&mut wiring.plugin_args),
                    model_args: model_args.clone(),
                    isolation,
                }),
                model_args,
            ),
            ChatModel::Fx(selection) => {
                let mcp = FxChatMcp::from_claude_config(&wiring.runtime_files.mcp_config_bytes)?;
                let permissions = match settings.permission_mode {
                    ChatPermissionMode::Fx(mode) => mode,
                    _ => return Err("fx chat requires fx permissions".into()),
                };
                let model_args = build_model_args(Some(selection.model.as_str()));
                (
                    Arc::new(FxSlot {
                        cwd: settings.cwd.clone(),
                        selection,
                        permissions,
                        mcp,
                        claude_md: acp_claude_md(config, &settings.cwd),
                    }),
                    model_args,
                )
            }
            ChatModel::Agy { model, effort } => {
                let (servers, policy) = acp_servers(&wiring.runtime_files.mcp_config_bytes)?;
                let model_args = build_model_args(model.as_deref());
                (
                    Arc::new(AgySlot {
                        cwd: settings.cwd.clone(),
                        files_dir: wiring.runtime_files.files_dir.clone(),
                        skills: wiring.skills.clone(),
                        model,
                        effort,
                        launch_mode: settings.agy_launch_mode(),
                        servers,
                        policy,
                        claude_md: acp_claude_md(config, &settings.cwd),
                    }),
                    model_args,
                )
            }
        };
    let caps = backend.capabilities();
    let snapshots = TurnSnapshots::open(
        snapshots_enabled(Some(config.changes.enabled)),
        store_dir,
        &settings.cwd,
    );
    let monitor = Arc::new(open_core(CoreParts {
        store_dir,
        store_root: options.store_root,
        chat: chat_config,
        tuning: &settings.tuning,
        workers: Workers::new(
            store_dir.to_path_buf(),
            settings.exe.clone(),
            options.worktree_dir,
        ),
        live: Arc::clone(&live),
        last_ping,
        run: run.clone(),
        caps,
    }));
    let roster = {
        let (monitor, store) = (Arc::clone(&monitor), Store::new(store_dir.to_path_buf()));
        move || {
            crate::chat::workers::tool_report(
                &store,
                &running_workers(&monitor.store_dir),
                &monitor.status().workers,
                monitor.inbox.peek().ok().as_deref(),
                chrono::Utc::now(),
            )
        }
    };
    let (send_it_limits, send_it_warnings) = chat_config.send_it_setting();
    let start_warnings = send_it_warnings
        .into_iter()
        .chain(agy_ignored_warning(&ignored_extras(
            config,
            chat_config.harness,
        )))
        .chain(memory_pass_notes(config))
        .collect();
    let send_it = SendIt::new(store_dir, send_it_limits, options.events)?;
    let close = monitor.watches.close_guard();
    monitor.watches.restore();
    let socket = serve(&monitor, wiring.socket, &send_it, roster);
    let turn = Turn {
        store: Store::new(store_dir.to_path_buf()),
        store_dir: store_dir.to_path_buf(),
        fork: options.fork,
        runtime_files: wiring.runtime_files,
        socket,
        skills: std::mem::take(&mut wiring.skills),
        custom_prompt: options.custom_prompt,
        reply_images: options.output.reply_images,
        capabilities: chat_config.capabilities.into(),
        backend,
        session: Arc::new(Mutex::new(None)),
        process_turns: AtomicU64::new(0),
        reset: Mutex::new(None),
        live,
        reset_limits: settings.tuning.reset_limits,
        recent_history_tokens: settings.tuning.recent_history_tokens,
        gate: options.output.gate,
        run,
        suggestions: SuggestionCell::default(),
        last_turn_end: Arc::default(),
        identity: Arc::default(),
        last_cost_usd: Mutex::new(None),
        timing: Mutex::default(),
        seen_len: Mutex::new(None),
        status: {
            let monitor = Arc::clone(&monitor);
            Box::new(move || monitor.status())
        },
        stage_mark: Mutex::new(None),
        sink: options.output.sink,
        show_tools: options.output.show_tools,
        terminated: signal::is_terminated,
        exe: Some(settings.exe.clone()),
    };
    let session = Session {
        turn,
        core: monitor,
        send_it,
        limits: send_it_limits,
        snapshots,
    };
    Ok(Assembled {
        session,
        guard: wiring.guard,
        skill_dirs: wiring.skill_dirs,
        start_warnings,
        model_args,
        close,
    })
}

fn acp_claude_md(config: &ralph_server::config::AppConfig, cwd: &Path) -> String {
    let home = dirs::home_dir();
    let user_dir = home
        .as_deref()
        .filter(|_| config.chat.user_claude_md)
        .map(|home| claude_dir(config.claude.config_dir.as_deref(), home));
    let root = git_root(cwd, &|dir| dir.join(".git").exists());
    let excludes = if config.chat.project_claude_md {
        Vec::new()
    } else {
        chat_project_excludes(cwd)
    };
    let paths = claude_md_paths(&Layout {
        git_root: &root,
        cwd,
        user_dir: user_dir.as_deref(),
        excludes: &excludes,
    });
    inline_claude_md(&paths, home.as_deref(), &|path| {
        let path = path.canonicalize().ok()?;
        let text = std::fs::read_to_string(&path).ok()?;
        Some(Loaded { path, text })
    })
}

fn agy_ignored_warning(extras: &[String]) -> Option<String> {
    (!extras.is_empty()).then(|| format!("chat on agy ignores: {}", extras.join("; ")))
}

#[cfg(test)]
mod fx_replays {
    use clap::Parser;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    #[derive(Clone, Copy)]
    enum Case {
        Legacy(usize),
        Static(usize),
        Switches,
    }

    const CASES: [Case; 8] = [
        Case::Legacy(65_535),
        Case::Legacy(65_536),
        Case::Legacy(65_537),
        Case::Legacy(90_000),
        Case::Static(65_535),
        Case::Static(65_536),
        Case::Static(65_537),
        Case::Switches,
    ];

    #[test]
    fn fx_replays_long_history() {
        let test = std::thread::current().name().unwrap().to_string();
        if let Ok(index) = std::env::var("RALPH_LONG_CASE") {
            long_replay_child(CASES[index.parse::<usize>().unwrap()]);
            return;
        }
        for index in 0..CASES.len() {
            let dir = tempfile::Builder::new()
                .prefix("rf-")
                .tempdir_in("/tmp")
                .unwrap();
            let root = dir.path();
            for name in ["bin", "home", "config", "store", "run"] {
                std::fs::create_dir(root.join(name)).unwrap();
            }
            std::fs::create_dir(root.join("store").join(ralph_core::worker::ATTACHMENTS_DIR))
                .unwrap();
            std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700))
                .unwrap();
            let fx = root.join("bin/fx");
            std::fs::write(&fx, FX_REPLAY).unwrap();
            std::fs::set_permissions(&fx, std::fs::Permissions::from_mode(0o755)).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &test, "--nocapture"])
                .env_clear()
                .env("RALPH_LONG_CASE", index.to_string())
                .env("HOME", root.join("home"))
                .env("RALPH_CONFIG_DIR", root.join("config"))
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", root.join("bin").display()),
                )
                .current_dir(root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "case {index}:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    fn seed_history(root: &std::path::Path) {
        use ralph_core::chat_memory::{encode_entry, NewEntry, Role};
        let log: String = (0..256)
            .map(|i| {
                encode_entry(&NewEntry {
                    role: Role::User,
                    at: "2026-01-01T00:00:00Z".into(),
                    text: format!("entry {i}"),
                })
                .unwrap()
            })
            .collect();
        std::fs::write(root.join("store/log.jsonl"), log).unwrap();
    }

    fn write_tree(root: &std::path::Path, padding: usize) {
        use ralph_core::chat::VIEW_LINES;
        use ralph_core::chat_memory::{cover, encode_record, Node};
        let selected = *cover(256, VIEW_LINES)
            .iter()
            .find(|node| node.hi - node.lo > 1)
            .unwrap();
        let mut records = String::new();
        for size in [2, 4, 8, 16, 32, 64, 128, 256] {
            for lo in (0..256).step_by(size) {
                let node = Node::new(lo, lo + size).unwrap();
                let summary = if node == selected {
                    format!("MEMORY-😀{}", "x".repeat(padding))
                } else {
                    format!("summary {lo}-{size}")
                };
                records.push_str(&encode_record(node, &summary).unwrap());
            }
        }
        std::fs::write(root.join("store/tree.jsonl"), records).unwrap();
    }

    fn long_replay_child(case: Case) {
        use super::*;
        use ralph_core::cancel::CancelToken;
        use ralph_core::chat::{OpeningMemory, VIEW_LINES};
        use ralph_core::chat_memory::{split_view, Trigger};
        use ralph_core::claude_md::append_claude_md;
        use ralph_core::turn_event::TurnEvent;
        use ralph_server::chat::skills::write_mcp_config;
        use ralph_server::chat::socket::serve::ChatSocket;
        use ralph_server::chat::turn::TurnOutcome;
        use serde_json::Value;

        #[derive(Default)]
        struct Sink(Mutex<Vec<TurnEvent>>);
        impl TurnSink for Sink {
            fn emit(&self, event: TurnEvent) {
                self.0.lock().unwrap().push(event);
            }
        }
        let root = std::env::current_dir().unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("bin/fx")).unwrap(),
            FX_REPLAY
        );
        assert_eq!(
            std::fs::canonicalize(std::env::var_os("HOME").unwrap()).unwrap(),
            root.join("home")
        );
        assert_eq!(
            std::fs::canonicalize(std::env::var_os("RALPH_CONFIG_DIR").unwrap()).unwrap(),
            root.join("config")
        );
        let switches = matches!(case, Case::Switches);
        std::fs::write(root.join("config/config.toml"), format!("[workers]\nshell = 'none'\n[chat]\nharness = 'fx'\nrecent_history_tokens = 0\nuser_claude_md = {}\nproject_claude_md = {}\n", !switches, !switches)).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::create_dir(root.join("home/.claude")).unwrap();
        std::fs::write(root.join("home/.claude/CLAUDE.md"), "USER-RULE").unwrap();
        std::fs::write(root.join("CLAUDE.md"), "PROJECT-RULE\n@import.md").unwrap();
        std::fs::write(root.join("import.md"), "IMPORT-RULE😀").unwrap();
        let settings = load_settings(&root.join("store"), None, Some(0)).unwrap();
        let custom = CustomPrompt {
            behaviour: Some("CUSTOM-RULE".into()),
            ..Default::default()
        };
        let images = ReplyImages::Off;
        let caps = settings.loaded.config.chat.capabilities.into();
        seed_history(&root);
        write_tree(&root, 0);
        let store = Store::new(root.join("store"));
        let (entries, tree) = store.load().unwrap();
        let split = split_view(&entries, &tree, VIEW_LINES, 0);
        assert_eq!(entries.len(), 256);
        assert!(split.older.iter().any(|line| line.contains("MEMORY-😀")));
        let claude = acp_claude_md(&settings.loaded.config, &root);
        if let Case::Legacy(target) = case {
            let base = append_claude_md(
                &ralph_core::chat::turn_system_prompt(&custom, images, &caps, &split.older),
                &claude,
            )
            .len();
            write_tree(&root, target.checked_sub(base).unwrap());
        }
        if let Case::Static(target) = case {
            let base = append_claude_md(
                OpeningMemory::FirstTurn(&split)
                    .render(&custom, images, &caps)
                    .system
                    .as_str(),
                &claude,
            )
            .len();
            let pad = target.checked_sub(base).unwrap();
            std::fs::write(
                root.join("import.md"),
                format!("IMPORT-RULE😀{}", "x".repeat(pad)),
            )
            .unwrap();
        }
        let (entries, tree) = store.load().unwrap();
        let split = split_view(&entries, &tree, VIEW_LINES, 0);
        let claude = acp_claude_md(&settings.loaded.config, &root);
        let parts = OpeningMemory::FirstTurn(&split).render(&custom, images, &caps);
        let expected_system = append_claude_md(parts.system.as_str(), &claude);
        if let Case::Legacy(target) = case {
            assert_eq!(
                append_claude_md(
                    &ralph_core::chat::turn_system_prompt(&custom, images, &caps, &split.older),
                    &claude
                )
                .len(),
                target
            );
        }
        if let Case::Static(target) = case {
            assert_eq!(expected_system.len(), target);
        }
        if switches {
            assert!(claude.is_empty());
        } else {
            assert!(claude.find("USER-RULE").unwrap() < claude.find("PROJECT-RULE").unwrap());
            assert!(claude.find("PROJECT-RULE").unwrap() < claude.find("IMPORT-RULE😀").unwrap());
        }
        let expected_history = std::iter::once("Older chat, compressed, oldest first:".to_string())
            .chain(
                split
                    .older
                    .iter()
                    .map(|line| ralph_core::sanitize::strip_controls(line).into_owned()),
            )
            .chain(split.middle.iter().cloned())
            .chain(split.tail.iter().cloned())
            .collect::<Vec<_>>();
        assert_eq!(parts.history.as_slice(), expected_history);
        let expected_first = format!("{}\n\nNew message:\nfirst", expected_history.join("\n"));
        let socket = ChatSocket::bind(&root.join("store"), &root.join("run")).unwrap();
        let guard = SocketGuard(socket.files().clone());
        let imported = ralph_core::chat::select_servers(&serde_json::json!({}), &[]);
        let mcp = write_mcp_config(
            &root.join("store"),
            socket.files_dir(),
            socket.path(),
            &settings.exe,
            &imported,
        )
        .unwrap();
        let wiring = Wiring {
            socket,
            guard,
            mcp_args: mcp.args,
            runtime_files: mcp.files,
            system_prompt_file: root.join("unused"),
            skill_dirs: vec![],
            skills: vec![],
            plugin_args: vec![],
        };
        let sink = Arc::new(Sink::default());
        let cancel = CancelToken::default();
        let on_blocked = cancel.clone();
        let gate = OutputGate::pushing(
            Default::default(),
            Arc::new(move |content| {
                assert!(content.tool.contains("mcptools"));
                on_blocked.cancel();
                true
            }),
        );
        let mut assembled = assemble_with_wiring(
            AssembleOptions {
                store_dir: &root.join("store"),
                store_root: root.join("store"),
                settings: &settings,
                fork: None,
                model_args: vec![],
                skills: &[],
                worktree_dir: None,
                custom_prompt: custom.clone(),
                output: TurnOutput {
                    gate: Arc::new(gate),
                    sink: sink.clone(),
                    reply_images: images,
                    show_tools: false,
                },
                events: Arc::new(|_| {}),
            },
            wiring,
        )
        .unwrap();
        assembled.session.turn.exe = None;
        let turn = &assembled.session.turn;
        let run = |message: &str| {
            turn.run(Trigger::User, &[message.into()], message, &cancel)
                .unwrap()
        };
        let outcome = run("first");
        if matches!(case, Case::Static(65_537)) {
            assert_eq!(outcome, TurnOutcome::Unanswered);
            assert!(!root.join("argv").exists());
            assert!(sink.0.lock().unwrap().iter().any(|event| matches!(event, TurnEvent::Warning(message) if message.contains("65537 bytes") && message.contains("65,536 bytes"))));
            return;
        }
        assert_eq!(outcome, TurnOutcome::Replied);
        assert_eq!(run("second"), TurnOutcome::Replied);
        turn.session.lock().unwrap().take();
        let (entries, tree) = store.load().unwrap();
        let reopened = split_view(&entries, &tree, VIEW_LINES, 0);
        let history = OpeningMemory::FirstTurn(&reopened)
            .render(&custom, images, &caps)
            .history;
        let expected_reopen = format!("{}\n\nNew message:\nthird", history.as_slice().join("\n"));
        assert_eq!(run("third"), TurnOutcome::Replied);
        if matches!(case, Case::Legacy(90_000)) {
            assert_eq!(run("CANCEL-GRACEFUL"), TurnOutcome::Unanswered);
        }
        let wire: Vec<Value> = std::fs::read_to_string(root.join("wire"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let opening = wire
            .iter()
            .find(|msg| msg["method"] == "session/new")
            .unwrap();
        assert_eq!(
            opening["params"]["systemPrompt"][0]["text"],
            expected_system
        );
        assert_eq!(opening["params"]["_meta"]["fx"]["profileMcpServers"], true);
        assert_eq!(opening["params"]["mcpServers"][0]["name"], "ralph-chat");
        assert_eq!(
            wire.iter()
                .filter(|msg| msg["method"] == "session/new")
                .count(),
            2
        );
        assert!(wire
            .iter()
            .any(|msg| msg["id"] == 91 && msg["result"]["outcome"]["optionId"] == "allow_once"));
        if matches!(case, Case::Legacy(90_000)) {
            assert!(wire.iter().any(|msg| msg["method"] == "session/cancel"));
            assert!(wire.iter().any(
                |msg| msg["id"] == 90 && msg["result"]["outcome"]["optionId"] == "reject_once"
            ));
        }
        let (saved, _) = store.load().unwrap();
        assert_eq!(
            saved
                .iter()
                .filter(|entry| entry.text == "REPLAY-ANSWER")
                .count(),
            3
        );
        let ledger = std::fs::read_to_string(root.join("config/usage.jsonl")).unwrap();
        let rows: Vec<Value> = ledger
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        for row in rows {
            assert_eq!(row["input_tokens"], 2129);
            assert_eq!(row["cache_read_input_tokens"], 4913);
            assert_eq!(row["output_tokens"], 52);
            assert_eq!(row["reasoning_tokens"], 33);
            assert_eq!(row["model"], "actual-replay-model");
        }
        let prompts: Vec<_> = wire
            .iter()
            .filter(|msg| msg["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts[0]["params"]["prompt"][0]["text"], expected_first);
        assert_eq!(prompts[1]["params"]["prompt"][0]["text"], "second");
        assert_eq!(prompts[2]["params"]["prompt"][0]["text"], expected_reopen);
    }

    #[test]
    fn fx_chat_cli_replays_custom_model() {
        replay("chat");
    }

    #[test]
    fn fx_serve_replays_two_turns() {
        replay("serve");
    }

    fn replay(mode: &str) {
        let thread = std::thread::current();
        let test = thread.name().unwrap();
        if std::env::var("RALPH_FX_REPLAY_CHILD").as_deref() == Ok(test) {
            let store = std::env::current_dir().unwrap().join("store");
            if mode == "serve" {
                crate::serve::run(crate::cli::ServeArgs { store }).unwrap();
            } else {
                let Some(crate::cli::Commands::Chat(args)) = crate::cli::Cli::try_parse_from([
                    "ralph",
                    "chat",
                    "--store",
                    store.to_str().unwrap(),
                    "--model",
                    "gpt-5",
                    "--no-inbox-sound",
                    "--no-inbox-notification",
                ])
                .unwrap()
                .command
                else {
                    panic!("expected chat")
                };
                crate::chat::run(args, &mut crate::web::chat::Web::default()).unwrap();
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for path in ["bin", "home", "config", "store"] {
            std::fs::create_dir(root.join(path)).unwrap();
        }
        std::fs::write(
            root.join("config/config.toml"),
            "[workers]\nshell = 'none'\n[chat]\nharness = 'fx'\nmcp_servers = ['mcptools']\n",
        )
        .unwrap();
        if mode == "serve" {
            std::fs::write(root.join("home/.claude.json"),
                r#"{"mcpServers":{"mcptools":{"command":"mcptools","args":["mcp","stdio","--code-mode"]}}}"#).unwrap();
        }
        let fx = root.join("bin/fx");
        std::fs::write(&fx, FX_REPLAY).unwrap();
        std::fs::set_permissions(&fx, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new("/usr/bin/python3")
            .args(["-c", CONTROLLER])
            .arg(std::env::current_exe().unwrap())
            .args([
                test,
                mode,
                &ralph_server::chat::serve_proto::VERSION.to_string(),
            ])
            .env_clear()
            .env("RALPH_FX_REPLAY_CHILD", test)
            .env("HOME", root.join("home"))
            .env("RALPH_CONFIG_DIR", root.join("config"))
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", root.join("bin").display()),
            )
            .current_dir(root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            std::fs::read_to_string(root.join("stderr")).unwrap_or_default()
        );
    }

    const FX_REPLAY: &str = r##"#!/usr/bin/python3
import json, os, sys
root = os.getcwd()
with open(root + '/argv', 'a') as f: f.write(json.dumps(sys.argv[1:]) + '\n')
def send(x): print(json.dumps(x), flush=True)
pending = None
mode = None
def ask(name, ident):
    send({'jsonrpc':'2.0','id':ident,'method':'session/request_permission','params':{'sessionId':'replay','toolCall':{'toolCallId':str(ident),'name':name,'title':name,'kind':'other','status':'pending','rawInput':{'code':'return 2+2','allowWrites':True}},'options':[{'optionId':'allow_once','name':'Allow once','kind':'allow_once'},{'optionId':'reject_once','name':'Reject','kind':'reject_once'}]}})
for line in sys.stdin:
    msg = json.loads(line)
    with open(root + '/wire', 'a') as f: f.write(json.dumps(msg) + '\n')
    method = msg.get('method')
    if method == 'initialize':
        result = {'protocolVersion': 1, 'agentCapabilities': {'sessionCapabilities': {'systemPrompt': {}}}}
    elif method == 'session/new':
        size = len('\n\n'.join(block['text'] for block in msg['params']['systemPrompt']).encode('utf-8'))
        if size > 65536:
            send({'jsonrpc':'2.0','id':msg['id'],'error':{'code':-32602,'message':f'systemPrompt exceeds the 64 KiB limit: {size} bytes'}})
            continue
        result = {'sessionId': 'replay', 'configOptions':[{'id':'model','currentValue':'actual-replay-model'}]}
    elif method == 'session/prompt':
        text = msg['params']['prompt'][0]['text']
        if text.endswith('EXIT'): os._exit(0)
        send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'replay','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'REPLAY-ANSWER'}}}})
        if 'CANCEL-GRACEFUL' in text or 'CANCEL-HUNG' in text:
            pending = msg['id']
            mode = 'hung' if 'CANCEL-HUNG' in text else 'graceful'
            ask('mcp_mcptools_execute', 90)
            continue
        if text.endswith('first'):
            pending = msg['id']
            ask('mcp_ralph-chat_probe_echo', 91)
            continue
        result = {'stopReason':'end_turn','usage':{'inputTokens':7042,'outputTokens':52,'cacheReadTokens':4913,'reasoningTokens':33}}
    elif method == 'session/cancel':
        if mode == 'graceful':
            send({'jsonrpc':'2.0','id':pending,'result':{'stopReason':'cancelled'}})
        continue
    elif msg.get('id') == 91:
        send({'jsonrpc':'2.0','id':pending,'result':{'stopReason':'end_turn','usage':{'inputTokens':7042,'outputTokens':52,'cacheReadTokens':4913,'reasoningTokens':33}}})
        continue
    else:
        continue
    send({'jsonrpc':'2.0','id':msg['id'],'result':result})
"##;

    const CONTROLLER: &str = r#"
import fcntl, json, os, pathlib, pty, select, signal, socket, struct, subprocess, sys, termios, time
exe, test, mode, version = sys.argv[1:]
root = pathlib.Path.cwd()
def rows(name): return [json.loads(line) for line in (root / name).read_text().splitlines()]
def expired(*args): raise TimeoutError('replay exceeded 35 seconds: ' + repr(globals().get('text', b'')))
signal.signal(signal.SIGALRM, expired)
signal.alarm(35)
p = None
try:
    if mode == 'chat':
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 24, 100, 0, 0))
        def setup():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
        p = subprocess.Popen([exe, '--exact', test, '--nocapture'], stdin=slave, stdout=slave, stderr=slave, preexec_fn=setup)
        os.close(slave)
        text, sent, quit_sent = b'', False, False
        while p.poll() is None:
            if not sent and b'Ctrl+D quit' in text:
                os.write(master, b'hello\r')
                sent = True
            if not quit_sent and b'REPLAY-ANSWER' in text and b'Ctrl+D quit' in text.split(b'REPLAY-ANSWER', 1)[1]:
                os.write(master, b'\x04')
                quit_sent = True
            if select.select([master], [], [], 0.05)[0]:
                try: chunk = os.read(master, 65536)
                except OSError: break
                text += chunk
                if b'\x1b[6n' in chunk: os.write(master, b'\x1b[24;1R' * chunk.count(b'\x1b[6n'))
        assert p.wait(timeout=3) == 0 and b'REPLAY-ANSWER' in text, text.decode(errors='replace')
        os.close(master)
    else:
        with open('stderr', 'w') as err:
            p = subprocess.Popen([exe, '--exact', test, '--nocapture'], stdout=subprocess.DEVNULL, stderr=err, start_new_session=True)
        address = None
        while address is None:
            assert p.poll() is None, (root / 'stderr').read_text()
            address = next((line.split('listening on ')[1] for line in (root / 'stderr').read_text().splitlines() if 'listening on ' in line), None)
            if address is None: time.sleep(0.025)
        def connect():
            sock = socket.socket(socket.AF_UNIX)
            sock.settimeout(10)
            sock.connect(address)
            return sock, sock.makefile('r')
        def send(sock, ident, body):
            sock.sendall((json.dumps({'v':int(version), 'id':ident, 'body':body}) + '\n').encode())
        sock, reader = connect()
        send(sock, 1, {'type':'hello', 'proto':int(version)})
        assert json.loads(reader.readline())['body']['type'] == 'hello'
        for ident, prompt in enumerate(['first', 'second', 'CANCEL-GRACEFUL', 'CANCEL-HUNG', 'after', 'EXIT', 'recovered'], 2):
            send(sock, ident, {'type':'send', 'thread':None, 'text':prompt})
            replies, started = [], None
            while True:
                reply = json.loads(reader.readline())
                assert reply['id'] == ident, reply
                replies.append(reply['body'])
                if reply['body']['type'] == 'blocked':
                    assert prompt.startswith('CANCEL-'), replies
                    assert sum(m.get('id') == 90 for m in rows('wire')) == int(prompt == 'CANCEL-HUNG')
                    control, control_reader = connect()
                    started = time.monotonic()
                    for cid, body in [(1, {'type':'hello', 'proto':int(version)}), (2, {'type':'cancel', 'thread':None})]:
                        send(control, cid, body)
                        assert json.loads(control_reader.readline())['body']['type'] != 'error'
                    control_reader.close()
                    control.close()
                if reply['body']['type'] in ['turn_done', 'error']: break
            if prompt == 'EXIT':
                assert replies[-1]['type'] == 'turn_done' and 'REPLAY-ANSWER' not in json.dumps(replies), replies
                assert any(isinstance(r.get('event'), dict) and 'Warning' in r['event'] for r in replies), replies
                continue
            assert replies[-1]['type'] == 'turn_done', replies
            assert json.dumps(replies).count('REPLAY-ANSWER') == 1, replies
            if prompt.startswith('CANCEL-'):
                assert started is not None and any(r['type'] == 'unanswered' for r in replies), replies
            if prompt == 'CANCEL-HUNG': assert time.monotonic() - started >= 3
        send(sock, 9, {'type':'shutdown'})
        assert p.wait(timeout=5) == 0
        reader.close()
        sock.close()
    expected_model = 'gpt-5' if mode == 'chat' else 'gemini-4-hydrogen'
    for argv in rows('argv'):
        assert argv == ['acp', '--provider', 'google', '--model', expected_model, '--effort', 'low', '--ask'], argv
    wire = rows('wire')
    def method(name): return [m for m in wire if m.get('method') == name]
    assert len(method('session/prompt')) == (1 if mode == 'chat' else 7), wire
    assert not method('session/ping'), wire
    opens = method('session/new')
    assert len(opens) == (1 if mode == 'chat' else 4), opens
    for opening in opens:
        params = opening['params']
        assert params.get('_meta', {}).get('fx', {}).get('profileMcpServers') is True, opening
        servers = params['mcpServers']
        assert [server['name'] for server in servers] == ['ralph-chat'], servers
        server = servers[0]
        assert server['command'] == exe, server
        args = server['args']
        assert len(args) == 5 and args[:2] == ['chat-mcp', '--store'] and args[3] == '--socket', server
        assert pathlib.Path(args[2]) == root / 'store' and pathlib.Path(args[4]).is_absolute(), server
    if mode == 'serve':
        assert all(len(m['params']['systemPrompt']) == 1 for m in opens), opens
        assert len(method('session/cancel')) == 2, wire
        assert sum(m.get('id') == 91 and m.get('result', {}).get('outcome', {}).get('optionId') == 'allow_once' for m in wire) == 1, wire
        assert sum(m.get('id') == 90 and m.get('result', {}).get('outcome', {}).get('optionId') == 'reject_once' for m in wire) == 2, wire
    ledger = rows('config/usage.jsonl')
    assert len(ledger) == (1 if mode == 'chat' else 4), ledger
    for row in ledger:
        for key, value in {'input_tokens':2129, 'cache_read_input_tokens':4913, 'output_tokens':52, 'reasoning_tokens':33, 'cost_usd':None, 'model':'actual-replay-model'}.items():
            assert row[key] == value, row
finally:
    if p is not None and p.poll() is None:
        os.killpg(p.pid, signal.SIGKILL)
        p.wait(timeout=5)
"#;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_extras_means_no_warning() {
        assert_eq!(agy_ignored_warning(&[]), None);
    }

    #[test]
    fn the_extras_are_listed_in_one_warning() {
        let extras = vec!["a: x".to_string(), "b: y".to_string()];
        let warning = agy_ignored_warning(&extras).unwrap();
        assert!(warning.starts_with("chat on agy ignores"));
        assert!(warning.contains("a: x; b: y"));
    }

    #[test]
    fn load_settings_resolves_agy_permission_mode_for_agy_harness() {
        use ralph_core::worker::AgyMode;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("config.toml"),
            "[chat]\nharness = \"agy\"\npermissions = \"ask\"\n[chat.agy]\npermission_mode = \"plan\"\n",
        )
        .unwrap();
        let configured = load_settings(dir.path(), None, None).unwrap();
        assert_eq!(
            configured.agy_launch_mode(),
            AgyLaunchMode::Interactive(AgyMode::Plan)
        );
        let flagged = load_settings(dir.path(), Some("accept-edits"), None).unwrap();
        assert_eq!(
            flagged.permission_mode,
            ChatPermissionMode::Agy(AgyLaunchMode::Interactive(AgyMode::AcceptEdits))
        );
        assert_eq!(
            flagged.agy_launch_mode(),
            AgyLaunchMode::Interactive(AgyMode::AcceptEdits)
        );

        let yolo_dir = tempfile::tempdir().unwrap();
        std::fs::write(
            yolo_dir.path().join("config.toml"),
            "[chat]\nharness = \"agy\"\npermissions = \"yolo\"\n[chat.agy]\npermission_mode = \"auto\"\n",
        )
        .unwrap();
        let yolo = load_settings(yolo_dir.path(), None, None).unwrap();
        assert_eq!(yolo.agy_launch_mode(), AgyLaunchMode::Yolo);
        let override_plan = load_settings(yolo_dir.path(), Some("plan"), None).unwrap();
        assert_eq!(
            override_plan.agy_launch_mode(),
            AgyLaunchMode::Interactive(AgyMode::Plan)
        );
    }
}
