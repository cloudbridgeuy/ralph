#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(test), deny(clippy::too_many_arguments))]

pub mod ansi;
mod ask;
mod chat;
mod cli;
mod clipboard;
pub mod config;
pub mod diff_highlight;
mod diff_theme;
pub mod formatting;
mod frame;
pub mod highlight;
mod hook_bridge;
mod inbox_alert;
mod inbox_post;
mod input_theme;
mod licenses;
pub mod markdown;
mod memory_pass;
mod mermaid_guard;
mod program_resume;
pub mod prompt_source;
pub mod render;
mod serve;
pub mod signal;
pub mod spinner;
pub mod startup;
mod status_theme;
mod theme_slots;
mod tool_theme;
mod turn_sink;
mod ui_theme;
mod upgrade;
mod usage_cmd;
mod view_cmd;

pub mod stream_processor;
mod version;
pub mod warn;
mod web;
mod web_tailscale;
mod web_tokens;
mod wire;

use ask::InvocationConfig;
use clap::Parser;
use cli::{
    AskArgs, ChatArgs, ChatMcpArgs, Cli, Commands, MermaidArgs, VerifyAgent, WorkerArgs,
    WorkerCommand, WorkerMcpArgs, WorkerStopHookArgs,
};
use memory_pass::{execute_chat_nap, execute_chat_tag};
pub(crate) use memory_pass::{run_curator, Curator};
use ralph_core::cancel::CancelToken;
use ralph_core::chat_backend::CLAUDE;
use ralph_core::worker::HarnessId;
use ralph_server::invoke;
use ralph_server::subprocess;
use ralph_server::version_drift::DriftRun;
use ralph_server::warn::{warn, warn_if_err};
use std::io::IsTerminal;
use std::process::ExitCode;
use stream_processor::VerboseToolsConfig;

fn main() -> ExitCode {
    ralph_server::warn::register_sink(warn::print_warning);
    ralph_server::warn::register_notice_sink(|m| warn::notice(m));
    let cli = Cli::parse();

    let result = match cli.command.unwrap_or(Commands::Chat(ChatArgs {
        command: None,
        store: None,
        name: None,
        thread: None,
        new_thread: false,
        connect: None,
        model: None,
        recent_history_tokens: None,
        wrap_width: None,
        skills: Vec::new(),
        permission_mode: None,
        worktree_dir: None,
        no_inbox_sound: false,
        no_inbox_notification: false,
        skip_summary: false,
    })) {
        Commands::Themes => execute_themes(),
        Commands::Licenses => licenses::run(),
        Commands::Ask(args) => execute_ask(args),
        Commands::Chat(args) => execute_chat(args),
        Commands::Wire(args) => wire::run(args),
        Commands::Web(args) => web::run(args),
        Commands::Thread(args) => chat::thread::run(args),
        Commands::Inbox(args) => inbox_post::run(args),
        Commands::Config(args) => execute_config(args),
        Commands::Worker(args) => execute_worker(args),
        Commands::Upgrade(args) => upgrade::run(args),
        Commands::Usage(args) => usage_cmd::run(args),
        Commands::View(args) => return view_cmd::run(args),
        Commands::Serve(args) => serve::run(args),
        Commands::ChatMcp(args) => execute_chat_mcp(args),
        Commands::ChatNap(args) => execute_chat_nap(args),
        Commands::ChatTag(args) => execute_chat_tag(args),
        Commands::Mermaid(args) => execute_mermaid(args),
        Commands::WorkerMcp(args) => execute_worker_mcp(args),
        Commands::WorkerStopHook(args) => execute_worker_stop_hook(args),
        Commands::HookBridge(args) => hook_bridge::execute_hook_bridge(args),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {}", e);
            ExitCode::FAILURE
        }
    }
}

fn execute_chat(args: ChatArgs) -> Result<(), Box<dyn std::error::Error>> {
    let store = args.store.clone();
    let closes = chat::thread::close::closes_on_exit(args.command.as_ref());
    let (exit, thread) = chat::run(args)?;
    if closes {
        chat::thread::close::record_exit(store, thread.as_ref(), &exit);
    }
    match exit {
        chat::ChatExit::Quit | chat::ChatExit::Closed => Ok(()),
        chat::ChatExit::Switch(target, opts) => {
            use std::os::unix::process::CommandExt;
            let exe = std::env::current_exe()?;
            let failed = std::process::Command::new(exe)
                .args(ralph_core::chat_switch::switch_argv(&opts, &target))
                .exec();
            Err(format!("could not start the new chat: {failed}").into())
        }
    }
}

