use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

mod ignore;

pub use ignore::{check_ignore_payload, without_ignored, CHECK_IGNORE_ARGS};

pub const KEEP_TURNS: usize = 20;
pub const SNAPSHOT_LOCK_WAIT: Duration = Duration::from_secs(5);
pub const SNAPSHOT_LOCK_POLL: Duration = Duration::from_millis(100);
pub const CHAT_OWNER: &str = "chat";
pub const CHAT_REF_PREFIX: &str = "refs/ralph/chat/";
const WORKER_REF_ROOT: &str = "refs/ralph/workers/";

pub fn snapshots_enabled(config_enabled: Option<bool>) -> bool {
    config_enabled.unwrap_or(true)
}

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "ralph"),
    ("GIT_AUTHOR_EMAIL", "ralph@localhost"),
    ("GIT_COMMITTER_NAME", "ralph"),
    ("GIT_COMMITTER_EMAIL", "ralph@localhost"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

impl Edge {
    fn name(self) -> &'static str {
        match self {
            Edge::Start => "start",
            Edge::End => "end",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerSite {
    pub store: PathBuf,
    pub id: String,
    pub worktree: PathBuf,
}

pub fn worker_owner(id: &str) -> String {
    format!("workers/{id}")
}

pub fn worker_ref_prefix(id: &str) -> String {
    format!("{WORKER_REF_ROOT}{id}/")
}

pub fn worker_ref(id: &str, turn: u64) -> String {
    format!("{}turn-{turn}", worker_ref_prefix(id))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RedNumber(pub u64);

pub fn red_ref(id: &str, red: RedNumber) -> String {
    format!("{}red-{}", worker_ref_prefix(id), red.0)
}

pub fn parse_worker_reds(id: &str, ref_list: &str) -> Vec<RedNumber> {
    let prefix = format!("{}red-", worker_ref_prefix(id));
    ref_list
        .lines()
        .filter_map(|line| line.trim().strip_prefix(&prefix))
        .filter_map(|number| number.parse::<u64>().ok())
        .filter(|number| *number > 0)
        .map(RedNumber)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub fn next_worker_red(reds: &[RedNumber]) -> Option<RedNumber> {
    reds.iter()
        .map(|red| red.0)
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .map(RedNumber)
}

pub fn parse_worker_turns(id: &str, ref_list: &str) -> Vec<u64> {
    let prefix = worker_ref_prefix(id);
    ref_list
        .lines()
        .filter_map(|line| line.trim().strip_prefix(prefix.as_str()))
        .filter_map(|rest| rest.strip_prefix("turn-"))
        .filter_map(|turn| turn.parse().ok())
        .collect::<BTreeSet<u64>>()
        .into_iter()
        .collect()
}

pub fn next_worker_turn(turns: &[u64]) -> u64 {
    turns.iter().max().map_or(0, |max| max + 1)
}

pub fn worker_refs(id: &str, turns: &[u64]) -> Vec<String> {
    turns.iter().map(|turn| worker_ref(id, *turn)).collect()
}

pub fn worker_refs_to_prune(id: &str, turns: &[u64], keep: usize) -> Vec<String> {
    let mut later: Vec<u64> = turns.iter().copied().filter(|turn| *turn > 0).collect();
    later.sort_unstable();
    later.dedup();
    let kept_later = keep.saturating_sub(usize::from(turns.contains(&0)));
    let pruned = later.len().saturating_sub(kept_later);
    worker_refs(id, &later[..pruned])
}

pub fn side_dir(store: &Path, slug: &str) -> PathBuf {
    store.join("snapshots").join(format!("{slug}.git"))
}

pub fn index_path(side: &Path, owner: &str) -> PathBuf {
    side.join("index").join(owner)
}

fn index_sibling(side: &Path, owner: &str, suffix: &str) -> PathBuf {
    let mut path = index_path(side, owner).into_os_string();
    path.push(suffix);
    PathBuf::from(path)
}

pub fn index_lock_path(side: &Path, owner: &str) -> PathBuf {
    index_sibling(side, owner, ".lock")
}

pub fn snapshot_lock_path(side: &Path, owner: &str) -> PathBuf {
    index_sibling(side, owner, ".ralph-lock")
}

pub fn snapshot_lock_expired(waited: Duration) -> bool {
    waited >= SNAPSHOT_LOCK_WAIT
}

pub fn chat_ref(turn: u64, edge: Edge) -> String {
    format!("{CHAT_REF_PREFIX}turn-{turn}/{}", edge.name())
}

pub fn parse_turns(ref_list: &str) -> Vec<u64> {
    ref_list
        .lines()
        .filter_map(|line| line.trim().strip_prefix(CHAT_REF_PREFIX))
        .filter_map(|rest| rest.strip_prefix("turn-"))
        .filter_map(|rest| rest.split_once('/'))
        .filter(|(_, edge)| *edge == "start" || *edge == "end")
        .filter_map(|(turn, _)| turn.parse().ok())
        .collect::<BTreeSet<u64>>()
        .into_iter()
        .collect()
}

pub fn next_turn(turns: &[u64]) -> u64 {
    turns.iter().max().map_or(1, |max| max + 1)
}

pub fn refs_to_prune(turns: &[u64], keep: usize) -> Vec<String> {
    let mut sorted = turns.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let pruned = sorted.len().saturating_sub(keep);
    sorted
        .into_iter()
        .take(pruned)
        .flat_map(|turn| [chat_ref(turn, Edge::Start), chat_ref(turn, Edge::End)])
        .collect()
}

pub fn delete_payload(refs: &[String]) -> String {
    refs.iter().map(|name| format!("delete {name}\n")).collect()
}

pub fn index_env(side: &Path, owner: &str) -> [(&'static str, OsString); 2] {
    [
        (
            "GIT_OBJECT_DIRECTORY",
            side.join("objects").into_os_string(),
        ),
        ("GIT_INDEX_FILE", index_path(side, owner).into_os_string()),
    ]
}

pub const HEAD_CHECK_ARGS: [&str; 4] = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStep {
    ReadEmpty,
    ReadHead,
    AddAll,
}

impl IndexStep {
    pub fn args(self, excludes: &[String]) -> Vec<String> {
        let base: &[&str] = match self {
            IndexStep::ReadEmpty => &["read-tree", "--empty"],
            IndexStep::ReadHead => &["read-tree", "-m", "-i", "HEAD"],
            IndexStep::AddAll => &["add", "-A", "--", "."],
        };
        let tail = match self {
            IndexStep::ReadEmpty | IndexStep::ReadHead => &[],
            IndexStep::AddAll => excludes,
        };
        base.iter()
            .map(|arg| arg.to_string())
            .chain(tail.iter().cloned())
            .collect()
    }
}

fn exclude_pathspec(repo: &Path, path: &Path) -> Option<String> {
    let parts = path
        .strip_prefix(repo)
        .ok()?
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| format!("{EXCLUDE_MAGIC}{}", parts.join("/")))
}

const EXCLUDE_MAGIC: &str = ":(exclude,literal,top)";

fn inside_without_pathspec(repo: &Path, path: &Path) -> bool {
    let inside = path
        .strip_prefix(repo)
        .is_ok_and(|rest| rest.components().next().is_some());
    inside && exclude_pathspec(repo, path).is_none()
}

pub fn not_excludable_message(repo: &Path, store: &Path, side: &Path) -> Option<String> {
    [("ralph store", store), ("snapshot repo folder", side)]
        .into_iter()
        .find(|(_, path)| inside_without_pathspec(repo, path))
        .map(|(label, path)| {
            format!(
                "the {label} {} is inside the repo but its path is not valid UTF-8; snapshots will include it",
                path.display()
            )
        })
}

pub fn repo_root_store_message(store: &Path, is_thread: bool) -> String {
    let folders = if is_thread {
        "snapshots folders"
    } else {
        "snapshots folder"
    };
    format!(
        "the ralph store {} is the repo root; snapshots skip only its {folders}",
        store.display()
    )
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => parts.push(part),
            },
            _ => parts.push(part),
        }
    }
    parts.iter().collect()
}

pub fn exclude_base(store: &Path, cwd: Option<PathBuf>) -> Option<PathBuf> {
    match cwd {
        Some(cwd) => Some(cwd),
        None => store.is_absolute().then(PathBuf::new),
    }
}

pub fn append_lexically(resolved: &Path, tail: &Path) -> PathBuf {
    normalize_lexically(&resolved.join(tail))
}

pub fn snapshot_excludes(repo: &Path, store: &Path, side: &Path, main_side: &Path) -> Vec<String> {
    let store_exclude = exclude_pathspec(repo, store);
    let mut excludes: Vec<String> = store_exclude.iter().cloned().collect();
    for dir in [side, main_side] {
        let covered = store_exclude.is_some() && dir.starts_with(store);
        if covered {
            continue;
        }
        if let Some(pathspec) = exclude_pathspec(repo, dir) {
            if !excludes.contains(&pathspec) {
                excludes.push(pathspec);
            }
        }
    }
    excludes
}

pub fn index_steps(has_head: bool) -> Vec<IndexStep> {
    let read = if has_head {
        IndexStep::ReadHead
    } else {
        IndexStep::ReadEmpty
    };
    vec![read, IndexStep::AddAll]
}

pub fn identity_env() -> [(&'static str, &'static str); 4] {
    IDENTITY
}

pub const HEAD_TRAILER: &str = "Ralph-Head";
pub const BASE_TRAILER: &str = "Ralph-Base";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotBase {
    pub head: String,
    pub base: Option<String>,
}

pub fn snapshot_message(ref_name: &str, base: Option<&SnapshotBase>) -> String {
    let Some(base) = base else {
        return ref_name.to_string();
    };
    let mut message = format!("{ref_name}\n\n{HEAD_TRAILER}: {}", base.head);
    if let Some(merge_base) = &base.base {
        message.push_str(&format!("\n{BASE_TRAILER}: {merge_base}"));
    }
    message
}

fn trailer_value<'a>(commit_text: &'a str, key: &str) -> Option<&'a str> {
    commit_text.lines().find_map(|line| {
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix(':'))
            .map(str::trim)
            .filter(|value| !value.is_empty())
    })
}

