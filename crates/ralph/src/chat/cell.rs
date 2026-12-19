use crate::ansi::{DIM, RESET};
use crate::signal;
use ralph_core::cancel::CancelToken;
use ralph_core::chat_cell::{
    bang, build_message, diff_snapshots, display_results, parse_cells, parse_snapshots, shell_cell,
    shell_stdin, strip_shell_preamble, Bang, Cell, CellLimits, CellRun, SavedState, ShellKind,
};
use ralph_core::chat_cell_stream::{ends_at_line_start, PreambleGate, Sanitizer};
use ralph_server::subprocess::detach_from_terminal;
use ralph_server::subprocess::kill_process_group;
use ralph_server::warn::warn;
use std::borrow::Cow;
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::chat::inbox::Display;
use crate::render::image::render_cell_display;
use ralph_server::chat::turn::TurnOutcome;

const POLL: Duration = Duration::from_millis(50);
const SHELL_RUNTIME: &str = "shell";
const SNAPSHOT_FD: i32 = 3;

#[derive(Default)]
pub struct ShellState {
    saved: SavedState,
    warned_unsupported: bool,
    quiet: bool,
}

impl ShellState {
    pub fn silence(&mut self) {
        self.quiet = true;
    }
}

pub struct Prepared {
    pub sent: String,
    pub shown: Option<String>,
}

enum Target {
    Plain(PathBuf),
    Shell {
        program: PathBuf,
        kind: Option<ShellKind>,
    },
}

struct Launch<'a> {
    program: &'a Path,
    args: &'static [&'static str],
    stdin: String,
    snapshot: bool,
}

struct Finished {
    run: CellRun,
    snapshot: Vec<u8>,
}

struct Screen {
    at_line_start: Mutex<bool>,
    quiet: bool,
}

impl Screen {
    fn new(quiet: bool) -> Self {
        Self {
            at_line_start: Mutex::new(true),
            quiet,
        }
    }

    fn write(&self, text: &str) {
        if text.is_empty() || self.quiet {
            return;
        }
        let mut at_line_start = self
            .at_line_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        *at_line_start = ends_at_line_start(text, *at_line_start);
    }

    fn end_line(&self) {
        let at_line_start = *self
            .at_line_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !at_line_start {
            self.write("\n");
        }
    }
}

struct Echo {
    gate: PreambleGate,
    clean: Sanitizer,
    screen: Arc<Screen>,
}

impl Echo {
    fn show(&mut self, chunk: &[u8]) {
        self.screen.write(&self.clean.feed(self.gate.feed(chunk)));
    }

    fn finish(mut self) {
        self.screen.write(&self.clean.finish());
    }
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

fn find_on_path(runtime: &str, path: &OsString) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join(runtime))
        .find(|candidate| is_executable(candidate))
}

fn resolve_shell() -> Option<Target> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_string());
    is_executable(Path::new(&shell)).then(|| Target::Shell {
        kind: ShellKind::detect(&shell),
        program: PathBuf::from(shell),
    })
}

fn resolve_runtimes(cells: &[Cell]) -> Result<Vec<Target>, Vec<&str>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found: Vec<(&str, Option<Target>)> = cells
        .iter()
        .map(|cell| {
            let target = if cell.runtime == SHELL_RUNTIME {
                resolve_shell()
            } else {
                find_on_path(&cell.runtime, &path).map(Target::Plain)
            };
            (cell.runtime.as_str(), target)
        })
        .collect();
    let mut missing: Vec<&str> = found
        .iter()
        .filter(|(_, target)| target.is_none())
        .map(|(runtime, _)| *runtime)
        .collect();
    missing.dedup();
    if missing.is_empty() {
        Ok(found.into_iter().filter_map(|(_, target)| target).collect())
    } else {
        Err(missing)
    }
}

fn read_all(mut source: impl Read, mut echo: Option<Echo>) -> Vec<u8> {
    let mut captured = Vec::new();
    let mut chunk = [0u8; 4096];
    while let Ok(read @ 1..) = source.read(&mut chunk) {
        if let Some(echo) = echo.as_mut() {
            echo.show(&chunk[..read]);
        }
        captured.extend_from_slice(&chunk[..read]);
    }
    if let Some(echo) = echo {
        echo.finish();
    }
    captured
}

