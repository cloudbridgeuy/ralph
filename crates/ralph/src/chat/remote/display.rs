use super::local::paint_reply;
use super::{greet, read_push, RemoteSession};
use crate::chat::prompt::screen_columns;
use crate::chat::resize::{RemoteWatch, Resize};
use crate::chat::resolve_rex_pane;
use crate::chat::term_status::{ClearOnDrop, TermStatus};
use crate::highlight::{ThemeConfig, ThemeError};
use crate::render::image::{detect, enable_images, enabled};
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
use ralph_core::serve_access::ConnectTarget;
use ralph_core::serve_remote::{reassemble_bytes, RemotePath};
use ralph_core::stream::blocks::{ImageFile, OutputBlock};
use ralph_core::turn_event::{TurnEvent, TurnSink, Wait};
use ralph_server::chat::serve_proto::{encode_frame, Bar, ClientMsg, ServerMsg};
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

    fn answered(&self) {
        self.replied.store(true, Ordering::SeqCst);
    }

    fn begin(&self) {
        self.unanswered();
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
        self.1.begin();
    }

    fn rendered(&self, cols: usize) {
        self.0.rendered(cols);
        self.1.answered();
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

struct Pictured {
    sink: TerminalSink,
    target: ConnectTarget,
}

impl TurnSink for Pictured {
    fn emit(&self, mut event: TurnEvent) {
        if enabled().is_some() {
            if let TurnEvent::Blocks(blocks) = &mut event {
                load_images(blocks, &self.target);
            }
        }
        self.sink.emit(event);
    }
}

fn load_images(blocks: &mut [OutputBlock], target: &ConnectTarget) {
    for block in blocks {
        let OutputBlock::Text(text) = block else {
            continue;
        };
        if matches!(text.chunk.chunk_type, ChunkType::Prose) {
            let segments = parse_image_markers(&text.chunk.content).into_iter();
            text.images = segments
                .filter_map(|segment| match segment {
                    Segment::Image { path, .. } => Some(fetch_remote_image(target, &path)),
                    Segment::Text(_) => None,
                })
                .collect();
        }
    }
}

pub(super) fn fetch_remote_image(target: &ConnectTarget, path: &str) -> ImageFile {
    let fallback = || ImageFile {
        path: path.to_string(),
        shown: PathBuf::from(path),
        bytes: None,
    };
    let Ok(remote_path) = RemotePath::parse(path) else {
        return fallback();
    };
    let Ok(Some(mut wire)) = greet(target, signal::is_terminated) else {
        return fallback();
    };
    let request = ClientMsg::ReadImage {
        thread: None,
        path: remote_path,
    };
    if wire.send(&encode_frame(2, &request)).is_err() {
        return fallback();
    }
    let mut chunks = Vec::new();
    loop {
        match wire.next() {
            Ok(Some(ServerMsg::BlobChunk(chunk))) => chunks.push(chunk),
            Ok(Some(ServerMsg::ImageDone { shown })) => {
                let bytes = reassemble_bytes(&chunks).ok();
                return ImageFile {
                    path: path.to_string(),
                    shown: PathBuf::from(shown.as_str()),
                    bytes,
                };
            }
            Ok(Some(msg)) if read_push(&msg).is_some() => {}
            Ok(None) => {}
            _ => return fallback(),
        }
    }
}

struct Unshown(Arc<Term>);

impl TurnSink for Unshown {
    fn emit(&self, event: TurnEvent) {
        match event {
            TurnEvent::Busy(Wait::Response) => self.0.begin(),
            TurnEvent::Blocks(blocks)
                if blocks
                    .iter()
                    .any(|block| matches!(block, OutputBlock::Text(_))) =>
            {
                self.0.answered();
            }
            _ => {}
        }
    }
}

pub(super) fn open_prompt_pane(chat: &ChatSection) -> (Box<dyn TurnSink>, Shown) {
    let term = Arc::new(Term::from_chat(chat));
    let shown = Shown {
        term: Arc::clone(&term),
        ..Shown::default()
    };
    (Box::new(Unshown(term)), shown)
}

pub(super) fn open(
    gate: &Arc<OutputGate>,
    thinking: ralph_core::chat_thinking::ThinkingMode,
    chat: &ChatSection,
    target: ConnectTarget,
) -> Result<(Box<dyn TurnSink>, Shown), ThemeError> {
    let resized = Arc::default();
    let shown = Shown {
        _winch: signal::arm_resize(&resized),
        resized,
        term: Arc::new(Term::from_chat(chat)),
        spec_ui: chat.capabilities.spec_ui,
        ..Shown::default()
    };
    let surface = crate::render::TerminalSurface::stdout();
    enable_images(
        chat.capabilities
            .images
            .then(|| detect(surface.has_color()))
            .flatten(),
    );
    let theme = ThemeConfig::from_config_and_env();
    let sink = TerminalSink::new(Some(Arc::clone(gate)), &theme, screen_columns)?
        .with_thinking(thinking)
        .with_spec_ui(chat.capabilities.spec_ui)
        .with_diagrams(super::local::client_diagrams_dir())
        .with_reply_width(Arc::new(Tracker(
            Arc::clone(&shown.resize),
            Arc::clone(&shown.term),
        )));
    Ok((Box::new(Pictured { sink, target }), shown))
}

impl Shown {
    pub(super) fn at_prompt<T>(&self, read: impl FnOnce() -> T) -> T {
        self.idle();
        let out = read();
        self.term.unanswered();
        self.busy();
        out
    }

    pub(super) fn idle(&self) {
        self.at_prompt.store(true, Ordering::SeqCst);
        if self.resize.take_pending() {
            self.resized.store(true, Ordering::SeqCst);
        }
    }

    pub(super) fn busy(&self) {
        self.at_prompt.store(false, Ordering::SeqCst);
    }

    pub(super) fn redraw(
        &self,
        target: ConnectTarget,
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
                    fetch: || fetch_last_reply(&target, thread.clone()),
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

fn fetch_last_reply(target: &ConnectTarget, thread: Option<ThreadRef>) -> Option<String> {
    let request = ClientMsg::Reprint {
        thread,
        nth: NonZeroUsize::MIN,
    };
    match RemoteSession::side(target, &request).ok()? {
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