pub fn parse_snapshot_base(commit_text: &str) -> Option<SnapshotBase> {
    Some(SnapshotBase {
        head: trailer_value(commit_text, HEAD_TRAILER)?.to_string(),
        base: trailer_value(commit_text, BASE_TRAILER).map(str::to_string),
    })
}

pub fn commit_tree_args(side: &Path, tree: &str, message: &str) -> Vec<OsString> {
    vec![
        "-c".into(),
        "commit.gpgsign=false".into(),
        "--git-dir".into(),
        side.as_os_str().to_owned(),
        "commit-tree".into(),
        tree.into(),
        "-m".into(),
        message.into(),
    ]
}

pub fn update_ref_args(side: &Path, name: &str, commit: &str) -> Vec<OsString> {
    vec![
        "--git-dir".into(),
        side.as_os_str().to_owned(),
        "update-ref".into(),
        name.into(),
        commit.into(),
    ]
}

pub fn list_refs_args(side: &Path) -> Vec<OsString> {
    list_prefix_args(side, CHAT_REF_PREFIX)
}

pub fn list_prefix_args(side: &Path, prefix: &str) -> Vec<OsString> {
    vec![
        "--git-dir".into(),
        side.as_os_str().to_owned(),
        "for-each-ref".into(),
        "--format=%(refname)".into(),
        prefix.into(),
    ]
}

