use super::*;
use clap::Parser;
use ralph_core::cancel::CancelToken;
use ralph_core::chat::ReplyImages;
use ralph_core::chat_memory::Trigger;
use ralph_core::chat_skills::expand_slash_command;
use ralph_core::chat_thread::{Accepts, ThreadRef};
use ralph_core::chat_thread_cmd::{parse_thread_args, ThreadLine, ThreadOp};
use ralph_core::turn_event::TurnEvent;
use ralph_server::chat::serve_proto::{
    decode_frame, encode_frame, ClientMsg, Envelope, SendTarget, ServerMsg, ThreadCmd, VERSION,
};
use ralph_server::chat::turn::TurnOutcome;
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const FX_REPLAY: &str = include_str!("fx_replay.py");

#[derive(Default)]
struct RecordingSink(Mutex<Vec<TurnEvent>>);

impl TurnSink for RecordingSink {
    fn emit(&self, event: TurnEvent) {
        self.0.lock().unwrap().push(event);
    }
}

fn temp_fx_dir(prefix: &str, config_toml: &str) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap();
    let root = dir.path();
    for name in ["bin", "home", "config", "store"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::write(root.join("config/config.toml"), config_toml).unwrap();
    let fx = root.join("bin/fx");
    std::fs::write(&fx, FX_REPLAY).unwrap();
    std::fs::set_permissions(&fx, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn read_json_lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn child_cmd(root: &Path, test: &str, key: &str, val: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", test, "--nocapture"])
        .env_clear()
        .env(key, val)
        .env("HOME", root.join("home"))
        .env("RALPH_CONFIG_DIR", root.join("config"))
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", root.join("bin").display()),
        )
        .current_dir(root);
    cmd
}

fn run_child(root: &Path, test: &str, key: &str, val: &str) {
    let out = child_cmd(root, test, key, val).output().unwrap();
    assert!(
        out.status.success(),
        "{key}={val}:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn rpc(s: &mut UnixStream, r: &mut BufReader<UnixStream>, id: u64, body: ClientMsg) -> ServerMsg {
    s.write_all(encode_frame(id, &body).as_bytes()).unwrap();
    s.flush().unwrap();
    loop {
        let mut line = String::new();
        assert!(r.read_line(&mut line).unwrap() > 0, "eof for id {id}");
        let env: Envelope<ServerMsg> = decode_frame(line.trim_end()).unwrap();
        if env.id == 0 {
            continue;
        }
        assert_eq!(env.id, id, "unexpected id: {line}");
        if matches!(
            env.body,
            ServerMsg::Hello { .. }
                | ServerMsg::TurnDone
                | ServerMsg::Done { .. }
                | ServerMsg::Error { .. }
        ) {
            return env.body;
        }
    }
}

struct ServeProc {
    child: Child,
    socket: String,
}

fn listener_address(text: &str) -> Option<&str> {
    text.split_inclusive('\n').find_map(|line| {
        let line = line.strip_suffix('\n')?;
        let address = line
            .strip_prefix("ralph serve: listening on ")
            .or_else(|| {
                let (at, address) = line.split_once("  ●  serve     listening on ")?;
                chrono::NaiveTime::parse_from_str(at, "%H:%M:%S").ok()?;
                Some(address)
            })?;
        (!address.is_empty()).then_some(address)
    })
}

impl ServeProc {
    fn spawn(root: &Path, test: &str, mode: &str) -> Self {
        let err = root.join(format!("serve-{mode}.stderr"));
        let mut child = child_cmd(root, test, "RALPH_FX_PARITY_CHILD", mode)
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(&err).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let socket = loop {
            let text = std::fs::read_to_string(&err).unwrap_or_default();
            assert!(Instant::now() < deadline, "serve timeout: {text}");
            assert!(child.try_wait().unwrap().is_none(), "serve exited: {text}");
            if let Some(addr) = listener_address(&text) {
                break addr.to_string();
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        Self { child, socket }
    }

    fn connect(&self) -> (UnixStream, BufReader<UnixStream>) {
        let mut s = UnixStream::connect(&self.socket).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        s.set_write_timeout(Some(Duration::from_secs(15))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        assert!(matches!(
            rpc(&mut s, &mut r, 1, ClientMsg::Hello { proto: VERSION }),
            ServerMsg::Hello { .. }
        ));
        (s, r)
    }

    fn shutdown(mut self, s: &mut UnixStream, id: u64) {
        s.write_all(encode_frame(id, &ClientMsg::Shutdown).as_bytes())
            .unwrap();
        s.flush().unwrap();
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn fx_custom_thread_model_reopens() {
    let test = std::thread::current().name().unwrap().to_string();
    if let Ok(mode) = std::env::var("RALPH_FX_PARITY_CHILD") {
        let store = std::env::current_dir().unwrap().join("store");
        if mode == "local-reopen" {
            let settings = load_settings(&store, None, Some(0)).unwrap();
            let side = ralph_server::chat::thread::find(
                &store,
                &ThreadRef::parse("side").unwrap(),
                Accepts::OPEN,
            )
            .unwrap();
            let args = crate::chat::thread::open::model_args(&store, Some(&side), None).unwrap();
            let ChatModel::Fx(sel) =
                resolve_chat_model(&settings.loaded.config.chat, args).unwrap()
            else {
                panic!("expected fx");
            };
            assert_eq!(sel.model.as_str(), "gpt-5");
        } else {
            crate::cli::ServeArgs {
                log: Default::default(),
                store: Some(store),
                print_socket: false,
                tailscale: false,
                listen: None,
                print_url: false,
                rotate_token: false,
            }
            .run()
            .unwrap();
        }
        return;
    }

    let ThreadLine::Op(Ok(ThreadOp::Open(opts))) = parse_thread_args("open side --model gpt-5")
    else {
        panic!("expected /thread open side --model gpt-5 to parse");
    };
    assert_eq!(opts.model.as_deref(), Some("gpt-5"));

    let dir = temp_fx_dir(
        "rf-t15-",
        "[workers]\nshell = 'none'\n[chat]\nharness = 'fx'\n",
    );
    let root = dir.path();

    let serve1 = ServeProc::spawn(root, &test, "serve-1");
    let (mut s1, mut r1) = serve1.connect();
    let open = ThreadCmd::Open {
        name: opts.name,
        new: opts.new,
        model: opts.model,
        auto: opts.auto,
    };
    assert!(matches!(
        rpc(&mut s1, &mut r1, 2, ClientMsg::Thread(open)),
        ServerMsg::Done { .. }
    ));
    let side = SendTarget::Thread(ThreadRef::parse("side").unwrap());
    let turn1 = ClientMsg::Send {
        target: side.clone(),
        text: "one".into(),
    };
    assert!(matches!(
        rpc(&mut s1, &mut r1, 3, turn1),
        ServerMsg::TurnDone
    ));
    serve1.shutdown(&mut s1, 4);

    let serve2 = ServeProc::spawn(root, &test, "serve-2");
    let (mut s2, mut r2) = serve2.connect();
    let turn2 = ClientMsg::Send {
        target: side,
        text: "two".into(),
    };
    assert!(matches!(
        rpc(&mut s2, &mut r2, 2, turn2),
        ServerMsg::TurnDone
    ));
    serve2.shutdown(&mut s2, 3);

    let want = serde_json::json!([
        "acp",
        "--provider",
        "google",
        "--model",
        "gpt-5",
        "--effort",
        "low",
        "--ask"
    ]);
    assert_eq!(read_json_lines(&root.join("argv")), [want.clone(), want]);
    run_child(root, &test, "RALPH_FX_PARITY_CHILD", "local-reopen");
}

#[test]
fn fx_effort_precedence_cli_over_config_over_default() {
    let test = std::thread::current().name().unwrap().to_string();
    if let Ok(case) = std::env::var("RALPH_FX_EFFORT_CASE") {
        let store = std::env::current_dir().unwrap().join("store");
        let mut argv = vec!["ralph", "chat", "--store", store.to_str().unwrap()];
        if case == "cli" {
            argv.extend(["--effort", "high"]);
        }
        let Some(crate::cli::Commands::Chat(args)) =
            crate::cli::Cli::try_parse_from(argv).unwrap().command
        else {
            panic!("expected chat");
        };
        let mut settings = load_settings(&store, None, Some(0)).unwrap();
        settings.loaded.config.chat.fx = ralph_server::config::resolve_chat_effort(
            &settings.loaded.config.chat,
            args.effort.as_ref(),
        )
        .unwrap();
        let ChatModel::Fx(sel) =
            resolve_chat_model(&settings.loaded.config.chat, Vec::new()).unwrap()
        else {
            panic!("expected fx");
        };
        let expected = match case.as_str() {
            "default" => "low",
            "config" => "medium",
            "cli" => "high",
            other => panic!("unknown case {other}"),
        };
        assert_eq!(sel.effort.as_str(), expected, "case {case}");
        return;
    }

    for (case, cfg) in [
        ("default", "[chat]\nharness = 'fx'\n"),
        (
            "config",
            "[chat]\nharness = 'fx'\n[chat.fx]\neffort = 'medium'\n",
        ),
        (
            "cli",
            "[chat]\nharness = 'fx'\n[chat.fx]\neffort = 'medium'\n",
        ),
    ] {
        let dir = temp_fx_dir("rf-eff-", cfg);
        run_child(dir.path(), &test, "RALPH_FX_EFFORT_CASE", case);
    }
}

#[test]
fn fx_skill_visibility_exclusions_slash_expansion_and_overflow() {
    let test = std::thread::current().name().unwrap().to_string();
    if let Ok(case) = std::env::var("RALPH_FX_SKILL_CASE") {
        let root = std::env::current_dir().unwrap();
        let store = root.join("store");
        let settings = load_settings(&store, None, Some(0)).unwrap();
        let sink = Arc::new(RecordingSink::default());
        let mut assembled = assemble(AssembleOptions {
            store_dir: &store,
            store_root: store.clone(),
            settings: &settings,
            fork: None,
            model_args: Vec::new(),
            skills: &[],
            worktree_dir: None,
            custom_prompt: CustomPrompt::default(),
            output: TurnOutput {
                gate: Arc::new(OutputGate::new()),
                sink: sink.clone(),
                reply_display: ReplyDisplay::default().with_images(ReplyImages::Off),
                show_tools: false,
            },
            events: Arc::new(|_| {}),
        })
        .unwrap();
        assembled.session.turn.exe = None;
        let cancel = CancelToken::default();
        let turn = &assembled.session.turn;
        let run = |m: &str| {
            turn.run(Trigger::User.into(), &[m.into()], m, &cancel)
                .unwrap()
        };
        if case == "overflow" {
            assert_eq!(run("hi"), TurnOutcome::Unanswered);
            assert!(!root.join("argv").exists());
            let events = sink.0.lock().unwrap();
            assert!(events
                .iter()
                .any(|e| matches!(e, TurnEvent::Warning(m) if m.contains("65,536 bytes"))));
            return;
        }
        assert_eq!(run("/manual-skill arg1"), TurnOutcome::Replied);
        let wire = read_json_lines(&root.join("wire"));
        let param = |method: &str, key: &str| {
            wire.iter().find(|m| m["method"] == method).unwrap()["params"][key][0]["text"]
                .as_str()
                .unwrap()
        };
        let sys = param("session/new", "systemPrompt");
        assert!(sys.contains("visible-skill") && sys.contains("Visible demo skill"));
        assert!(sys.contains("skills/visible-skill/SKILL.md)") && !sys.contains("manual-skill"));
        let prompt = param("session/prompt", "prompt");
        assert!(prompt.contains("MANUAL-BODY") && prompt.contains("ARGUMENTS: arg1"));
        assert!(expand_slash_command("/visible-skill", &turn.skills).contains("VISIBLE-BODY"));
        return;
    }

    for case in ["normal", "overflow"] {
        let dir = temp_fx_dir("rf-sk-", "");
        let root = dir.path();
        let (vis, man) = (
            root.join("skills/visible-skill"),
            root.join("skills/manual-skill"),
        );
        std::fs::create_dir_all(&vis).unwrap();
        std::fs::create_dir_all(&man).unwrap();
        let desc = if case == "overflow" {
            "x".repeat(66_000)
        } else {
            "Visible demo skill".into()
        };
        std::fs::write(
            vis.join("SKILL.md"),
            format!("---\nname: visible-skill\ndescription: {desc}\n---\nVISIBLE-BODY\n"),
        )
        .unwrap();
        std::fs::write(man.join("SKILL.md"), "---\nname: manual-skill\ndescription: Manual only\ndisable-model-invocation: true\n---\nMANUAL-BODY\n").unwrap();
        let cfg = format!(
            "[workers]\nshell = 'none'\n[chat]\nharness = 'fx'\nuser_claude_md = false\nproject_claude_md = false\nskills = ['{}', '{}']\n",
            vis.display(),
            man.display()
        );
        std::fs::write(root.join("config/config.toml"), cfg).unwrap();
        run_child(root, &test, "RALPH_FX_SKILL_CASE", case);
    }
}

#[test]
fn serve_open_model_is_checked_against_chat_harness() {
    let test = std::thread::current().name().unwrap().to_string();
    if std::env::var("RALPH_FX_PARITY_CHILD").is_ok() {
        let store = std::env::current_dir().unwrap().join("store");
        crate::cli::ServeArgs {
            log: Default::default(),
            store: Some(store),
            print_socket: false,
            tailscale: false,
            listen: None,
            print_url: false,
            rotate_token: false,
        }
        .run()
        .unwrap();
        return;
    }

    let open_cmd = |name: &str, model: &str| {
        ClientMsg::Thread(ThreadCmd::Open {
            name: ThreadRef::parse(name).unwrap(),
            new: false,
            model: Some(model.into()),
            auto: None,
        })
    };

    for (harness, bad_models, good_models) in [
        ("claude", &["gpt-5", "Opus"][..], &["haiku"][..]),
        ("agy", &["gpt-5", "opus"][..], &["gemini-4-neon-high"][..]),
        ("fx", &[][..], &["gpt-5", "anthropic/claude-haiku-4.5"][..]),
    ] {
        let cfg = format!("[workers]\nshell = 'none'\n[chat]\nharness = '{harness}'\n");
        let dir = temp_fx_dir(&format!("rf-hm-{harness}-"), &cfg);
        let root = dir.path();
        let serve = ServeProc::spawn(root, &test, harness);
        let (mut s, mut r) = serve.connect();
        let mut id = 2u64;
        for model in bad_models {
            let reply = rpc(&mut s, &mut r, id, open_cmd("bad", model));
            id += 1;
            let ServerMsg::Error { message } = reply else {
                panic!("{harness} must refuse {model}");
            };
            assert!(
                message.contains(harness) && message.contains("usage: /thread open"),
                "{harness} {model}: {message}"
            );
            assert!(
                !root.join("store/threads").exists(),
                "{harness} {model}: created thread on disk before refusing"
            );
        }
        for (idx, model) in good_models.iter().enumerate() {
            let name = format!("ok-{idx}");
            let reply = rpc(&mut s, &mut r, id, open_cmd(&name, model));
            id += 1;
            assert!(
                matches!(reply, ServerMsg::Done { .. }),
                "{harness} must accept {model}"
            );
        }
        serve.shutdown(&mut s, id);
    }
}

#[test]
fn local_open_model_mismatch_is_refused_before_creating_thread() {
    use crate::chat::thread_cmd::{run as run_thread_cmd, ThreadEnv};
    use ralph_core::chat_thread::THREADS_DIR;
    use ralph_core::chat_thread_model::ThreadHarness;
    use ralph_core::chat_thread_table::ThreadLive;

    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("chat");
    for (harness, label, model) in [
        (ThreadHarness::Claude, "claude", "gpt-5"),
        (ThreadHarness::Claude, "claude", "Opus"),
        (ThreadHarness::Agy, "agy", "gpt-5"),
        (ThreadHarness::Agy, "agy", "opus"),
    ] {
        let ThreadLine::Op(Ok(op)) = parse_thread_args(&format!("open x --model {model}")) else {
            panic!("expected open op for {model}");
        };
        let env = ThreadEnv {
            store_dir: &main,
            current: None,
            harness,
            live: &|_| ThreadLive::Idle,
            mid_turn: false,
            width: 80,
            display: None,
            notice: &|_| {},
            curate: &|_, _| unreachable!(),
        };
        let err = run_thread_cmd(&op, &env, &mut |_: &str| None, &|_| Vec::new()).unwrap_err();
        assert!(
            err.contains(label) && err.contains("usage: /thread open"),
            "{err}"
        );
    }
    assert!(!main.join(THREADS_DIR).exists());
}

#[test]
fn local_switch_create_model_checks_chat_harness() {
    use crate::chat::switch::{check as check_switch, finish as finish_switch, Leave};
    use ralph_core::chat_switch::SwitchTarget;
    use ralph_core::chat_thread::THREADS_DIR;
    use ralph_core::chat_thread_cmd::ThreadLine;

    let test = std::thread::current().name().unwrap().to_string();
    if let Ok(harness) = std::env::var("RALPH_FX_SWITCH_CASE") {
        let root = std::env::current_dir().unwrap();
        let store = root.join("store");
        let settings = load_settings(&store, None, Some(0)).unwrap();
        let assembled = assemble(AssembleOptions {
            store_dir: &store,
            store_root: store.clone(),
            settings: &settings,
            fork: None,
            model_args: Vec::new(),
            skills: &[],
            worktree_dir: None,
            custom_prompt: CustomPrompt::default(),
            output: TurnOutput {
                gate: Arc::new(OutputGate::new()),
                sink: Arc::new(RecordingSink::default()),
                reply_display: ReplyDisplay::default().with_images(ReplyImages::Off),
                show_tools: false,
            },
            events: Arc::new(|_| {}),
        })
        .unwrap();
        let leave = Leave {
            store_dir: &store,
            current: None,
            monitor: &assembled.session.core,
        };
        let ThreadLine::Switch(Ok(req)) = parse_thread_args("switch fresh --model gpt-5") else {
            panic!("expected switch create request");
        };
        if harness == "claude" {
            let err = match check_switch(&leave, &req) {
                Ok(_) => panic!("claude chat must refuse switch --model gpt-5"),
                Err(err) => err,
            };
            assert!(
                err.contains("claude") && err.contains("usage: /thread switch"),
                "{err}"
            );
            assert!(!store.join(THREADS_DIR).exists());
        } else {
            let plan = check_switch(&leave, &req).unwrap();
            let SwitchTarget::Thread(id) = finish_switch(&store, plan).unwrap() else {
                panic!("expected created thread target");
            };
            let meta = ralph_server::chat::fork::read_meta(
                &ralph_server::chat::thread::thread_dir(&store, &id),
            )
            .unwrap();
            assert_eq!(meta.model.as_deref(), Some("gpt-5"));
        }
        return;
    }

    for harness in ["claude", "fx"] {
        let cfg = format!("[workers]\nshell = 'none'\n[chat]\nharness = '{harness}'\n");
        let dir = temp_fx_dir(&format!("rf-swl-{harness}-"), &cfg);
        run_child(dir.path(), &test, "RALPH_FX_SWITCH_CASE", harness);
    }
}

#[test]
fn serve_switch_create_model_checks_chat_harness() {
    let test = std::thread::current().name().unwrap().to_string();
    if std::env::var("RALPH_FX_PARITY_CHILD").is_ok() {
        let store = std::env::current_dir().unwrap().join("store");
        crate::cli::ServeArgs {
            log: Default::default(),
            store: Some(store),
            print_socket: false,
            tailscale: false,
            listen: None,
            print_url: false,
            rotate_token: false,
        }
        .run()
        .unwrap();
        return;
    }

    let switch_cmd = |name: &str, model: &str| {
        ClientMsg::Thread(ThreadCmd::SwitchCreate {
            name: ThreadRef::parse(name).unwrap(),
            model: Some(model.into()),
            auto: None,
        })
    };

    for (harness, bad_models, good_models) in [
        ("claude", &["gpt-5", "nope"][..], &["haiku"][..]),
        ("agy", &["gpt-5", "opus"][..], &["gemini-4-neon-high"][..]),
        ("fx", &[][..], &["gpt-5", "anthropic/claude-haiku-4.5"][..]),
    ] {
        let cfg = format!("[workers]\nshell = 'none'\n[chat]\nharness = '{harness}'\n");
        let dir = temp_fx_dir(&format!("rf-sws-{harness}-"), &cfg);
        let root = dir.path();
        let serve = ServeProc::spawn(root, &test, harness);
        let (mut s, mut r) = serve.connect();
        let mut id = 2u64;
        for model in bad_models {
            let reply = rpc(&mut s, &mut r, id, switch_cmd("bad", model));
            id += 1;
            let ServerMsg::Error { message } = reply else {
                panic!("{harness} must refuse switch --model {model}");
            };
            assert!(
                message.contains(harness) && message.contains("usage: /thread switch"),
                "{harness} {model}: {message}"
            );
            assert!(
                !root.join("store/threads").exists(),
                "{harness} {model}: created thread on disk before refusing"
            );
        }
        for (idx, model) in good_models.iter().enumerate() {
            let name = format!("ok-{idx}");
            let reply = rpc(&mut s, &mut r, id, switch_cmd(&name, model));
            id += 1;
            assert!(
                matches!(reply, ServerMsg::Done { .. }),
                "{harness} must accept switch --model {model}"
            );
        }
        serve.shutdown(&mut s, id);
    }
}

#[test]
fn listener_address_requires_complete_line() {
    assert_eq!(listener_address("ralph serve: listening on "), None);
    assert_eq!(
        listener_address("ralph serve: listening on /tmp/socket"),
        None
    );
    assert_eq!(listener_address("ralph serve: listening on \n"), None);
    assert_eq!(
        listener_address("warning\nralph serve: listening on /tmp/socket\n"),
        Some("/tmp/socket")
    );
    assert_eq!(listener_address("other listening on /tmp/socket\n"), None);
}

#[test]
fn listener_address_accepts_a_complete_event_row() {
    assert_eq!(
        listener_address("12:34:56  ●  serve     listening on /tmp/socket\n"),
        Some("/tmp/socket")
    );
    assert_eq!(
        listener_address("12:34:56  ●  serve     listening on /tmp/socket"),
        None
    );
}

#[test]
fn local_missing_mcp_is_in_startup_warnings() {
    let test = std::thread::current().name().unwrap().to_string();
    if std::env::var_os("RALPH_LOCAL_MCP_WARNING_CHILD").is_none() {
        let dir = temp_fx_dir(
            "rf-mcp-",
            "[workers]\nshell = 'none'\n[chat]\nmcp_servers = ['missing-log-test']\n",
        );
        run_child(dir.path(), &test, "RALPH_LOCAL_MCP_WARNING_CHILD", "yes");
        return;
    }
    let store = std::env::current_dir().unwrap().join("store");
    let settings = load_settings(&store, None, Some(0)).unwrap();
    let assembled = assemble(AssembleOptions {
        store_dir: &store,
        store_root: store.clone(),
        settings: &settings,
        fork: None,
        model_args: vec![],
        skills: &[],
        worktree_dir: None,
        custom_prompt: CustomPrompt::default(),
        output: TurnOutput {
            gate: Arc::new(OutputGate::new()),
            sink: Arc::new(RecordingSink::default()),
            reply_display: ReplyDisplay::default(),
            show_tools: false,
        },
        events: Arc::new(|_| {}),
    })
    .unwrap();
    let expected =
        "chat: MCP server \"missing-log-test\" not found in ~/.claude.json; continuing without it";
    assert_eq!(
        assembled
            .start_warnings
            .iter()
            .filter(|warning| warning.as_str() == expected)
            .count(),
        1,
        "local startup must receive the existing exact warning text"
    );
}