fn execute_worker(args: WorkerArgs) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        WorkerCommand::Verify {
            agent,
            live,
            yolo,
            drift,
            inbox,
        } => ralph_server::worker_verify::run(
            match agent {
                VerifyAgent::Agy => HarnessId::Agy,
                VerifyAgent::Cursor => HarnessId::Cursor,
                VerifyAgent::Codex => HarnessId::Codex,
                VerifyAgent::Claude => HarnessId::Claude,
                VerifyAgent::Opencode => HarnessId::Opencode,
                VerifyAgent::ClaudeTmux => HarnessId::ClaudeTmux,
            },
            live,
            yolo,
            drift
                .zip(inbox)
                .map(|(version, inbox)| DriftRun::new(version, inbox)),
            &ralph_server::chat::memory::usage_path(),
        ),
        WorkerCommand::DriftCheck { inbox } => {
            ralph_server::version_drift::run_daily(&inbox);
            Ok(())
        }
    }
}

fn execute_config(args: cli::ConfigArgs) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        cli::ConfigCommand::Check { path, store } => config::run_check(path, store),
        cli::ConfigCommand::Show { store } => config::run_show(store),
    }
}

/// Execute the themes command.
///
/// Lists all available syntax highlighting themes.
fn execute_themes() -> Result<(), Box<dyn std::error::Error>> {
    let themes = highlight::Highlighter::available_themes();

    println!("Available syntax highlighting themes:\n");
    for theme in &themes {
        if *theme == highlight::DEFAULT_THEME {
            println!("  {} (default)", theme);
        } else {
            println!("  {}", theme);
        }
    }

    println!();
    println!("Use --theme <NAME> to select a theme for 'ralph ask'.");
    println!("Or set the RALPH_THEME environment variable.");
    println!();
    println!("You can also load custom .tmTheme files by specifying a file path.");

    Ok(())
}

fn execute_mermaid(args: MermaidArgs) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{Read, Write};
    if args.picture {
        let request = serde_json::from_reader(std::io::stdin())?;
        let mut fonts = resvg::usvg::fontdb::Database::new();
        fonts.load_system_fonts();
        let png = render::mermaid_picture::rasterize(&request, fonts)?;
        std::io::stdout().write_all(&png)?;
        return Ok(());
    }
    let mut source = String::new();
    std::io::stdin().read_to_string(&mut source)?;
    println!("{}", mermaid_text::render_with_width(&source, args.width)?);
    Ok(())
}

fn execute_ask(args: AskArgs) -> Result<(), Box<dyn std::error::Error>> {
    warn_if_err(signal::init(), "Failed to initialize signal handler");

    let config = build_invocation_config(&args)?;
    let _armed = signal::arm(&config.interrupt);
    let ui = *config.theme_config.ui();

    if !args.no_prompt {
        let prompt_display = startup::PromptDisplay::from_prompt(&config.prompt);
        startup::display_prompt(&prompt_display, &ui);
    }

    let outcome = ask::invoke(config);
    if let Some(done) = subprocess::recorded(&outcome) {
        record_ask(done);
    }
    let result = outcome?;
    let costs = &result.stream_result.costs;
    startup::display_ask_summary(
        &startup::AskSummary {
            success: result.exit_code == 0,
            cost_usd: costs.cost_usd,
            duration_ms: costs.duration_ms,
            input_tokens: costs.usage.as_ref().map(|u| u.input_tokens),
            output_tokens: costs.usage.as_ref().map(|u| u.output_tokens),
        },
        &ui,
    );

    if result.exit_code != 0 {
        return Err(format!("LLM subprocess exited with code {}", result.exit_code).into());
    }

    Ok(())
}

fn record_ask(result: &subprocess::StreamingSubprocessResult) {
    let costs = &result.stream_result.costs;
    let at = chrono::Utc::now().to_rfc3339();
    if let Some(record) = ralph_core::chat_memory::usage_record(
        ralph_core::chat_memory::CallSite::Ask,
        at.clone(),
        costs,
        &result.stream_result.metadata,
        &CLAUDE,
    ) {
        warn_if_err(
            ralph_server::ledger::record(
                &ralph_server::chat::memory::usage_path(),
                &record.with_request_at(result.request_at.map(|at| at.to_rfc3339())),
            ),
            "Failed to record ask usage",
        );
    }
    warn_if_err(
        ralph_server::ledger::record_all(
            &ralph_server::chat::memory::usage_path(),
            ralph_core::chat_memory::subagent_records(
                &at,
                costs,
                &result.stream_result.metadata,
                &CLAUDE,
            ),
        ),
        "Failed to record ask subagent usage",
    );
}