pub fn delete_refs_args(side: &Path) -> Vec<OsString> {
    vec![
        "--git-dir".into(),
        side.as_os_str().to_owned(),
        "update-ref".into(),
        "--stdin".into(),
    ]
}

pub fn gc_args(side: &Path) -> Vec<OsString> {
    vec![
        "--git-dir".into(),
        side.as_os_str().to_owned(),
        "gc".into(),
        "--auto".into(),
        "--prune=1.hour.ago".into(),
    ]
}

pub fn init_args(side: &Path) -> Vec<OsString> {
    vec![
        "init".into(),
        "--bare".into(),
        "-q".into(),
        side.as_os_str().to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshots_follow_the_loaded_config() {
        assert!(snapshots_enabled(Some(true)));
        assert!(!snapshots_enabled(Some(false)));
    }

    #[test]
    fn snapshots_default_on_when_the_config_failed_to_load() {
        assert!(snapshots_enabled(None));
    }

    #[test]
    fn side_and_index_paths() {
        let side = side_dir(Path::new("/s"), "ralph");
        assert_eq!(side, Path::new("/s/snapshots/ralph.git"));
        assert_eq!(
            index_path(&side, "chat"),
            Path::new("/s/snapshots/ralph.git/index/chat")
        );
    }

    #[test]
    fn chat_refs_name_turn_and_edge() {
        assert_eq!(chat_ref(3, Edge::Start), "refs/ralph/chat/turn-3/start");
        assert_eq!(chat_ref(12, Edge::End), "refs/ralph/chat/turn-12/end");
    }

    #[test]
    fn parse_turns_dedups_sorts_and_skips_noise() {
        let list = "refs/ralph/chat/turn-10/end\nrefs/ralph/chat/turn-2/start\nrefs/ralph/chat/turn-2/end\nrefs/ralph/chat/turn-x/end\nrefs/ralph/chat/turn-4/mid\nrefs/ralph/workers/a/turn-9/end\n\n";
        assert_eq!(parse_turns(list), [2, 10]);
        assert!(parse_turns("").is_empty());
    }

    #[test]
    fn next_turn_continues_after_max() {
        assert_eq!(next_turn(&[]), 1);
        assert_eq!(next_turn(&[2, 7, 5]), 8);
    }

    #[test]
    fn refs_to_prune_drops_oldest_turns_with_both_edges() {
        assert_eq!(
            refs_to_prune(&[5, 1, 3, 2], 2),
            [
                "refs/ralph/chat/turn-1/start",
                "refs/ralph/chat/turn-1/end",
                "refs/ralph/chat/turn-2/start",
                "refs/ralph/chat/turn-2/end",
            ]
        );
    }

    #[test]
    fn refs_to_prune_is_empty_within_keep() {
        assert!(refs_to_prune(&[1, 2], 2).is_empty());
        assert!(refs_to_prune(&[], 20).is_empty());
        assert!(refs_to_prune(&[1], 0).len() == 2);
    }

    #[test]
    fn delete_payload_has_one_line_per_ref() {
        let refs = vec!["refs/a".to_string(), "refs/b".to_string()];
        assert_eq!(delete_payload(&refs), "delete refs/a\ndelete refs/b\n");
        assert_eq!(delete_payload(&[]), "");
    }

    #[test]
    fn index_env_points_at_side_objects_and_owner_index() {
        let env = index_env(Path::new("/s/x.git"), "chat");
        assert_eq!(env[0].0, "GIT_OBJECT_DIRECTORY");
        assert_eq!(env[0].1, OsString::from("/s/x.git/objects"));
        assert_eq!(env[1].0, "GIT_INDEX_FILE");
        assert_eq!(env[1].1, OsString::from("/s/x.git/index/chat"));
    }

    #[test]
    fn identity_env_sets_author_and_committer() {
        let names: Vec<&str> = identity_env().iter().map(|(k, _)| *k).collect();
        assert_eq!(
            names,
            [
                "GIT_AUTHOR_NAME",
                "GIT_AUTHOR_EMAIL",
                "GIT_COMMITTER_NAME",
                "GIT_COMMITTER_EMAIL"
            ]
        );
    }

    fn strings(args: Vec<OsString>) -> Vec<String> {
        args.into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn base(head: &str, merge_base: Option<&str>) -> SnapshotBase {
        SnapshotBase {
            head: head.to_string(),
            base: merge_base.map(str::to_string),
        }
    }

    #[test]
    fn message_is_the_ref_name_without_a_base() {
        assert_eq!(snapshot_message("refs/x/1", None), "refs/x/1");
    }

    #[test]
    fn message_carries_head_and_base_trailers() {
        assert_eq!(
            snapshot_message("refs/x/1", Some(&base("h1", Some("b1")))),
            "refs/x/1\n\nRalph-Head: h1\nRalph-Base: b1"
        );
    }

    #[test]
    fn message_omits_the_base_trailer_when_unknown() {
        assert_eq!(
            snapshot_message("refs/x/1", Some(&base("h1", None))),
            "refs/x/1\n\nRalph-Head: h1"
        );
    }

    #[test]
    fn parse_round_trips_through_a_commit_object() {
        let message = snapshot_message("refs/x/1", Some(&base("h1", Some("b1"))));
        let commit = format!("tree t\nauthor a\n\n{message}\n");
        assert_eq!(parse_snapshot_base(&commit), Some(base("h1", Some("b1"))));
    }

    #[test]
    fn parse_reads_a_head_without_a_base() {
        assert_eq!(
            parse_snapshot_base("tree t\n\nrefs/x/1\n\nRalph-Head: h1\n"),
            Some(base("h1", None))
        );
    }

    #[test]
    fn parse_is_none_without_a_head_trailer() {
        assert_eq!(parse_snapshot_base("tree t\n\nrefs/x/1\n"), None);
        assert_eq!(parse_snapshot_base("Ralph-Head:   \n"), None);
    }

    #[test]
    fn commit_tree_args_disable_signing() {
        assert_eq!(
            strings(commit_tree_args(Path::new("/s.git"), "abc", "turn 1")),
            [
                "-c",
                "commit.gpgsign=false",
                "--git-dir",
                "/s.git",
                "commit-tree",
                "abc",
                "-m",
                "turn 1"
            ]
        );
    }

    #[test]
    fn git_dir_argv_builders() {
        let side = Path::new("/s.git");
        assert_eq!(
            strings(update_ref_args(side, "refs/x", "c1")),
            ["--git-dir", "/s.git", "update-ref", "refs/x", "c1"]
        );
        assert_eq!(
            strings(list_refs_args(side)),
            [
                "--git-dir",
                "/s.git",
                "for-each-ref",
                "--format=%(refname)",
                "refs/ralph/chat/"
            ]
        );
        assert_eq!(
            strings(delete_refs_args(side)),
            ["--git-dir", "/s.git", "update-ref", "--stdin"]
        );
        assert_eq!(
            strings(gc_args(side)),
            ["--git-dir", "/s.git", "gc", "--auto", "--prune=1.hour.ago"]
        );
        assert_eq!(strings(init_args(side)), ["init", "--bare", "-q", "/s.git"]);
    }

    #[test]
    fn worker_names_are_nested_under_workers() {
        assert_eq!(worker_owner("GUZ-1"), "workers/GUZ-1");
        assert_eq!(worker_ref_prefix("GUZ-1"), "refs/ralph/workers/GUZ-1/");
        assert_eq!(worker_ref("GUZ-1", 4), "refs/ralph/workers/GUZ-1/turn-4");
        assert_ne!(worker_owner("chat"), CHAT_OWNER);
        assert_eq!(
            index_path(Path::new("/s.git"), &worker_owner("A")),
            Path::new("/s.git/index/workers/A")
        );
    }

    #[test]
    fn index_locks_sit_next_to_the_owner_index() {
        let owner = worker_owner("vit-27989-port");
        assert_eq!(
            index_lock_path(Path::new("/s.git"), &owner),
            Path::new("/s.git/index/workers/vit-27989-port.lock")
        );
        assert_eq!(
            snapshot_lock_path(Path::new("/s.git"), &owner),
            Path::new("/s.git/index/workers/vit-27989-port.ralph-lock")
        );
        assert_eq!(
            snapshot_lock_path(Path::new("/s.git"), CHAT_OWNER),
            Path::new("/s.git/index/chat.ralph-lock")
        );
    }

    #[test]
    fn snapshot_lock_wait_is_bounded() {
        assert!(!snapshot_lock_expired(Duration::ZERO));
        assert!(!snapshot_lock_expired(
            SNAPSHOT_LOCK_WAIT - SNAPSHOT_LOCK_POLL
        ));
        assert!(snapshot_lock_expired(SNAPSHOT_LOCK_WAIT));
        assert!(snapshot_lock_expired(SNAPSHOT_LOCK_WAIT * 2));
    }

    #[test]
    fn parse_worker_turns_reads_only_that_worker() {
        let list = "refs/ralph/workers/A/turn-3\nrefs/ralph/workers/A/turn-0\nrefs/ralph/workers/A/turn-3\nrefs/ralph/workers/A/turn-x\nrefs/ralph/workers/AB/turn-9\nrefs/ralph/chat/turn-5/end\n";
        assert_eq!(parse_worker_turns("A", list), [0, 3]);
        assert!(parse_worker_turns("A", "").is_empty());
    }

    #[test]
    fn next_worker_turn_starts_at_zero() {
        assert_eq!(next_worker_turn(&[]), 0);
        assert_eq!(next_worker_turn(&[0, 1, 4]), 5);
    }

    #[test]
    fn worker_refs_to_prune_drops_the_oldest() {
        assert_eq!(
            worker_refs_to_prune("A", &[4, 0, 2, 1], 2),
            ["refs/ralph/workers/A/turn-1", "refs/ralph/workers/A/turn-2"]
        );
        assert!(worker_refs_to_prune("A", &[0, 1], 2).is_empty());
        assert!(worker_refs_to_prune("A", &[], 20).is_empty());
    }

    #[test]
    fn worker_refs_names_every_turn() {
        assert_eq!(
            worker_refs("A", &[0, 2]),
            ["refs/ralph/workers/A/turn-0", "refs/ralph/workers/A/turn-2"]
        );
    }

    #[test]
    fn list_prefix_args_lists_under_the_prefix() {
        assert_eq!(
            strings(list_prefix_args(
                Path::new("/s.git"),
                "refs/ralph/workers/A/"
            )),
            [
                "--git-dir",
                "/s.git",
                "for-each-ref",
                "--format=%(refname)",
                "refs/ralph/workers/A/"
            ]
        );
    }

    #[test]
    fn index_steps_read_head_before_adding_everything() {
        assert_eq!(index_steps(true), [IndexStep::ReadHead, IndexStep::AddAll]);
        assert_eq!(
            IndexStep::ReadHead.args(&["x".to_string()]),
            ["read-tree", "-m", "-i", "HEAD"]
        );
        assert_eq!(IndexStep::AddAll.args(&[]), ["add", "-A", "--", "."]);
    }

    #[test]
    fn add_all_args_append_the_excludes_after_the_dot() {
        let excludes = vec![
            ":(exclude,literal,top)store".to_string(),
            ":(exclude,literal,top)a/b".to_string(),
        ];
        assert_eq!(
            IndexStep::AddAll.args(&excludes),
            [
                "add",
                "-A",
                "--",
                ".",
                ":(exclude,literal,top)store",
                ":(exclude,literal,top)a/b"
            ]
        );
    }

    fn excludes_for(repo: &str, store: &str) -> Vec<String> {
        let store = Path::new(store);
        let side = side_dir(store, "slug");
        snapshot_excludes(Path::new(repo), store, &side, &side)
    }

    #[test]
    fn excludes_nothing_when_store_and_side_are_outside_the_repo() {
        assert!(excludes_for("/r", "/elsewhere/store").is_empty());
    }

    #[test]
    fn excludes_the_store_folder_when_it_is_inside_the_repo() {
        assert_eq!(
            excludes_for("/r", "/r/.ralph"),
            [":(exclude,literal,top).ralph"]
        );
    }

    #[test]
    fn excludes_a_nested_store_by_its_repo_relative_path() {
        assert_eq!(
            excludes_for("/r", "/r/a/b/store"),
            [":(exclude,literal,top)a/b/store"]
        );
    }

    #[test]
    fn excludes_only_the_side_dir_when_the_store_is_the_repo_root() {
        assert_eq!(
            excludes_for("/r", "/r"),
            [":(exclude,literal,top)snapshots/slug.git"]
        );
    }

    #[test]
    fn a_prefix_lookalike_is_not_inside_the_repo() {
        assert!(excludes_for("/repo", "/repo-x/store").is_empty());
    }

    #[test]
    fn trailing_slashes_do_not_change_the_result() {
        assert_eq!(
            excludes_for("/r/", "/r/.ralph/"),
            [":(exclude,literal,top).ralph"]
        );
    }

    #[test]
    fn excludes_the_side_dir_when_only_it_is_inside_the_repo() {
        let side = Path::new("/r/side/slug.git");
        assert_eq!(
            snapshot_excludes(Path::new("/r"), Path::new("/elsewhere"), side, side),
            [":(exclude,literal,top)side/slug.git"]
        );
    }

    fn thread_excludes(repo: &str, store: &str, side: &str, main_side: &str) -> Vec<String> {
        snapshot_excludes(
            Path::new(repo),
            Path::new(store),
            Path::new(side),
            Path::new(main_side),
        )
    }

    #[test]
    fn a_thread_under_a_repo_root_store_also_excludes_the_main_side_dir() {
        assert_eq!(
            thread_excludes(
                "/r",
                "/r",
                "/r/threads/t/snapshots/s.git",
                "/r/snapshots/s.git"
            ),
            [
                ":(exclude,literal,top)threads/t/snapshots/s.git",
                ":(exclude,literal,top)snapshots/s.git",
            ]
        );
    }

    #[test]
    fn an_equal_main_side_dir_is_listed_once() {
        assert_eq!(
            thread_excludes("/r", "/r", "/r/snapshots/s.git", "/r/snapshots/s.git"),
            [":(exclude,literal,top)snapshots/s.git"]
        );
    }

    #[test]
    fn a_main_side_dir_under_the_store_exclude_is_not_listed() {
        assert_eq!(
            thread_excludes(
                "/r",
                "/r/.ralph",
                "/r/.ralph/threads/t/s.git",
                "/r/.ralph/s.git"
            ),
            [":(exclude,literal,top).ralph"]
        );
    }

    #[test]
    fn a_main_side_dir_outside_the_repo_is_not_listed() {
        assert_eq!(
            thread_excludes("/r", "/r", "/r/threads/t/s.git", "/elsewhere/s.git"),
            [":(exclude,literal,top)threads/t/s.git"]
        );
    }

    #[test]
    fn the_repo_root_is_never_excluded_as_a_main_side_dir() {
        assert!(thread_excludes("/r", "/r", "/elsewhere/s.git", "/r").is_empty());
    }

    #[test]
    fn a_side_dir_under_the_store_is_not_listed_twice() {
        assert_eq!(excludes_for("/r", "/r/s").len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_path_inside_the_repo_has_no_pathspec() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new("/r").join(std::ffi::OsStr::from_bytes(b"s\xff"));
        assert!(inside_without_pathspec(Path::new("/r"), &odd));
        assert!(!inside_without_pathspec(Path::new("/r"), Path::new("/r/s")));
    }

    #[test]
    fn the_repo_root_store_message_words_the_folders_by_store_kind() {
        let store = Path::new("/r");
        assert_eq!(
            repo_root_store_message(store, false),
            "the ralph store /r is the repo root; snapshots skip only its snapshots folder"
        );
        assert_eq!(
            repo_root_store_message(store, true),
            "the ralph store /r is the repo root; snapshots skip only its snapshots folders"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_not_excludable_message_names_the_path_that_failed() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new("/r").join(std::ffi::OsStr::from_bytes(b"s\xff"));
        let repo = Path::new("/r");
        let ok_store = Path::new("/r/s");
        let ok_side = Path::new("/r/s/snapshots/x.git");
        let on_store = not_excludable_message(repo, &odd, ok_side).unwrap();
        assert!(on_store.contains("ralph store"), "{on_store}");
        assert!(on_store.contains(&odd.display().to_string()), "{on_store}");
        let on_side = not_excludable_message(repo, ok_store, &odd).unwrap();
        assert!(on_side.contains("snapshot repo folder"), "{on_side}");
        assert!(on_side.contains(&odd.display().to_string()), "{on_side}");
        assert!(!on_side.contains("/r/s,"), "{on_side}");
    }

    #[test]
    fn the_not_excludable_message_is_absent_when_both_paths_have_pathspecs() {
        let repo = Path::new("/r");
        assert!(not_excludable_message(repo, Path::new("/r/s"), Path::new("/r/s/x.git")).is_none());
        assert!(not_excludable_message(repo, Path::new("/o"), Path::new("/o/x.git")).is_none());
    }

    #[test]
    fn paths_outside_the_repo_or_the_repo_itself_are_not_missing_a_pathspec() {
        assert!(!inside_without_pathspec(Path::new("/r"), Path::new("/o/s")));
        assert!(!inside_without_pathspec(Path::new("/r"), Path::new("/r")));
    }

    #[test]
    fn normalizing_drops_current_dir_parts() {
        assert_eq!(normalize_lexically(Path::new("/a/./b")), Path::new("/a/b"));
    }

    #[test]
    fn normalizing_resolves_parent_parts_against_the_part_before() {
        assert_eq!(normalize_lexically(Path::new("/a/../b")), Path::new("/b"));
        assert_eq!(
            normalize_lexically(Path::new("/a/b/../../c/d")),
            Path::new("/c/d")
        );
    }

    #[test]
    fn normalizing_stops_parent_parts_at_the_root() {
        assert_eq!(normalize_lexically(Path::new("/../../a")), Path::new("/a"));
        assert_eq!(normalize_lexically(Path::new("/..")), Path::new("/"));
    }

    #[test]
    fn normalizing_keeps_leading_parents_of_a_relative_path() {
        assert_eq!(normalize_lexically(Path::new("../a")), Path::new("../a"));
        assert_eq!(
            normalize_lexically(Path::new("a/../../b")),
            Path::new("../b")
        );
        assert_eq!(normalize_lexically(Path::new("a/..")), Path::new(""));
    }

    #[test]
    fn a_relative_store_needs_a_working_directory_for_its_base() {
        assert_eq!(exclude_base(Path::new(".ralph"), None), None);
        assert_eq!(
            exclude_base(Path::new(".ralph"), Some("/w".into())),
            Some(PathBuf::from("/w"))
        );
    }

    #[test]
    fn an_absolute_store_needs_no_working_directory() {
        assert_eq!(exclude_base(Path::new("/s"), None), Some(PathBuf::new()));
        assert_eq!(
            exclude_base(Path::new("/s"), Some("/w".into())),
            Some(PathBuf::from("/w"))
        );
    }

    #[test]
    fn appending_applies_parent_parts_only_to_the_tail() {
        assert_eq!(
            append_lexically(Path::new("/real/sub"), Path::new("../.ralph")),
            Path::new("/real/.ralph")
        );
        assert_eq!(
            append_lexically(Path::new("/real"), Path::new("a/./b/../c")),
            Path::new("/real/a/c")
        );
    }

    #[test]
    fn appending_an_empty_tail_keeps_the_resolved_path() {
        assert_eq!(
            append_lexically(Path::new("/real"), Path::new("")),
            Path::new("/real")
        );
    }

    #[test]
    fn normalizing_a_clean_path_changes_nothing() {
        assert_eq!(normalize_lexically(Path::new("/a/b")), Path::new("/a/b"));
    }

    #[test]
    fn index_steps_reset_the_index_before_adding_everything_without_head() {
        assert_eq!(
            index_steps(false),
            [IndexStep::ReadEmpty, IndexStep::AddAll]
        );
        assert_eq!(
            IndexStep::ReadEmpty.args(&["x".to_string()]),
            ["read-tree", "--empty"]
        );
    }
}
