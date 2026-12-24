use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};

use crate::chat_draft::NO_EDITOR;
use crate::chat_status::{live_ids, Listed, RunningWorker};
use crate::program_status::RexBlock;
use crate::worker::{
    HarnessId, OpencodeRecord, SessionRecord, SpawnPlacement, SpawnRecord, WorkerId, WorkerIdError,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenSyntax {
    MissingId,
    ExtraWords,
    BadId(WorkerIdError),
}
impl fmt::Display for OpenSyntax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingId | Self::ExtraWords => f.write_str("Usage: /open <worker>"),
            Self::BadId(error) => write!(f, "{error}"),
        }
    }
}
impl std::error::Error for OpenSyntax {}

pub fn parse_open(args: &str) -> Result<WorkerId, OpenSyntax> {
    let mut words = args.split_whitespace();
    let id = words.next().ok_or(OpenSyntax::MissingId)?;
    if words.next().is_some() {
        return Err(OpenSyntax::ExtraWords);
    }
    WorkerId::parse(id).map_err(OpenSyntax::BadId)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SelectError {
    Unknown(WorkerId, Vec<WorkerId>),
    Ambiguous(WorkerId),
}

impl fmt::Display for SelectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(id, ids) => {
                write!(f, "Worker {id} is not live. ")?;
                if ids.is_empty() {
                    return f.write_str("No live workers");
                }
                f.write_str("Live workers: ")?;
                for (index, worker) in ids.iter().enumerate() {
                    if index > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{worker}")?;
                }
                Ok(())
            }
            Self::Ambiguous(id) => write!(f, "Worker {id} has multiple live owners"),
        }
    }
}
impl std::error::Error for SelectError {}

pub fn select<'a>(id: &WorkerId, listed: &'a [Listed]) -> Result<&'a RunningWorker, SelectError> {
    let mut matches = listed
        .iter()
        .filter_map(Listed::worker)
        .filter(|w| w.is_live() && &w.id == id);
    match (matches.next(), matches.next()) {
        (Some(_), Some(_)) => Err(SelectError::Ambiguous(id.clone())),
        (Some(worker), None) => Ok(worker),
        _ => {
            let mut ids = live_ids(listed);
            ids.sort();
            ids.dedup();
            Err(SelectError::Unknown(id.clone(), ids))
        }
    }
}

pub enum Session<'a> {
    Standard(&'a SessionRecord),
    Opencode(&'a OpencodeRecord),
}
#[derive(Debug, PartialEq, Eq)]
pub struct Checkout(PathBuf);
impl Checkout {
    pub fn as_path(&self) -> &Path {
        &self.0
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum FolderError {
    InPlace,
    WrongStore,
    WrongHarness,
    WrongLane,
    Relative(PathBuf),
}
impl fmt::Display for FolderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InPlace => write!(f, "Worker runs in place. No checkout to open"),
            Self::WrongStore => write!(f, "Session belongs to a different store"),
            Self::WrongHarness => write!(f, "Session harness does not match worker"),
            Self::WrongLane => write!(f, "Session checkout does not match lane"),
            Self::Relative(path) => {
                write!(f, "Session checkout is not absolute: {}", path.display())
            }
        }
    }
}
impl std::error::Error for FolderError {}

pub fn folder(
    store: &Path,
    worker: &RunningWorker,
    spawn: &SpawnRecord,
    session: Session<'_>,
) -> Result<Checkout, FolderError> {
    if matches!(spawn.placement, SpawnPlacement::InPlace { .. }) {
        return Err(FolderError::InPlace);
    }
    if spawn.harness != Some(worker.kind) {
        return Err(FolderError::WrongHarness);
    }
    let cwd = match session {
        Session::Standard(record) if worker.kind != HarnessId::Opencode => {
            if record.store.as_deref() != Some(store) {
                return Err(FolderError::WrongStore);
            }
            &record.cwd
        }
        Session::Opencode(record) if worker.kind == HarnessId::Opencode => &record.cwd,
        _ => return Err(FolderError::WrongHarness),
    };
    if !cwd.is_absolute() {
        return Err(FolderError::Relative(cwd.clone()));
    }
    if spawn.lane().is_some_and(|lane| Path::new(lane) != cwd) {
        return Err(FolderError::WrongLane);
    }
    Ok(Checkout(cwd.clone()))
}

