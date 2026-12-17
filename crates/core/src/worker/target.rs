use super::worktree::{BRANCH_PREFIX, WORKTREE_PREFIX};
use super::{Command, HarnessId};
use std::path::{Component, Path, PathBuf};

const BARE_LINE: &str = "bare";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub bare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetRequest<T> {
    Auto { repo: Option<T> },
    InPlace { dir: Option<T> },
    Lane { repo: Option<T>, lane: T },
}

impl<T> Default for TargetRequest<T> {
    fn default() -> Self {
        Self::Auto { repo: None }
    }
}

impl<T> TargetRequest<T> {
    pub fn from_paths(repo: Option<T>, lane: Option<T>) -> Self {
        match lane {
            Some(lane) => Self::Lane { repo, lane },
            None => Self::Auto { repo },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetFacts {
    pub cwd: PathBuf,
    pub requested_dir: Option<PathBuf>,
    pub cwd_repo_top: Option<PathBuf>,
    pub repo_top: Option<PathBuf>,
    pub entries: Vec<WorktreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnTarget {
    InPlace {
        dir: PathBuf,
    },
    Cwd {
        repo: PathBuf,
    },
    Repo {
        repo: PathBuf,
    },
    Lane {
        repo: PathBuf,
        worktree: PathBuf,
        branch: Option<String>,
    },
}

impl Command {
    pub fn spawn_target(&self) -> TargetRequest<&str> {
        match self {
            Command::Spawn { target, .. } => match target {
                TargetRequest::InPlace { dir } => TargetRequest::InPlace {
                    dir: dir.as_deref(),
                },
                TargetRequest::Auto { repo } => TargetRequest::Auto {
                    repo: repo.as_deref(),
                },
                TargetRequest::Lane { repo, lane } => TargetRequest::Lane {
                    repo: repo.as_deref(),
                    lane,
                },
            },
            _ => TargetRequest::default(),
        }
    }
}

impl SpawnTarget {
    pub fn repo(&self) -> Option<&Path> {
        match self {
            SpawnTarget::Cwd { repo }
            | SpawnTarget::Repo { repo }
            | SpawnTarget::Lane { repo, .. } => Some(repo),
            SpawnTarget::InPlace { .. } => None,
        }
    }

    pub fn lane(&self) -> Option<(&Path, Option<&str>)> {
        match self {
            SpawnTarget::Lane {
                worktree, branch, ..
            } => Some((worktree, branch.as_deref())),
            SpawnTarget::Cwd { .. } | SpawnTarget::Repo { .. } | SpawnTarget::InPlace { .. } => {
                None
            }
        }
    }
}

pub fn parse_worktree_entries(porcelain: &str) -> Vec<WorktreeEntry> {
    porcelain
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines();
            let path = lines.next()?.strip_prefix(WORKTREE_PREFIX)?;
            let rest: Vec<&str> = lines.collect();
            Some(WorktreeEntry {
                path: PathBuf::from(path),
                branch: rest
                    .iter()
                    .find_map(|line| line.strip_prefix(BRANCH_PREFIX))
                    .map(String::from),
                bare: rest.contains(&BARE_LINE),
            })
        })
        .collect()
}

pub fn resolve_target(
    request: &TargetRequest<&str>,
    facts: &TargetFacts,
) -> Result<SpawnTarget, String> {
    let (repo, lane) = match *request {
        TargetRequest::InPlace { dir } => {
            return match non_blank("repo", dir)? {
                None => Ok(SpawnTarget::InPlace {
                    dir: facts.cwd.clone(),
                }),
                Some(name) => in_place_target(name, facts),
            };
        }
        TargetRequest::Auto { repo } => (repo, None),
        TargetRequest::Lane { repo, lane } => (repo, Some(lane)),
    };
    match (non_blank("repo", repo)?, non_blank("lane", lane)?) {
        (None, None) => Ok(match &facts.cwd_repo_top {
            Some(repo) => SpawnTarget::Cwd { repo: repo.clone() },
            None => SpawnTarget::InPlace {
                dir: facts.cwd.clone(),
            },
        }),
        (Some(repo), None) if facts.repo_top.is_none() => in_place_target(repo, facts),
        (Some(repo), None) => Ok(SpawnTarget::Repo {
            repo: repo_top(repo, facts)?,
        }),
        (Some(repo), Some(lane)) => lane_target(repo_top(repo, facts)?, lane, facts),
        (None, Some(lane)) => lane_without_repo(lane, facts),
    }
}

fn in_place_target(name: &str, facts: &TargetFacts) -> Result<SpawnTarget, String> {
    inside_cwd(Path::new(name), facts)?;
    let dir = facts
        .requested_dir
        .as_deref()
        .ok_or_else(|| format!("Missing directory {name}."))?;
    Ok(SpawnTarget::InPlace {
        dir: inside_cwd(dir, facts)?,
    })
}

pub fn check_target(
    target: &SpawnTarget,
    harness: HarnessId,
    scheduled: bool,
) -> Result<(), String> {
    if let SpawnTarget::InPlace { .. } = target {
        if scheduled {
            return Err("Scheduled workers require a Git worktree.".into());
        }
        if matches!(harness, HarnessId::Cursor | HarnessId::Opencode) {
            return Err(format!(
                "{} requires a Git worktree. Use claude, codex or agy to run in place.",
                harness.as_str()
            ));
        }
    }
    Ok(())
}

fn lane_without_repo(lane: &str, facts: &TargetFacts) -> Result<SpawnTarget, String> {
    let by_path = Path::new(lane).is_absolute();
    if let Some(cwd_repo) = facts.cwd_repo_top.as_deref() {
        let cwd_owns_entries = facts.entries.iter().any(|entry| entry.path == cwd_repo);
        if !by_path || cwd_owns_entries || facts.repo_top.is_none() {
            return lane_target(cwd_repo.to_path_buf(), lane, facts);
        }
    }
    match (by_path, facts.repo_top.as_deref()) {
        (true, Some(top)) => lane_target(inside_cwd(top, facts)?, lane, facts),
        _ => Err(format!(
            "lane {lane} needs repo=<path> unless it is the absolute path of a worktree."
        )),
    }
}

fn non_blank<'a>(name: &str, value: Option<&'a str>) -> Result<Option<&'a str>, String> {
    match value.map(str::trim) {
        Some("") => Err(format!("{name} must not be empty.")),
        other => Ok(other),
    }
}

