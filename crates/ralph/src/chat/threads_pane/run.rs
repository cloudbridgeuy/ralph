use super::draw::{draw, Palette};
use super::keys::map_key;
use super::term::Screen;
use super::wire::{spawn, WireCmd};
use crate::render::TerminalSurface;
use crate::signal;
use crate::theme_slots::ResolveColors;
use chrono::{Local, Timelike};
use crossterm::event::{self, Event as Input, KeyEventKind};
use ralph_core::chat_pane::Size;
use ralph_core::chat_socket::{serve_socket_path, StoreKey};
use ralph_core::serve_access::ConnectTarget;
use ralph_core::threads_pane::{step, Board, Effect, Event};
use ralph_server::config::AppConfig;
use ralph_server::wire::store::default_runtime_root;
use ralph_server::workers::canonical_store;
use std::error::Error;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const TICK: Duration = Duration::from_millis(30);
const FALLBACK_SIZE: (u16, u16) = (80, 24);

pub(crate) fn run(
    store: Option<PathBuf>,
    connect: Option<ConnectTarget>,
) -> Result<(), Box<dyn Error>> {
    if !io::stdout().is_terminal() {
        return Err("ralph thread watch needs a terminal".into());
    }
    let target = resolve_target(store, connect)?;
    let config = AppConfig::load().unwrap_or_default();
    let liveness = config.serve.liveness();
    let surface = TerminalSurface::stdout();
    let palette = surface.has_color().then(|| Palette {
        ui: config.theme.ui.resolve().0,
        status: config.theme.status.resolve().0,
    });

    let terminated = Arc::new(AtomicBool::new(false));
    let _armed = signal::arm_terminate(&terminated);

    let mut screen = Screen::enter()?;
    let (columns, rows) = crossterm::terminal::size().unwrap_or(FALLBACK_SIZE);
    let mut board = Board::connecting(Size { columns, rows });
    let wire = spawn(target, liveness);

    screen.draw(|frame| draw(frame, &board, palette.as_ref()))?;
    let mut last_minute = Local::now().time().minute();

    while !terminated.load(Ordering::SeqCst) {
        let mut dirty = false;
        let mut quit = false;

        while let Ok(event) = wire.events.try_recv() {
            let (next, effects) = step(board, event);
            board = next;
            apply_effects(&effects, &wire.cmd, &mut dirty, &mut quit);
            if quit {
                break;
            }
        }
        if quit {
            break;
        }

        if event::poll(TICK).unwrap_or(false) {
            match event::read() {
                Ok(Input::Key(key)) if key.kind == KeyEventKind::Press => {
                    if let Some(board_key) = map_key(key) {
                        let (next, effects) = step(board, Event::Key(board_key));
                        board = next;
                        apply_effects(&effects, &wire.cmd, &mut dirty, &mut quit);
                    }
                }
                Ok(Input::Resize(columns, rows)) => {
                    let (next, effects) = step(board, Event::Resized(Size { columns, rows }));
                    board = next;
                    apply_effects(&effects, &wire.cmd, &mut dirty, &mut quit);
                }
                _ => {}
            }
        }
        if quit {
            break;
        }

        let now = Local::now().time();
        if now.minute() != last_minute {
            last_minute = now.minute();
            let (next, effects) = step(board, Event::Clock(now));
            board = next;
            apply_effects(&effects, &wire.cmd, &mut dirty, &mut quit);
        }

        if dirty {
            screen.draw(|frame| draw(frame, &board, palette.as_ref()))?;
        }
    }

    drop(wire);
    drop(screen);
    Ok(())
}

fn apply_effects(
    effects: &[Effect],
    cmd: &std::sync::mpsc::Sender<WireCmd>,
    dirty: &mut bool,
    quit: &mut bool,
) {
    for effect in effects {
        match effect {
            Effect::Draw => *dirty = true,
            Effect::PollNow => {
                let _ = cmd.send(WireCmd::PollNow);
            }
            Effect::Quit => *quit = true,
        }
    }
}

fn resolve_target(
    store: Option<PathBuf>,
    connect: Option<ConnectTarget>,
) -> Result<ConnectTarget, Box<dyn Error>> {
    if let Some(target) = connect {
        return Ok(target);
    }
    let main = crate::chat::store_dir(store)?;
    let root = default_runtime_root()?;
    let socket = serve_socket_path(&root, &StoreKey::of(&canonical_store(main)));
    Ok(ConnectTarget::Socket(socket))
}
