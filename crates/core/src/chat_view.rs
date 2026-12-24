use crate::chat_hold::{command_args, HoldCompletion};
use crate::kitty::{parse_image_markers, Segment};
use crate::program_status::{rex_split_argv, RexBlock, RexSplit, Stdout};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::Path;

mod rex_float;

pub use rex_float::{
    focused_float_argv, parse_rex_location, view_float_argv, RexLocation, REX_WHOAMI_ARGV,
};

const VIEW: &str = "/view";
const INLINE_FLAG: &str = "--inline";
pub const VIEW_USAGE: &str = "Usage: /view [--inline] <file.md>";
pub const MAX_VIEW_BYTES: u64 = 2 * 1024 * 1024;
const MARKDOWN_EXTENSIONS: [&str; 2] = ["md", "markdown"];
const DEFAULT_PAGER: &str = "less";
const DEFAULT_PAGER_ARG: &str = "-r";
const NO_PAGER: &str = "none";
const CTRL_C: u8 = 0x03;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Default,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ViewPath(String);

impl ViewPath {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(VIEW_USAGE.to_string());
        }
        Ok(Self(trimmed.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ViewPath {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<ViewPath> for String {
    fn from(value: ViewPath) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewRequest {
    pub path: ViewPath,
    pub mode: ViewMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewUsage;

impl std::fmt::Display for ViewUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(VIEW_USAGE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Missing,
    Dir,
    File { bytes: u64 },
}

struct RawArgs<'a>(&'a str);

impl<'a> RawArgs<'a> {
    fn new(raw: &'a str) -> Self {
        Self(raw.trim())
    }

    fn take_leading_inline(&mut self) -> bool {
        let Some(rest) = self.0.strip_prefix(INLINE_FLAG) else {
            return false;
        };
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            self.0 = rest.trim_start();
            true
        } else {
            false
        }
    }

    fn take_trailing_inline(&mut self) -> bool {
        let Some(rest) = self.0.strip_suffix(INLINE_FLAG) else {
            return false;
        };
        if rest.is_empty() || rest.ends_with(char::is_whitespace) {
            self.0 = rest.trim_end();
            true
        } else {
            false
        }
    }

    fn into_path(self) -> Result<ViewPath, ViewUsage> {
        if self.0.is_empty() {
            Err(ViewUsage)
        } else {
            Ok(ViewPath(self.0.to_string()))
        }
    }
}

impl ViewRequest {
    pub fn parse(raw: &str) -> Result<Self, ViewUsage> {
        let mut args = RawArgs::new(raw);
        let leading = args.take_leading_inline();
        let trailing = args.take_trailing_inline();
        let mode = if leading || trailing {
            ViewMode::Inline
        } else {
            ViewMode::Default
        };
        Ok(Self {
            path: args.into_path()?,
            mode,
        })
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            MARKDOWN_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

pub fn view_refusal(path: &Path, kind: FileKind) -> Option<String> {
    let shown = path.display();
    match kind {
        FileKind::Missing => Some(format!("/view: no such file: {shown}")),
        FileKind::Dir => Some(format!("/view: {shown} is a directory")),
        _ if !is_markdown(path) => Some(format!("/view shows .md and .markdown files: {shown}")),
        FileKind::File { bytes } if bytes > MAX_VIEW_BYTES => Some(format!(
            "/view: {shown} is {bytes} bytes; the limit is {MAX_VIEW_BYTES}"
        )),
        FileKind::File { .. } => None,
    }
}

fn rebase(path: &str, dir: &Path) -> String {
    if path.starts_with('/') || path.starts_with('~') {
        path.to_string()
    } else {
        dir.join(path).display().to_string()
    }
}

pub fn rebase_images(text: &str, dir: &Path) -> String {
    parse_image_markers(text)
        .into_iter()
        .map(|segment| match segment {
            Segment::Text(text) => text,
            Segment::Image { alt, path } => format!("![{alt}]({})", rebase(&path, dir)),
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathQuery {
    pub span: Range<usize>,
    pub dir: String,
    pub prefix: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

pub fn view_path_query(line: &str, cursor: usize) -> Option<PathQuery> {
    let args = command_args(line, cursor, VIEW)?.trim_start();
    let typed = args
        .strip_prefix(INLINE_FLAG)
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map_or(args, str::trim_start);
    let split = typed.rfind('/').map_or(0, |slash| slash + 1);
    Some(PathQuery {
        span: cursor - typed.len()..cursor,
        dir: typed[..split].to_string(),
        prefix: typed[split..].to_string(),
    })
}

pub fn view_path_completion(query: &PathQuery, entries: &[DirEntry]) -> HoldCompletion {
    let shows_hidden = query.prefix.starts_with('.');
    let mut values: Vec<String> = entries
        .iter()
        .filter(|entry| entry.name.starts_with(&query.prefix))
        .filter(|entry| shows_hidden || !entry.name.starts_with('.'))
        .filter(|entry| entry.is_dir || is_markdown(Path::new(&entry.name)))
        .map(|entry| {
            let slash = if entry.is_dir { "/" } else { "" };
            format!("{}{}{slash}", query.dir, entry.name)
        })
        .collect();
    values.sort();
    HoldCompletion {
        span: query.span.clone(),
        values,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagerCommand {
    pub program: String,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewPager {
    Direct,
    Command(PagerCommand),
}

fn default_pager(target: ViewTarget) -> ViewPager {
    match target {
        ViewTarget::Inline => ViewPager::Command(PagerCommand {
            program: DEFAULT_PAGER.to_string(),
            args: vec![DEFAULT_PAGER_ARG.to_string()],
        }),
        ViewTarget::Rex(_) => ViewPager::Direct,
    }
}

fn default_pager_label(target: ViewTarget) -> String {
    match target {
        ViewTarget::Inline => format!("{DEFAULT_PAGER} {DEFAULT_PAGER_ARG}"),
        ViewTarget::Rex(_) => NO_PAGER.to_string(),
    }
}

pub fn resolve_view_pager(config: Option<&str>, target: ViewTarget) -> (ViewPager, Option<String>) {
    let Some(configured) = config else {
        return (default_pager(target), None);
    };
    let mut words = configured.split_whitespace().map(str::to_string);
    match words.next() {
        None => (
            default_pager(target),
            Some(format!(
                "[chat] view_pager is empty; using \"{}\"",
                default_pager_label(target)
            )),
        ),
        Some(_) if configured.trim() == NO_PAGER => (ViewPager::Direct, None),
        Some(program) => (
            ViewPager::Command(PagerCommand {
                program,
                args: words.collect(),
            }),
            None,
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show<'a> {
    Print,
    PrintAndWait,
    Page(&'a PagerCommand),
}

pub fn show_plan(pager: &ViewPager, stdin_tty: bool, stdout: Stdout) -> Show<'_> {
    match (stdout, pager) {
        (Stdout::NotTty, _) => Show::Print,
        (Stdout::Tty, ViewPager::Command(command)) => Show::Page(command),
        (Stdout::Tty, ViewPager::Direct) if stdin_tty => Show::PrintAndWait,
        (Stdout::Tty, ViewPager::Direct) => Show::Print,
    }
}

pub fn quits(key: &[u8]) -> bool {
    matches!(key.first(), Some(&(b'q' | CTRL_C)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RexPlacement {
    Pane,
    Float,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ViewTarget {
    #[default]
    Inline,
    Rex(RexPlacement),
}

pub fn resolve_view_target(config: Option<&str>) -> (ViewTarget, Option<String>) {
    match config.map(str::trim) {
        None | Some("inline") => (ViewTarget::Inline, None),
        Some("rex-pane") => (ViewTarget::Rex(RexPlacement::Pane), None),
        Some("rex-float") => (ViewTarget::Rex(RexPlacement::Float), None),
        Some(other) => (
            ViewTarget::Inline,
            Some(format!(
                "[chat] view = {other:?} is not \"inline\", \"rex-pane\" or \"rex-float\"; using \"inline\""
            )),
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewSite {
    pub block: RexBlock,
    pub exe: String,
    pub cwd: String,
    pub store: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewHost {
    pub placement: RexPlacement,
    pub site: ViewSite,
}

pub fn view_host(target: ViewTarget, stdout: Stdout, found: Option<ViewSite>) -> Option<ViewHost> {
    match (target, stdout) {
        (ViewTarget::Rex(placement), Stdout::Tty) => found.map(|site| ViewHost { placement, site }),
        _ => None,
    }
}

fn view_label(file: &Path) -> String {
    let name = file.file_name().unwrap_or(file.as_os_str());
    format!("view {}", name.to_string_lossy())
}

fn view_command(site: &ViewSite, file: &Path) -> Vec<String> {
    let file = file.to_string_lossy();
    [&site.exe, "view", "--store", &site.store, &file]
        .map(str::to_string)
        .to_vec()
}

pub fn view_split_argv(site: &ViewSite, file: &Path) -> Vec<String> {
    let split = RexSplit {
        block: &site.block,
        label: &view_label(file),
        cwd: &site.cwd,
    };
    rex_split_argv(split, view_command(site, file))
}

pub fn view_split_notice(error: &str) -> String {
    let first = error.lines().next().unwrap_or_default();
    format!("/view: {first}; showing inline")
}

#[cfg(test)]
mod tests;