fn inside_cwd(path: &Path, facts: &TargetFacts) -> Result<PathBuf, String> {
    let absolute = facts.cwd.join(path);
    if absolute.starts_with(&facts.cwd)
        && !absolute
            .components()
            .any(|part| part == Component::ParentDir)
    {
        Ok(absolute)
    } else {
        Err(format!(
            "{} is outside the chat cwd {}.",
            path.display(),
            facts.cwd.display()
        ))
    }
}

fn repo_top(repo: &str, facts: &TargetFacts) -> Result<PathBuf, String> {
    let requested = inside_cwd(Path::new(repo), facts)?;
    let top = facts
        .repo_top
        .as_deref()
        .ok_or_else(|| format!("{} is not a git work tree.", requested.display()))?;
    inside_cwd(top, facts)
}

fn lane_target(repo: PathBuf, lane: &str, facts: &TargetFacts) -> Result<SpawnTarget, String> {
    let by_path = Path::new(lane).is_absolute();
    let found = facts.entries.iter().find(|entry| {
        if by_path {
            entry.path == Path::new(lane)
        } else {
            entry.branch.as_deref() == Some(lane)
        }
    });
    match found {
        Some(entry) if entry.bare => Err(format!(
            "{} is a bare repository, not a lane.",
            entry.path.display()
        )),
        Some(entry) => Ok(SpawnTarget::Lane {
            repo,
            worktree: entry.path.clone(),
            branch: entry.branch.clone(),
        }),
        None => Err(format!(
            "No lane {lane} in {}. Known lanes: {}.",
            repo.display(),
            known_lanes(&facts.entries)
        )),
    }
}