fn build_invocation_config(args: &AskArgs) -> Result<InvocationConfig, Box<dyn std::error::Error>> {
    let theme_config = highlight::ThemeConfig::from_config_and_env()
        .merge_cli(args.theme.as_deref(), args.no_background)
        .without_emphasis();
    let verbose_tools = VerboseToolsConfig::from_arg(args.verbose_tools.as_deref());
    for warning in verbose_tools.warnings() {
        warn(warning);
    }
    let app_config = ralph_server::config::AppConfig::load()?;
    warn::set_warning_color(theme_config.ui().warning);
    if let Some(warning) = app_config.ask.permissions_setting().1 {
        warn(warning);
    }
    Ok(InvocationConfig {
        prompt: resolve_ask_prompt(args.prompt.as_deref())?,
        timeout_secs: args.timeout,
        theme_config,
        verbose_tools,
        permission_mode: app_config.ask_permission_mode(
            args.permission_mode.as_deref(),
            std::env::var(invoke::ASK_PERMISSION_MODE_ENV)
                .ok()
                .as_deref(),
        )?,
        config_dir: app_config.claude.config_dir,
        interrupt: CancelToken::default(),
    })
}

// Re-export for local use and tests
use prompt_source::{classify_prompt_source, read_from_source, PromptSource};

/// Resolve prompt for the ask command.
///
/// # Prompt Resolution
/// 1. If argument is "-", read from stdin
/// 2. If argument is a file path, read from file
/// 3. If argument is any other string, use as inline prompt
/// 4. If argument is None and stdin is piped (non-terminal), read from stdin
/// 5. If argument is None and stdin is a terminal, error (no prompt provided)
///
/// After resolution, validates that the prompt is not empty.
fn resolve_ask_prompt(prompt_arg: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
    let prompt = match prompt_arg {
        // Explicit argument provided - use classify_prompt_source
        Some(_) => {
            let source = classify_prompt_source(prompt_arg);
            read_from_source(source, None)?
        }
        // No argument - check for piped stdin
        None => {
            if std::io::stdin().is_terminal() {
                // Interactive terminal with no prompt - error
                return Err("No prompt provided. Usage: ralph ask 'your prompt' or echo 'your prompt' | ralph ask".into());
            }
            // Non-interactive (piped) - read from stdin
            read_from_source(PromptSource::Stdin, None)?
        }
    };

    // Validate non-empty
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        return Err("Prompt cannot be empty. Provide a prompt as an argument or via stdin.".into());
    }

    Ok(prompt)
}

fn execute_chat_mcp(args: ChatMcpArgs) -> Result<(), Box<dyn std::error::Error>> {
    ralph_server::config::set_store_layer(&args.store);
    let memory = ralph_server::chat::thread::Memory::open(&args.store)?;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    ralph_server::chat::mcp::run_stdio_server(&memory, &args.socket, stdin.lock(), stdout.lock())?;
    Ok(())
}

fn execute_worker_mcp(args: WorkerMcpArgs) -> Result<(), Box<dyn std::error::Error>> {
    let site = args
        .worktree
        .zip(args.inbox.parent())
        .map(|(worktree, store)| ralph_core::snapshot::WorkerSite {
            store: store.to_path_buf(),
            id: args.id.clone(),
            worktree,
        });
    let changes = site
        .as_ref()
        .and_then(ralph_server::worker_changes::WorkerChanges::open);
    let inbox = ralph_server::worker_mcp::Inbox::new(args.inbox)
        .requiring_owner(args.owner)
        .once_per_turn(args.once_per_turn);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    ralph_server::worker_mcp::run_stdio_server(
        &args.id,
        &inbox,
        changes.as_ref(),
        stdin.lock(),
        stdout.lock(),
    )?;
    Ok(())
}

fn execute_worker_stop_hook(args: WorkerStopHookArgs) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(store) = args.layer_store() {
        ralph_server::config::set_store_layer(store);
    }
    let store = args.store.clone();
    let usage_file = args.usage;
    let usage = args.worker.zip(args.usage_seen).map(|(worker, seen)| {
        ralph_server::worker_usage::UsageTarget {
            worker,
            seen,
            store,
            usage: usage_file.unwrap_or_else(ralph_server::chat::memory::usage_path),
        }
    });
    let changes = args
        .store
        .zip(args.id)
        .zip(args.worktree)
        .map(|((store, id), worktree)| ralph_core::snapshot::WorkerSite {
            store,
            id,
            worktree,
        })
        .as_ref()
        .and_then(ralph_server::worker_changes::WorkerChanges::open);
    ralph_server::worker_mcp::run_stop_hook(
        &ralph_server::worker_mcp::StopHook {
            reported: &args.reported,
            unreported: &args.unreported,
            activity: args.activity.as_deref(),
            changes: changes.as_ref(),
            usage: usage.as_ref(),
            verify: args.verify_usage,
        },
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
