use super::local::{colored, paint_reply};
use super::RemoteSession;
use crate::chat::prompt::screen_columns;
use crate::chat::resize::{RemoteWatch, Resize};
use crate::chat::resolve_rex_pane;
use crate::chat::term_status::{ClearOnDrop, TermStatus};
use crate::highlight::{ThemeConfig, ThemeError};
use crate::render::image::{detect, disk_image, enable_images};
use crate::signal::{self, Armed};
use crate::turn_sink::{ReplyWidth, TerminalSink};
use ralph_core::chat_name::title_name;
use ralph_core::chat_status::Status;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::chunk::ChunkType;
use ralph_core::kitty::{parse_image_markers, Segment};
use ralph_core::program_status::{
    report_for, Phase, Report, RexPane, State, StatusSetting, Stdout,
};
use ralph_core::stream::blocks::OutputBlock;
use ralph_core::turn_event::{TurnEvent, TurnSink};
use ralph_server::chat::serve_proto::{Bar, ClientMsg, ServerMsg};
use ralph_server::config::ChatSection;
use ralph_server::subprocess::OutputGate;
use ralph_server::watches::locked;
use std::io::IsTerminal;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

pub(super) struct Term {
    rex: Option<RexPane>,
    titled: bool,
    replied: AtomicBool,
    titled_status: Mutex<(String, ClearOnDrop)>,
}

fn fresh_status(rex: Option<RexPane>, titled: bool) -> ClearOnDrop {
    ClearOnDrop(Arc::new(TermStatus::new(rex, titled)))
}

impl Term {
    fn new(rex: Option<RexPane>, titled: bool) -> Self {
        Self {
            rex,
            titled,
            replied: AtomicBool::new(false),
            titled_status: Mutex::new((String::new(), fresh_status(rex, titled))),
        }
    }

    fn from_chat(chat: &ChatSection) -> Self {
        let tty = std::io::stdout().is_terminal();
        let rex = resolve_rex_pane(
            StatusSetting::from_bool(chat.terminal_status),
            Stdout::from_is_terminal(tty),
            |key| std::env::var(key).ok(),
        );
        Self::new(rex, chat.terminal_title && tty)
    }

    pub(super) fn follow(&self, bar: Option<&Bar>) {
        let Some(bar) = bar else {
            return;
        };
        let name = title_name(&bar.label.name, bar.label.thread.as_deref());
        let mut held = locked(&self.titled_status);
        let (title, status) = &mut *held;
        if *title != name {
            if !title.is_empty() {
                *status = fresh_status(self.rex, self.titled);
            }
            status.0.start_title(&name);
            *title = name;
        }
        let phase = match self.replied.load(Ordering::SeqCst) {
            true => Phase::Replied,
            false => Phase::Prompt,
        };
        status
            .0
            .send(&report_for(phase, &Status::from(bar.clone())));
    }

    pub(super) fn unanswered(&self) {
        self.replied.store(false, Ordering::SeqCst);
    }

    fn working(&self) {
        let report = Report {
            state: State::Working,
            msg: None,
        };
        locked(&self.titled_status).1 .0.send(&report);
    }
}

impl Default for Term {
    fn default() -> Self {
        Self::new(None, false)
    }
}

struct Tracker(Arc<Resize>, Arc<Term>);

impl ReplyWidth for Tracker {
    fn begin(&self) {
        self.0.begin();
        self.1.replied.store(false, Ordering::SeqCst);
        self.1.working();
    }

    fn rendered(&self, cols: usize) {
        self.0.rendered(cols);
        self.1.replied.store(true, Ordering::SeqCst);
    }
}

#[derive(Default)]
pub(super) struct Shown {
    pub(super) term: Arc<Term>,
    pub(super) resize: Arc<Resize>,
    resized: Arc<AtomicBool>,
    at_prompt: Arc<AtomicBool>,
    spec_ui: bool,
    _winch: Option<Armed>,
}

struct Pictured(TerminalSink);

impl TurnSink for Pictured {
    fn emit(&self, mut event: TurnEvent) {
        if let TurnEvent::Blocks(blocks) = &mut event {
            load_images(blocks);
        }
        self.0.emit(event);
    }
}

fn load_images(blocks: &mut [OutputBlock]) {
    for block in blocks {
        let OutputBlock::Text(text) = block else {
            continue;
        };
        if matches!(text.chunk.chunk_type, ChunkType::Prose) {
            let segments = parse_image_markers(&text.chunk.content).into_iter();
            text.images = segments
                .filter_map(|segment| match segment {
                    Segment::Image { path, .. } => disk_image(&path),
                    Segment::Text(_) => None,
                })
                .collect();
        }
    }
}

pub(super) fn open(
    gate: &Arc<OutputGate>,
    thinking: ralph_core::chat_thinking::ThinkingMode,
    chat: &ChatSection,
) -> Result<(Box<dyn TurnSink>, Shown), ThemeError> {
    let resized = Arc::default();
    let shown = Shown {
        _winch: signal::arm_resize(&resized),
        resized,
        term: Arc::new(Term::from_chat(chat)),
        spec_ui: chat.capabilities.spec_ui,
        ..Shown::default()
    };
    enable_images(detect(colored(std::io::stdout().is_terminal())));
    let theme = ThemeConfig::from_config_and_env();
    let sink = TerminalSink::new(Some(Arc::clone(gate)), &theme, screen_columns)?
        .with_thinking(thinking)
        .with_reply_width(Arc::new(Tracker(
            Arc::clone(&shown.resize),
            Arc::clone(&shown.term),
        )));
    Ok((Box::new(Pictured(sink)), shown))
}

impl Shown {
    pub(super) fn at_prompt<T>(&self, read: impl FnOnce() -> T) -> T {
        self.at_prompt.store(true, Ordering::SeqCst);
        if self.resize.take_pending() {
            self.resized.store(true, Ordering::SeqCst);
        }
        let out = read();
        self.term.replied.store(false, Ordering::SeqCst);
        self.at_prompt.store(false, Ordering::SeqCst);
        out
    }

    pub(super) fn redraw(
        &self,
        socket: PathBuf,
        thread: Option<ThreadRef>,
        color: bool,
        sink: SyncSender<String>,
    ) -> Redraw {
        let done = Arc::new(AtomicBool::new(false));
        let (stop, state) = (Arc::clone(&done), Arc::clone(&self.resize));
        let (resized, at_prompt) = (Arc::clone(&self.resized), Arc::clone(&self.at_prompt));
        let spec_ui = self.spec_ui;
        let watch = thread::spawn(move || {
            paint_reply(color, spec_ui, |display| {
                let watch = RemoteWatch {
                    resized: &resized,
                    done: &stop,
                    at_prompt: &at_prompt,
                    state: &state,
                    display,
                    sink,
                    fetch: || fetch_last_reply(&socket, thread.clone()),
                };
                watch.run();
            });
        });
        Redraw {
            done,
            watch: Some(watch),
        }
    }
}

fn fetch_last_reply(socket: &std::path::Path, thread: Option<ThreadRef>) -> Option<String> {
    let request = ClientMsg::Reprint {
        thread,
        nth: NonZeroUsize::MIN,
    };
    match RemoteSession::side(socket, &request).ok()? {
        ServerMsg::Reprint { reprint } => Some(reprint.markdown),
        _ => None,
    }
}

pub(super) struct Redraw {
    done: Arc<AtomicBool>,
    watch: Option<JoinHandle<()>>,
}

impl Drop for Redraw {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Some(watch) = self.watch.take() {
            watch.join().ok();
        }
    }
}
