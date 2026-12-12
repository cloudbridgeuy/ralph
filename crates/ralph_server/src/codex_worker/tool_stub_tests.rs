use super::*;
use crate::workers::headless::install_stub;
use ralph_core::worker::{tool_path, ChildSession, ToolMark};

const STUB: &str = "#!/bin/sh\ncat \"$(dirname \"$0\")/codex.jsonl\"\n";
const FIXTURE: &str = include_str!("../../../core/src/worker/headless/tools/fixtures/codex.jsonl");

fn open_tool(store: &Path) -> Option<(usize, String)> {
    let text = fs::read_to_string(tool_path(store, "A")).ok()?;
    ToolMark::parse(&text).map(|mark| (mark.others, mark.label()))
}

#[test]
fn codex_stub_on_the_child_path_drives_the_tool_mark() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(CODEX_COMMAND);
    command.args(["app-server", "--listen", "stdio://"]).env(
        "PATH",
        install_stub(dir.path(), CODEX_COMMAND, STUB, FIXTURE),
    );
    let (mut child, stdin, stdout, _) = spawn_piped(command, ChildSession::Group).unwrap();
    let log = CappedLog::new(None, "stub");
    let (lines, _) = pipe_lines(stdout, &log);
    let markers = WorkerMarkers::new(dir.path(), "A");
    let mut wire = Wire {
        rpc: Rpc::default(),
        stdin: logged_stdin(stdin, &log),
        lines,
        startup: McpStartup::default(),
        heartbeat: Heartbeat::new(markers.activity, markers.gone),
        closing: Arc::new(AtomicBool::new(false)),
        verify_limit: None,
    };
    let command = Some((0, "commandExecution".to_string()));
    let mut seen = Vec::new();
    while wire.next_frame(None).is_ok() {
        seen.push(open_tool(dir.path()));
    }
    stop_child(&mut child);
    assert_eq!(
        seen,
        [
            None,
            None,
            None,
            command.clone(),
            Some((1, "commandExecution".to_string())),
            command.clone(),
            command,
            None,
            Some((0, "fileChange".to_string())),
            None,
            None,
            None,
        ]
    );
}