#[derive(Debug)]
pub struct EditorCommand {
    program: PathBuf,
    args: Vec<OsString>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum EditorError {
    NoEditor,
    InteriorNul,
}
impl fmt::Display for EditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEditor => f.write_str(NO_EDITOR),
            Self::InteriorNul => f.write_str("editor command contains a NUL byte"),
        }
    }
}
impl std::error::Error for EditorError {}
impl EditorCommand {
    pub fn parse(raw: &[String]) -> Result<Self, EditorError> {
        let (program, args) = raw
            .split_first()
            .filter(|(p, _)| !p.trim().is_empty())
            .ok_or(EditorError::NoEditor)?;
        if raw.iter().any(|arg| arg.contains('\0')) {
            return Err(EditorError::InteriorNul);
        }
        Ok(Self {
            program: program.into(),
            args: args.iter().map(OsString::from).collect(),
        })
    }
}
#[derive(Debug)]
pub enum Launch {
    Tab(RexBlock, Checkout, EditorCommand),
    Here(Checkout, EditorCommand),
}
pub fn plan(dir: Checkout, editor: EditorCommand, rex: Option<RexBlock>) -> Launch {
    match rex {
        Some(block) => Launch::Tab(block, dir, editor),
        None => Launch::Here(dir, editor),
    }
}
impl Launch {
    pub fn argv(&self) -> (&OsStr, Vec<&OsStr>) {
        let mut args = Vec::new();
        let (program, editor) = match self {
            Self::Tab(block, dir, editor) => {
                args.extend(["run", "-s", block.as_str(), "--cwd"].map(OsStr::new));
                args.extend([
                    dir.0.as_os_str(),
                    OsStr::new("--"),
                    editor.program.as_os_str(),
                ]);
                (OsStr::new("rex"), editor)
            }
            Self::Here(_, editor) => (editor.program.as_os_str(), editor),
        };
        args.extend(editor.args.iter().map(OsString::as_os_str));
        args.push(OsStr::new("."));
        (program, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker::{decode_spawn_record, ChildState};
    const LANE: &str = r#"{"repo":"/r","lane":"/r/l","harness":"claude"}"#;
    fn check(raw: &str, cwd: &str, owner: &str) -> Result<Checkout, FolderError> {
        let fields = serde_json::json!({"session_id":"s","cwd":cwd,"store":owner,"inbox":"/i"});
        let s = serde_json::from_value(fields).unwrap();
        let p = decode_spawn_record(raw).unwrap();
        let w = RunningWorker::headless(WorkerId::parse("a").unwrap(), HarnessId::Claude);
        folder(Path::new("/s"), &w, &p, Session::Standard(&s))
    }
    fn launch(rex: Option<RexBlock>) -> Launch {
        let editor = EditorCommand::parse(&["e".into(), "a b".into()]).unwrap();
        plan(Checkout("/r".into()), editor, rex)
    }
    #[test]
    fn a_live_worker_opens_its_recorded_checkout_from_another_repo() {
        let raw = r#"{"repo":"/r","harness":"claude"}"#;
        assert_eq!(check(raw, "/r", "/s").unwrap().0, Path::new("/r"));
    }
    #[test]
    fn a_reused_lane_keeps_its_own_branch_and_in_place_has_no_checkout() {
        assert_eq!(check(LANE, "/r/l", "/s").unwrap().0, Path::new("/r/l"));
        let raw = r#"{"placement":"in_place","dir":"/r/l","harness":"claude"}"#;
        assert_eq!(check(raw, "/r/l", "/s").unwrap_err(), FolderError::InPlace);
    }
    #[test]
    fn a_closed_or_unknown_worker_lists_only_live_ids_in_order() {
        let row = |id| Listed::headless(id, HarnessId::Claude);
        let id = WorkerId::parse("x").unwrap();
        let mut rows = [row("z"), row("a"), row("x")];
        rows[2].worker_mut().unwrap().child = ChildState::Exited;
        let ids = ["a", "z"].map(|s| WorkerId::parse(s).unwrap());
        let expected = SelectError::Unknown(id.clone(), ids.to_vec());
        assert_eq!(select(&id, &rows).unwrap_err(), expected);
        let duplicate = [row("x"), row("x")];
        assert_eq!(
            select(&id, &duplicate).unwrap_err(),
            SelectError::Ambiguous(id)
        );
    }
    #[test]
    fn open_rejects_relative_cwd_wrong_owner_harness_and_lane() {
        assert!(check(LANE, "relative", "/s").is_err());
        assert!(check(LANE, "/r/l", "/wrong").is_err());
        assert!(check(LANE, "/r/other", "/s").is_err());
        let raw = r#"{"repo":"/r","lane":"/r/l","harness":"opencode"}"#;
        assert_eq!(
            check(raw, "/r/l", "/s").unwrap_err(),
            FolderError::WrongHarness
        );
    }
    #[test]
    fn rex_keeps_each_editor_argument_and_returns_after_tab_creation() {
        let cmd = launch(Some(RexBlock::parse("b").unwrap()));
        let expected = ["run", "-s", "b", "--cwd", "/r", "--", "e", "a b", "."];
        let (exe, args) = cmd.argv();
        assert_eq!(exe, OsStr::new("rex"));
        assert_eq!(args, expected.map(OsStr::new));
    }
    #[test]
    fn a_terminal_editor_gets_the_same_folder_and_arguments() {
        let cmd = launch(None);
        let (exe, args) = cmd.argv();
        assert_eq!(exe, OsStr::new("e"));
        assert_eq!(args, ["a b", "."].map(OsStr::new));
        assert!(matches!(cmd, Launch::Here(Checkout(path), _) if path == Path::new("/r")));
    }
    #[test]
    fn open_returns_the_draft_error_when_no_editor_is_set() {
        let err = EditorCommand::parse(&[]).unwrap_err();
        assert_eq!(err.to_string(), NO_EDITOR);
    }
}