fn known_lanes(entries: &[WorktreeEntry]) -> String {
    entries
        .iter()
        .filter(|entry| !entry.bare)
        .map(|entry| match &entry.branch {
            Some(branch) => format!("{} ({branch})", entry.path.display()),
            None => entry.path.display().to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORCELAIN: &str = "worktree /p/r\nHEAD abc\nbranch refs/heads/main\n\nworktree /p/r/.worktrees/feat\nHEAD def\nbranch refs/heads/feat\n\nworktree /p/bare\nbare\n\nworktree /p/r/.worktrees/det\nHEAD 123\ndetached\n";

    fn entry(path: &str, branch: Option<&str>, bare: bool) -> WorktreeEntry {
        WorktreeEntry {
            path: PathBuf::from(path),
            branch: branch.map(String::from),
            bare,
        }
    }

    fn facts(cwd: &str, repo_top: Option<&str>) -> TargetFacts {
        TargetFacts {
            cwd: PathBuf::from(cwd),
            requested_dir: None,
            cwd_repo_top: Some(PathBuf::from(cwd)),
            repo_top: repo_top.map(PathBuf::from),
            entries: parse_worktree_entries(PORCELAIN),
        }
    }

    fn request<'a>(repo: Option<&'a str>, lane: Option<&'a str>) -> TargetRequest<&'a str> {
        TargetRequest::from_paths(repo, lane)
    }

    #[test]
    fn parses_multi_entry_porcelain() {
        assert_eq!(
            parse_worktree_entries(PORCELAIN),
            vec![
                entry("/p/r", Some("main"), false),
                entry("/p/r/.worktrees/feat", Some("feat"), false),
                entry("/p/bare", None, true),
                entry("/p/r/.worktrees/det", None, false),
            ]
        );
    }

    #[test]
    fn no_params_targets_cwd() {
        assert_eq!(
            resolve_target(&request(None, None), &facts("/p/r", None)),
            Ok(SpawnTarget::Cwd {
                repo: PathBuf::from("/p/r")
            })
        );
    }

    #[test]
    fn a_plain_chat_starts_here() {
        let mut f = facts("/p/plain", None);
        f.cwd_repo_top = None;
        assert_eq!(
            resolve_target(&TargetRequest::default(), &f),
            Ok(SpawnTarget::InPlace { dir: f.cwd.clone() })
        );
    }

    #[test]
    fn repo_only_targets_repo() {
        assert_eq!(
            resolve_target(&request(Some("/p/r"), None), &facts("/p", Some("/p/r"))),
            Ok(SpawnTarget::Repo {
                repo: PathBuf::from("/p/r")
            })
        );
    }

    #[test]
    fn relative_repo_resolves_against_cwd() {
        assert_eq!(
            resolve_target(&request(Some("r"), None), &facts("/p", Some("/p/r"))),
            Ok(SpawnTarget::Repo {
                repo: PathBuf::from("/p/r")
            })
        );
    }

    #[test]
    fn repo_outside_cwd_is_refused() {
        let error =
            resolve_target(&request(Some("/q/r"), None), &facts("/p", Some("/q/r"))).unwrap_err();
        assert!(error.contains("/q/r"), "{error}");
    }

    #[test]
    fn a_worker_starts_in_the_selected_plain_child() {
        let mut f = facts("/p", None);
        f.requested_dir = Some("/p/x".into());
        assert_eq!(
            resolve_target(&request(Some("x"), None), &f),
            Ok(SpawnTarget::InPlace { dir: "/p/x".into() })
        );
        assert!(resolve_target(&request(Some("x"), Some("lane")), &f).is_err());
    }

    #[test]
    fn both_in_place_routes_refuse_schedules_before_preflight() {
        for dir in ["/p", "/p/child"] {
            let target = SpawnTarget::InPlace { dir: dir.into() };
            for harness in HarnessId::ALL {
                assert!(check_target(&target, harness, true).is_err());
            }
        }
    }

    #[test]
    fn cursor_and_opencode_refuse_before_config() {
        let target = SpawnTarget::InPlace { dir: "/p".into() };
        for harness in HarnessId::ALL {
            assert_eq!(
                check_target(&target, harness, false).is_err(),
                matches!(harness, HarnessId::Cursor | HarnessId::Opencode)
            );
        }
    }

    #[test]
    fn lane_by_branch_keeps_its_branch() {
        assert_eq!(
            resolve_target(
                &request(Some("/p/r"), Some("feat")),
                &facts("/p", Some("/p/r"))
            ),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/r/.worktrees/feat"),
                branch: Some("feat".into()),
            })
        );
    }

    #[test]
    fn lane_by_absolute_path_without_repo() {
        assert_eq!(
            resolve_target(
                &request(None, Some("/p/r/.worktrees/feat")),
                &facts("/p", Some("/p/r"))
            ),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/r/.worktrees/feat"),
                branch: Some("feat".into()),
            })
        );
    }

    #[test]
    fn lane_name_without_repo_needs_repo() {
        let mut facts = facts("/p", Some("/p/r"));
        facts.cwd_repo_top = None;
        let error = resolve_target(&request(None, Some("feat")), &facts).unwrap_err();
        assert!(error.contains("repo"), "{error}");
    }

    #[test]
    fn lane_by_branch_uses_cwd_repo_when_repo_omitted() {
        assert_eq!(
            resolve_target(&request(None, Some("feat")), &facts("/p/r", None)),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/r/.worktrees/feat"),
                branch: Some("feat".into()),
            })
        );
    }

    #[test]
    fn lane_by_absolute_path_in_external_worktree_dir_uses_cwd_repo() {
        let mut facts = facts("/p/r", Some("/p/wt/feat"));
        facts.entries = parse_worktree_entries(
            "worktree /p/r\nHEAD abc\nbranch refs/heads/main\n\nworktree /p/wt/feat\nHEAD def\nbranch refs/heads/feat\n",
        );
        assert_eq!(
            resolve_target(&request(None, Some("/p/wt/feat")), &facts),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/wt/feat"),
                branch: Some("feat".into()),
            })
        );
    }

    #[test]
    fn lane_by_absolute_path_in_cwd_repo_records_cwd_repo() {
        assert_eq!(
            resolve_target(
                &request(None, Some("/p/r/.worktrees/feat")),
                &facts("/p/r", Some("/p/r/.worktrees/feat"))
            ),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/r/.worktrees/feat"),
                branch: Some("feat".into()),
            })
        );
    }

    #[test]
    fn lane_by_absolute_path_in_unrelated_repo_outside_cwd_is_refused() {
        let mut facts = facts("/p/r", Some("/other/r/.worktrees/x"));
        facts.entries = parse_worktree_entries(
            "worktree /other/r\nHEAD abc\nbranch refs/heads/main\n\nworktree /other/r/.worktrees/x\nHEAD def\nbranch refs/heads/x\n",
        );
        let error =
            resolve_target(&request(None, Some("/other/r/.worktrees/x")), &facts).unwrap_err();
        assert!(error.contains("outside the chat cwd"), "{error}");
    }

    #[test]
    fn unknown_lane_lists_known_lanes() {
        let error = resolve_target(
            &request(Some("/p/r"), Some("nope")),
            &facts("/p", Some("/p/r")),
        )
        .unwrap_err();
        assert!(error.contains("nope"), "{error}");
        assert!(error.contains("/p/r/.worktrees/feat"), "{error}");
        assert!(error.contains("feat"), "{error}");
        assert!(!error.contains("/p/bare"), "{error}");
    }

    #[test]
    fn bare_entry_is_never_a_lane() {
        let error = resolve_target(
            &request(Some("/p/r"), Some("/p/bare")),
            &facts("/p", Some("/p/r")),
        )
        .unwrap_err();
        assert!(error.contains("/p/bare"), "{error}");
    }

    #[test]
    fn branchless_entry_is_reachable_by_path() {
        assert_eq!(
            resolve_target(
                &request(Some("/p/r"), Some("/p/r/.worktrees/det")),
                &facts("/p", Some("/p/r"))
            ),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/r"),
                worktree: PathBuf::from("/p/r/.worktrees/det"),
                branch: None,
            })
        );
    }

    #[test]
    fn empty_strings_are_refused() {
        let facts = facts("/p", Some("/p/r"));
        assert!(resolve_target(&request(Some(" "), None), &facts).is_err());
        assert!(resolve_target(&request(Some("/p/r"), Some("")), &facts).is_err());
    }

    #[test]
    fn branches_layout_resolves_lanes() {
        let mut facts = facts("/p", Some("/p/vntana-model-ops"));
        facts.entries = parse_worktree_entries(
            "worktree /p/vntana-model-ops/branches/main\nHEAD a\nbranch refs/heads/main\n\nworktree /p/vntana-model-ops/branches/feat-x\nHEAD b\nbranch refs/heads/feat-x\n",
        );
        assert_eq!(
            resolve_target(&request(Some("vntana-model-ops"), Some("feat-x")), &facts),
            Ok(SpawnTarget::Lane {
                repo: PathBuf::from("/p/vntana-model-ops"),
                worktree: PathBuf::from("/p/vntana-model-ops/branches/feat-x"),
                branch: Some("feat-x".into()),
            })
        );
    }

    #[test]
    fn only_a_lane_target_has_a_lane() {
        let cwd = SpawnTarget::Cwd {
            repo: PathBuf::from("/p/a/vntana-model-ops"),
        };
        let repo = SpawnTarget::Repo {
            repo: PathBuf::from("/p/a/vntana-model-ops"),
        };
        let lane = SpawnTarget::Lane {
            repo: PathBuf::from("/p/a/vntana-model-ops"),
            worktree: PathBuf::from("/p/a/vntana-model-ops/.worktrees/x"),
            branch: None,
        };
        assert_eq!(lane.repo(), Some(Path::new("/p/a/vntana-model-ops")));
        assert_eq!(
            lane.lane(),
            Some((Path::new("/p/a/vntana-model-ops/.worktrees/x"), None))
        );
        assert_eq!(cwd.lane(), None);
        assert_eq!(repo.lane(), None);
    }

    #[test]
    fn a_spawn_command_exposes_its_target_request() {
        let spawn = Command::Spawn {
            id: "A".into(),
            task: "t".into(),
            harness: super::super::HarnessId::Claude,
            model: None,
            ticket: None,
            phase: None,
            target: TargetRequest::Lane {
                repo: Some("r".into()),
                lane: "l".into(),
            },
        };
        assert_eq!(
            spawn.spawn_target(),
            TargetRequest::Lane {
                repo: Some("r"),
                lane: "l"
            }
        );
        let close = Command::Close {
            id: "A".into(),
            abandon: false,
        };
        assert_eq!(close.spawn_target(), TargetRequest::default());
    }

    #[test]
    fn only_a_lane_request_can_select_an_existing_worktree() {
        for (extra, expected) in [
            (serde_json::json!({}), TargetRequest::Auto { repo: None }),
            (
                serde_json::json!({"repo":"r"}),
                TargetRequest::Auto { repo: Some("r") },
            ),
            (
                serde_json::json!({"lane":"w"}),
                TargetRequest::Lane {
                    repo: None,
                    lane: "w",
                },
            ),
            (
                serde_json::json!({"repo":"r","lane":"w"}),
                TargetRequest::Lane {
                    repo: Some("r"),
                    lane: "w",
                },
            ),
        ] {
            let mut args = serde_json::json!({"id":"A","task":"read"});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let command = super::super::parse_command("spawn_worker", &args)
                .unwrap()
                .unwrap();
            assert_eq!(command.spawn_target(), expected);
        }
    }
}