fn spawn_read(
    source: impl Read + Send + 'static,
    echo: Option<Echo>,
) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || read_all(source, echo))
}

fn route_to_snapshot_fd(command: &mut Command, write_fd: i32) {
    unsafe {
        command.pre_exec(move || {
            if write_fd == SNAPSHOT_FD {
                let flags = libc::fcntl(SNAPSHOT_FD, libc::F_GETFD);
                if flags < 0
                    || libc::fcntl(SNAPSHOT_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0
                {
                    return Err(io::Error::last_os_error());
                }
            } else if libc::dup2(write_fd, SNAPSHOT_FD) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn run_cell(
    launch: &Launch,
    cell: &Cell,
    (color, quiet): (bool, bool),
) -> io::Result<Option<Finished>> {
    let cancel = CancelToken::default();
    let _armed = signal::arm(&cancel);
    let mut command = Command::new(launch.program);
    let (stdout_reader, stdout_writer) = io::pipe()?;
    let (stderr_reader, stderr_writer) = io::pipe()?;
    command
        .args(launch.args)
        .stdin(Stdio::piped())
        .stdout(stdout_writer)
        .stderr(stderr_writer);
    detach_from_terminal(&mut command);
    ralph_server::subprocess::default_sigttou_in(&mut command);
    let snapshot_pipe = if launch.snapshot {
        let (reader, writer) = io::pipe()?;
        route_to_snapshot_fd(&mut command, writer.as_raw_fd());
        Some((reader, writer))
    } else {
        None
    };
    let mut child = command.spawn()?;
    drop(command);
    let snapshot_reader = snapshot_pipe.map(|(reader, writer)| {
        drop(writer);
        reader
    });
    let stdin = child.stdin.take();
    let input = launch.stdin.clone();
    let writer = thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(input.as_bytes());
        }
    });
    let screen = Arc::new(Screen::new(quiet));
    let echo = || Echo {
        gate: PreambleGate::new(launch.snapshot),
        clean: Sanitizer::new(color),
        screen: Arc::clone(&screen),
    };
    let stdout = spawn_read(stdout_reader, Some(echo()));
    let stderr = spawn_read(stderr_reader, Some(echo()));
    let snapshot = snapshot_reader.map(|reader| spawn_read(reader, None));
    let status = loop {
        if cancel.is_cancelled() || signal::is_terminated() {
            kill_process_group(&mut child);
            break None;
        }
        match child.try_wait()? {
            Some(status) => break Some(status),
            None => thread::sleep(POLL),
        }
    };
    let _ = writer.join();
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    let snapshot = snapshot
        .and_then(|reader| reader.join().ok())
        .unwrap_or_default();
    screen.end_line();
    Ok(status.map(|status| Finished {
        run: CellRun {
            cell: cell.clone(),
            exit: status
                .code()
                .or_else(|| status.signal().map(|sig| 128 + sig)),
            stdout: shown_output(&stdout, launch.snapshot),
            stderr: shown_output(&stderr, launch.snapshot),
        },
        snapshot,
    }))
}

fn shown_output(raw: &[u8], stateful: bool) -> String {
    let text = String::from_utf8_lossy(raw);
    if stateful {
        strip_shell_preamble(&text).to_string()
    } else {
        text.into_owned()
    }
}

fn plain_stdin(cell: &Cell) -> String {
    format!("{}\n", cell.code)
}

fn launch_for<'a>(target: &'a Target, cell: &Cell, state: &mut ShellState) -> Launch<'a> {
    match target {
        Target::Plain(program) => Launch {
            program,
            args: &[],
            stdin: plain_stdin(cell),
            snapshot: false,
        },
        Target::Shell {
            program,
            kind: Some(kind),
        } => Launch {
            program,
            args: &["-i"],
            stdin: shell_stdin(*kind, &state.saved, &cell.code),
            snapshot: true,
        },
        Target::Shell {
            program,
            kind: None,
        } => {
            if !state.warned_unsupported {
                state.warned_unsupported = true;
                warn("`!shell` keeps state only for zsh and bash; this shell runs without it.");
            }
            Launch {
                program,
                args: &["-i"],
                stdin: plain_stdin(cell),
                snapshot: false,
            }
        }
    }
}

fn absorb_snapshot(state: &mut ShellState, snapshot: &[u8]) {
    state.saved = match parse_snapshots(snapshot) {
        Some((start, end)) => diff_snapshots(&end, &start),
        None => {
            warn("`!shell` state could not be read; starting clean.");
            SavedState::default()
        }
    };
}

fn announce(index: usize, runtime: &str, color: bool) {
    let (dim, reset) = if color { (DIM, RESET) } else { ("", "") };
    println!("{dim}▸ cell {index} · {runtime}{reset}");
}

fn expand(message: &str) -> Cow<'_, str> {
    match bang(message) {
        Bang::Send(body) | Bang::Local(body) => Cow::Owned(shell_cell(body)),
        Bang::Plain => Cow::Borrowed(message),
    }
}

pub(super) fn show(out: &mut dyn Write, display: &Display, shown: &str) {
    let _ = out.write_all(render_cell_display(&display.ctx, shown, display.theme).as_bytes());
    let _ = out.flush();
}

pub fn prepare(
    message: &str,
    limits: CellLimits,
    state: &mut ShellState,
    color: bool,
) -> Result<Prepared, TurnOutcome> {
    let message = &*expand(message);
    let cells = parse_cells(message);
    if cells.is_empty() {
        return Ok(Prepared {
            sent: message.to_string(),
            shown: None,
        });
    }
    let runs = run_cells(&cells, state, color)?;
    Ok(Prepared {
        sent: build_message(message, &runs, limits),
        shown: Some(display_results(message, &runs)),
    })
}

pub fn run_local(
    message: &str,
    state: &mut ShellState,
    color: bool,
) -> Result<String, TurnOutcome> {
    let message = &*expand(message);
    let runs = run_cells(&parse_cells(message), state, color)?;
    Ok(display_results(message, &runs))
}

fn run_cells(
    cells: &[Cell],
    state: &mut ShellState,
    color: bool,
) -> Result<Vec<CellRun>, TurnOutcome> {
    let targets = resolve_runtimes(cells).map_err(|missing| {
        missing
            .iter()
            .for_each(|runtime| warn(format!("runtime `{runtime}` not found")));
        TurnOutcome::Unanswered
    })?;
    let mut runs = Vec::new();
    for (index, (target, cell)) in targets.iter().zip(cells).enumerate() {
        if !state.quiet {
            announce(index + 1, &cell.runtime, color);
        }
        let launch = launch_for(target, cell, state);
        match run_cell(&launch, cell, (color, state.quiet)) {
            Ok(Some(finished)) => {
                if launch.snapshot {
                    absorb_snapshot(state, &finished.snapshot);
                }
                runs.push(finished.run);
            }
            Ok(None) => {
                warn("Cell cancelled.");
                return Err(if signal::is_terminated() {
                    TurnOutcome::Exit
                } else {
                    TurnOutcome::Unanswered
                });
            }
            Err(e) => {
                warn(format!("cell `{}` failed to run: {e}", cell.runtime));
                if launch.snapshot {
                    state.saved = SavedState::default();
                }
                return Err(TurnOutcome::Unanswered);
            }
        }
    }
    Ok(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lookup_needs_an_executable_file_by_exact_name() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool");
        std::fs::write(&tool, "").unwrap();
        let path = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(find_on_path("tool", &path), None);
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_on_path("tool", &path), Some(tool));
        assert_eq!(find_on_path("too", &path), None);
    }

    #[test]
    fn show_writes_the_rendered_cell_to_the_writer() {
        let highlighter = crate::highlight::Highlighter::new();
        let theme = crate::markdown::MarkdownTheme::default();
        let display = Display {
            ctx: crate::render::RenderContext::new(&highlighter, false),
            theme: &theme,
            color: false,
            ui: crate::ui_theme::UiColors::default(),
        };
        let mut out = Vec::new();
        show(&mut out, &display, "**ran** `ls`");
        let expected =
            crate::render::image::render_cell_display(&display.ctx, "**ran** `ls`", &theme);
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }
}
