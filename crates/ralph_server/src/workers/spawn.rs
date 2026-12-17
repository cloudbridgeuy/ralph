use super::{
    check, clear_marker, exclude, git_value, guard, locate_worktree, resolve_base_branch,
    resolve_spawn_target, run, Workers,
};
use crate::config::AppConfig;
use crate::cursor_owner::{now_secs, write_file};
use crate::git_probe::branch_exists;
use crate::opencode_worker::{drop_orphan_owner, owner_record_step};
use crate::outcome_log;
use crate::subprocess::kill_process_group;
use crate::tool_path::tool_command;
use crate::warn::warn_if_err;
use crate::worker_changes::WorkerChanges;
use ralph_core::snapshot::{snapshots_enabled, WorkerSite};
use ralph_core::worker::{
    branch_name, close_clear_paths, encode_spawn_record, exclude_lines, fetch_env,
    fetch_origin_args, fetch_ssh_command, fetch_timeout_text, opencode_config, parse_display_model,
    resolve_claude_model, resolve_codex_warning, resolve_cursor_model, resolve_opencode_model,
    resolve_scheduled_base, resolve_ticket, rollback_plan, rollback_report, scheduled_support,
    set_origin_head_args, set_origin_head_timeout_text, spawn_base_sha, spawn_event, spawn_handoff,
    spawn_handoff_timeout, spawn_record_path, with_start_warning, worker_config_path,
    worker_mcp_args, worktree_add_args, wt_switch_args, ConfigSkippedWarning, Handoff,
    HandoffFiles, HarnessId, OpencodeModel, OpencodeSpawn, OriginRef, ResolvedScheduledBase,
    Rollback, ScheduledBaseError, SpawnFacts, SpawnFootprint, SpawnRecord, SpawnRequest,
    SpawnTarget, TargetRequest, Ticket, TicketKeys, WorkPhase, WorkerBaseSetting, WorkerId,
    WorkerMarkers, WorktreeBase, WorktreeDir, WorktreeVia, AGY_AGENT, ATTACHMENTS_DIR,
    CLAUDE_COMMAND, CODEX_COMMAND, CURSOR_AGENT, FETCH_GRACE_SECS, FETCH_TIMEOUT_SECS,
    HANDOFF_POLL, INBOX_DIR, OPENCODE_CONFIG_FILE,
};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const FETCH_POLL: Duration = Duration::from_millis(100);

impl Workers {
    pub fn spawn(&self, args: &SpawnArgs) -> io::Result<String> {
        let started = self.start(args);
        self.mark_sent(args.id, started)
    }

    fn refuse_running(&self, id: &str) -> io::Result<()> {
        match self.headless_files(id) {
            Some(_) => Err(io::Error::other(format!("worker {id} is already running"))),
            None => Ok(()),
        }
    }

    fn start(&self, args: &SpawnArgs) -> io::Result<String> {
        let SpawnArgs {
            id,
            task,
            harness,
            model,
            ticket,
            scheduled,
            phase,
            target: request,
        } = *args;
        if scheduled {
            scheduled_support(harness).map_err(io::Error::other)?;
        }
        let target = resolve_spawn_target(&request)?;
        let repo = target.repo().to_path_buf();
        let worker = WorkerId::parse(id).map_err(io::Error::other)?;
        owner_record_step(&self.store_dir, &worker)?;
        self.refuse_busy_headless(id, false)?;
        self.refuse_running(id)?;
        let config = AppConfig::load().map_err(|e| e.to_string());
        let agy_model = if harness == HarnessId::Agy {
            let agy = &config
                .as_ref()
                .map_err(|error| io::Error::other(error.to_string()))?
                .agy;
            if let Some(error) = agy.selection_errors().into_iter().next() {
                return Err(io::Error::other(error));
            }
            model.or(agy.model.as_deref()).map(str::to_string)
        } else {
            None
        };
        self.preflight(id, harness)?;
        let (worktree, worktree_dir) = match target.lane() {
            Some((lane, _)) => (
                lane.to_path_buf(),
                WorktreeDir {
                    path: repo.clone(),
                    warning: None,
                },
            ),
            None => locate_worktree(&repo, id, self.worktree_dir.as_deref(), config.as_ref())?,
        };
        exclude(&repo, &exclude_lines(harness, &repo, &worktree_dir.path))?;
        let branch = target
            .lane()
            .and_then(|(_, branch)| branch)
            .map_or_else(|| branch_name(id), str::to_string);
        let created_worktree = !worktree.join(".git").exists();
        let created_branch = target.lane().is_none() && !branch_exists(&repo, &branch)?;
        let (via, base_warning) = ensure_worktree(&repo, &worktree, &branch, scheduled, &config)?;
        let branch_ref = format!("refs/heads/{branch}");
        let tip = git_value(&repo, &["rev-parse", "--verify", "--quiet", &branch_ref])
            .ok()
            .flatten();
        let merge_base = if created_branch {
            None
        } else {
            resolve_base_branch(&repo, &config).ok().and_then(|base| {
                git_value(&repo, &["merge-base", &base.branch, &branch_ref])
                    .ok()
                    .flatten()
            })
        };
        let created_at = spawn_base_sha(created_branch, tip.as_deref(), merge_base.as_deref());
        let site = snapshots_enabled(config.as_ref().ok().map(|config| config.changes.enabled))
            .then(|| self.site(id, &worktree));
        let (model, model_warning) = match harness {
            HarnessId::Agy => (agy_model, None),
            HarnessId::Opencode => {
                let (model, warning) = resolve_opencode_model(
                    model,
                    config
                        .as_ref()
                        .map(|config| config.opencode.model.as_deref())
                        .map_err(String::as_str),
                );
                (Some(model), warning)
            }
            HarnessId::Claude => resolve_claude_model(
                model,
                config
                    .as_ref()
                    .map(|config| config.claude.model.as_deref())
                    .map_err(String::as_str),
            ),
            HarnessId::Cursor => resolve_cursor_model(
                model,
                config
                    .as_ref()
                    .map(|config| config.cursor.model.as_deref())
                    .map_err(String::as_str),
            ),
            HarnessId::Codex => (
                model.map(str::to_string),
                resolve_codex_warning(
                    model,
                    config
                        .as_ref()
                        .map(|config| config.codex.model.as_deref())
                        .map_err(String::as_str),
                ),
            ),
        };
        let version_warning =
            crate::version_drift::spawn_warning(harness, &self.store_dir.join(INBOX_DIR));
        let ticket = resolve_ticket(
            id,
            ticket,
            config
                .as_ref()
                .map(|config| &config.tickets)
                .unwrap_or(&TicketKeys::default()),
        );
        let base_warning =
            format_base_warning(worktree_dir.warning.as_deref(), base_warning.as_ref());
        let warnings = [
            worktree_dir.warning.as_deref(),
            base_warning.as_deref(),
            model_warning.as_deref(),
            version_warning.as_deref(),
        ];
        let launch = Launch {
            id,
            task,
            harness,
            model: model.as_deref(),
            worktree: &worktree,
            scheduled,
            site: site.as_ref(),
            ticket,
            base_sha: created_at.clone(),
            phase,
            started: started_text(id, &worktree, &branch, &via, &warnings),
            target: &target,
        };
        if let Some(changes) = site.as_ref().and_then(WorkerChanges::open) {
            changes.prepare_fresh();
            changes.snapshot_turn_or_warn();
        }
        let launched = if scheduled {
            guard::apply(&repo, &worktree).and_then(|()| self.launch(&launch))
        } else {
            self.launch(&launch)
        };
        if launched.is_ok() {
            outcome_log::record(&self.store_dir, id, |key| {
                spawn_event(&SpawnFacts {
                    key,
                    ticket: launch.ticket.as_ref().map(|ticket| ticket.key.as_str()),
                    tracker: launch.ticket.as_ref().and_then(|ticket| ticket.tracker),
                    harness: launch.harness,
                    model: launch.model,
                    base_sha: launch.base_sha.as_deref(),
                    scheduled: launch.scheduled,
                    phase: launch.phase,
                })
            });
        }
        launched.map_err(|error| {
            warn_if_err(
                self.clear_changes(id, &worktree),
                "Failed to clear worker snapshots",
            );
            warn_if_err(
                clear_marker(&spawn_record_path(&self.store_dir, id)),
                "Failed to clear worker spawn record",
            );
            warn_if_err(
                clear_marker(&worker_config_path(&self.store_dir, id)),
                "Failed to clear worker MCP config",
            );
            let footprint = SpawnFootprint {
                created_worktree,
                created_branch,
                harness_running: self.harness_running(&launch),
                commits_past_base: created_at
                    .as_deref()
                    .and_then(|start| commits_past(&repo, start, &branch)),
            };
            let failures = roll_back(&repo, &launch, &rollback_plan(&footprint));
            io::Error::other(rollback_report(&error.to_string(), &failures))
        })
    }

    fn preflight(&self, id: &str, harness: HarnessId) -> io::Result<()> {
        match harness {
            HarnessId::Agy => require_on_path(AGY_AGENT.command),
            HarnessId::Opencode => self.preflight_opencode(id),
            HarnessId::Cursor => require_on_path(CURSOR_AGENT.command),
            HarnessId::Codex => require_on_path(CODEX_COMMAND),
            HarnessId::Claude => require_on_path(CLAUDE_COMMAND),
        }
    }

    fn launch(&self, launch: &Launch) -> io::Result<String> {
        let Launch {
            id,
            harness,
            model,
            worktree,
            site,
            started,
            ..
        } = launch;
        let inbox = self.store_dir.join(INBOX_DIR);
        let attachments = self.store_dir.join(ATTACHMENTS_DIR);
        fs::create_dir_all(&attachments)?;
        for marker in close_clear_paths(&self.store_dir, id) {
            clear_marker(&marker)?;
        }
        let worker = WorkerId::parse(id).map_err(io::Error::other)?;
        drop_orphan_owner(&self.store_dir, &worker)?;
        self.write_spawn_record(launch)?;
        match harness {
            HarnessId::Agy => {
                let warning =
                    self.spawn_headless(launch, HandoffFiles::agy(&self.store_dir, id))?;
                Ok(with_start_warning(
                    format!("{started} It runs headless inside ralph chat."),
                    warning.as_deref(),
                ))
            }
            HarnessId::Opencode => {
                let model: OpencodeModel = model
                    .ok_or_else(|| io::Error::other("opencode model was not resolved"))?
                    .parse()
                    .map_err(io::Error::other)?;
                let worktree_arg = site.map(|site| site.worktree.as_path());
                let mcp_args = worker_mcp_args(id, &inbox, worktree_arg);
                let config =
                    opencode_config(&model.to_string(), &self.exe, &mcp_args, &attachments);
                fs::write(worktree.join(OPENCODE_CONFIG_FILE), config.to_string())?;
                self.spawn_opencode(launch, &model)?;
                Ok(format!(
                    "{started} It runs headless on the shared opencode server inside ralph chat."
                ))
            }
            HarnessId::Cursor => {
                let warning =
                    self.spawn_headless(launch, HandoffFiles::cursor(&self.store_dir, id))?;
                Ok(with_start_warning(
                    format!("{started} It runs headless inside ralph chat."),
                    warning.as_deref(),
                ))
            }
            HarnessId::Codex => {
                let warning =
                    self.spawn_headless(launch, HandoffFiles::codex(&self.store_dir, id))?;
                Ok(with_start_warning(
                    format!("{started} It runs headless inside ralph chat."),
                    warning.as_deref(),
                ))
            }
            HarnessId::Claude => {
                let files = HandoffFiles::claude(&self.store_dir, id);
                let warning = self.spawn_headless(launch, files)?;
                Ok(with_start_warning(
                    format!("{started} It runs headless inside ralph chat."),
                    warning.as_deref(),
                ))
            }
        }
    }

    fn write_spawn_record(&self, launch: &Launch) -> io::Result<()> {
        let id = launch.id;
        let path = spawn_record_path(&self.store_dir, id);
        let dir = path.parent().unwrap_or(&self.store_dir);
        fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{id}.{}.tmp", std::process::id()));
        let mut record = SpawnRecord::new(
            launch.ticket.clone(),
            launch.base_sha.clone(),
            launch.harness,
            now_secs(),
        )
        .with_target(launch.target);
        record.model = launch.model.and_then(parse_display_model);
        fs::write(&tmp, encode_spawn_record(&record)?)?;
        fs::rename(tmp, path)
    }

    fn harness_running(&self, launch: &Launch) -> bool {
        match launch.harness {
            HarnessId::Agy => HandoffFiles::agy(&self.store_dir, launch.id).owner.exists(),
            HarnessId::Opencode => HandoffFiles::opencode(&self.store_dir, launch.id)
                .owner
                .exists(),
            HarnessId::Cursor => HandoffFiles::cursor(&self.store_dir, launch.id)
                .owner
                .exists(),
            HarnessId::Codex => HandoffFiles::codex(&self.store_dir, launch.id)
                .owner
                .exists(),
            HarnessId::Claude => HandoffFiles::claude(&self.store_dir, launch.id)
                .owner
                .exists(),
        }
    }

    fn spawn_headless(&self, launch: &Launch, files: HandoffFiles) -> io::Result<Option<String>> {
        let id = launch.id;
        let lock = if launch.harness == HarnessId::Agy {
            let lock = crate::acp_worker::recovery::lock(&files.owner)?;
            self.check_agy_locked(&files, id, false)?;
            clear_marker(&files.error)?;
            clear_marker(&files.warning)?;
            clear_marker(&WorkerMarkers::new(&self.store_dir, id).ready)?;
            Some(lock)
        } else {
            for path in files.all() {
                clear_marker(path)?;
            }
            None
        };
        let request = SpawnRequest {
            worktree: launch.worktree.to_path_buf(),
            exe: self.exe.clone(),
            inbox: self.store_dir.join(INBOX_DIR),
            task: launch.task.to_string(),
            at: now_secs(),
            snapshots: launch.site.is_some(),
            model: launch.model.map(str::to_string),
            scheduled: launch.scheduled,
        };
        let text = serde_json::to_string(&request).map_err(io::Error::other)?;
        if launch.harness == HarnessId::Agy {
            crate::cursor_owner::write_file_atomic(&files.spawn, &text)?;
        } else {
            write_file(&files.spawn, &text)?;
        }
        drop(lock);
        let ready = WorkerMarkers::new(&self.store_dir, id).ready;
        self.await_spawn(&files.spawn, &ready, &files.error, launch.harness)?;
        let warning = fs::read_to_string(&files.warning).ok();
        clear_marker(&files.warning)?;
        Ok(warning)
    }

    fn spawn_opencode(&self, launch: &Launch, model: &OpencodeModel) -> io::Result<()> {
        let id = launch.id;
        let files = HandoffFiles::opencode(&self.store_dir, id);
        let preflight = HandoffFiles::opencode_preflight(&self.store_dir, id);
        let healthy = HandoffFiles::opencode_healthy(&self.store_dir, id);
        for path in files.all().into_iter().chain([&*preflight, &*healthy]) {
            clear_marker(path)?;
        }
        let request = OpencodeSpawn {
            worktree: launch.worktree.to_path_buf(),
            inbox: self.store_dir.join(INBOX_DIR),
            model: model.clone(),
            task: launch.task.to_string(),
            at: now_secs(),
            snapshots: launch.site.is_some(),
        };
        write_file(&files.spawn, &request.render())?;
        let ready = WorkerMarkers::new(&self.store_dir, id).ready;
        self.await_spawn(&files.spawn, &ready, &files.error, HarnessId::Opencode)
    }

    fn preflight_opencode(&self, id: &str) -> io::Result<()> {
        let files = HandoffFiles::opencode(&self.store_dir, id);
        let preflight = HandoffFiles::opencode_preflight(&self.store_dir, id);
        let healthy = HandoffFiles::opencode_healthy(&self.store_dir, id);
        for path in [&preflight, &healthy, &files.error] {
            clear_marker(path)?;
        }
        write_file(&preflight, &now_secs().to_string())?;
        self.await_spawn(&preflight, &healthy, &files.error, HarnessId::Opencode)
            .and_then(|()| clear_marker(&healthy))
    }

    fn await_spawn(
        &self,
        spawn: &Path,
        ready: &Path,
        error: &Path,
        harness: HarnessId,
    ) -> io::Result<()> {
        let started = Instant::now();
        let timeout = spawn_handoff_timeout(harness);
        loop {
            let failure = fs::read_to_string(error).ok();
            match spawn_handoff(
                ready.exists(),
                failure.as_deref(),
                started.elapsed(),
                timeout,
            ) {
                Handoff::Done => return Ok(()),
                Handoff::Failed(message) => {
                    clear_marker(error)?;
                    return Err(io::Error::other(message));
                }
                Handoff::TimedOut => {
                    clear_marker(spawn)?;
                    let name = harness.as_str();
                    return Err(io::Error::other(format!(
                        "no ralph chat picked up the {name} worker in time; {name} workers start only from a running `ralph chat` with this store"
                    )));
                }
                Handoff::Pending => thread::sleep(HANDOFF_POLL),
            }
        }
    }

    pub(super) fn clear_changes(&self, id: &str, worktree: &Path) -> io::Result<()> {
        match WorkerChanges::open(&self.site(id, worktree)) {
            Some(changes) => changes.clear(),
            None => Ok(()),
        }
    }

    pub(super) fn site(&self, id: &str, worktree: &Path) -> WorkerSite {
        WorkerSite {
            store: self.store_dir.clone(),
            id: id.to_string(),
            worktree: worktree.to_path_buf(),
        }
    }
}

struct Launch<'a> {
    id: &'a str,
    task: &'a str,
    harness: HarnessId,
    model: Option<&'a str>,
    scheduled: bool,
    worktree: &'a Path,
    site: Option<&'a WorkerSite>,
    ticket: Option<Ticket>,
    base_sha: Option<String>,
    phase: Option<WorkPhase>,
    started: String,
    target: &'a SpawnTarget,
}

#[derive(Clone, Copy)]
pub struct SpawnArgs<'a> {
    pub id: &'a str,
    pub task: &'a str,
    pub harness: HarnessId,
    pub model: Option<&'a str>,
    pub ticket: Option<&'a str>,
    pub scheduled: bool,
    pub phase: Option<WorkPhase>,
    pub target: TargetRequest<&'a str>,
}

fn require_on_path(program: &str) -> io::Result<()> {
    let found = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(program).is_file()));
    if found {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} not found on PATH")))
    }
}

fn commits_past(repo: &Path, start: &str, branch: &str) -> Option<u64> {
    git_value(
        repo,
        &["rev-list", "--count", &format!("{start}..{branch}")],
    )
    .ok()
    .flatten()
    .and_then(|count| count.parse().ok())
}

fn roll_back(repo: &Path, launch: &Launch, plan: &Rollback) -> Vec<String> {
    let mut failures = Vec::new();
    if plan.remove_worktree {
        let removed = run(tool_command("git")
            .arg("-C")
            .arg(repo)
            .args(["worktree", "remove"])
            .arg(launch.worktree));
        if let Err(e) = removed {
            failures.push(format!(
                "could not remove {}: {e}",
                launch.worktree.display()
            ));
            return failures;
        }
    }
    if plan.delete_branch {
        let branch = branch_name(launch.id);
        if let Err(e) = run(tool_command("git")
            .arg("-C")
            .arg(repo)
            .args(["branch", "-D", &branch]))
        {
            failures.push(format!("could not delete branch {branch}: {e}"));
        }
    }
    failures
}

fn started_text(
    id: &str,
    worktree: &Path,
    branch: &str,
    via: &WorktreeVia,
    warnings: &[Option<&str>],
) -> String {
    let started = format!(
        "Worker {id} started in {} on branch {}. {}",
        worktree.display(),
        branch,
        via.note()
    );
    warnings
        .iter()
        .flatten()
        .fold(started, |text, warning| format!("{text} {warning}"))
}

fn format_base_warning(
    worktree_dir_warning: Option<&str>,
    base_warning: Option<&ConfigSkippedWarning>,
) -> Option<String> {
    base_warning.map(|warning| {
        if worktree_dir_warning.is_some() {
            warning.short_note()
        } else {
            warning.to_string()
        }
    })
}

fn run_bounded_git(repo: &Path, args: &[OsString], timeout_text: String) -> io::Result<()> {
    let _setup = guard::lock_setup();
    let ssh_command = fetch_ssh_command(
        std::env::var("GIT_SSH_COMMAND").ok().as_deref(),
        git_value(repo, &["config", "--get", "core.sshCommand"])?.as_deref(),
    );
    let mut child = tool_command("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .envs(fetch_env(&ssh_command))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let (sender, receiver) = mpsc::channel();
    if let Some(mut pipe) = child.stderr.take() {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = io::Read::read_to_string(&mut pipe, &mut text);
            let _ = sender.send(text);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(FETCH_TIMEOUT_SECS);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            kill_process_group(&mut child);
            break None;
        }
        thread::sleep(FETCH_POLL);
    };
    let text = receiver
        .recv_timeout(Duration::from_secs(FETCH_GRACE_SECS))
        .unwrap_or_default();
    match status {
        Some(status) if status.success() => Ok(()),
        Some(_) => Err(io::Error::other(text.trim().to_string())),
        None => Err(io::Error::other(timeout_text)),
    }
}

fn read_origin_head(repo: &Path) -> io::Result<Option<OriginRef>> {
    let Some(raw) = git_value(repo, &["symbolic-ref", "-q", "refs/remotes/origin/HEAD"])? else {
        return Ok(None);
    };
    OriginRef::parse_origin_head(&raw)
        .map(Some)
        .map_err(|reason| io::Error::other(ScheduledBaseError::InvalidOriginHead { raw, reason }))
}

fn prepare_scheduled_base(
    repo: &Path,
    config: &Result<AppConfig, String>,
) -> io::Result<ResolvedScheduledBase> {
    let raw = config
        .as_ref()
        .map(|c| c.chat.worker_base.as_deref())
        .map_err(String::as_str);
    let configured = WorkerBaseSetting::parse(raw).map_err(io::Error::other)?;
    run_bounded_git(repo, &fetch_origin_args(), fetch_timeout_text())?;
    let origin_head = if matches!(configured, WorkerBaseSetting::Set(_)) {
        None
    } else if let Some(head) = read_origin_head(repo)? {
        Some(head)
    } else {
        let _ = run_bounded_git(
            repo,
            &set_origin_head_args(),
            set_origin_head_timeout_text(),
        );
        read_origin_head(repo)?
    };
    resolve_scheduled_base(configured, origin_head).map_err(io::Error::other)
}

fn ensure_worktree(
    repo: &Path,
    worktree: &Path,
    branch: &str,
    scheduled: bool,
    config: &Result<AppConfig, String>,
) -> io::Result<(WorktreeVia, Option<ConfigSkippedWarning>)> {
    if worktree.join(".git").exists() {
        return Ok((WorktreeVia::Existing, None));
    }
    let (base, warning) = if scheduled {
        let resolved = prepare_scheduled_base(repo, config)?;
        (WorktreeBase::Origin(resolved.base), resolved.warning)
    } else {
        (WorktreeBase::Head, None)
    };
    let wt_error = match Command::new("wt")
        .args(wt_switch_args(
            repo,
            worktree,
            branch,
            branch_exists(repo, branch)?,
            &base,
        ))
        .stdin(Stdio::null())
        .output()
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        output => match output.and_then(check) {
            _ if worktree.join(".git").exists() => return Ok((WorktreeVia::Wt, warning)),
            Ok(_) => Some(format!("it did not create {}", worktree.display())),
            Err(e) => Some(e.to_string()),
        },
    };
    run(tool_command("git")
        .arg("-C")
        .arg(repo)
        .args(worktree_add_args(
            worktree,
            branch,
            branch_exists(repo, branch)?,
            &base,
        )))?;
    Ok((WorktreeVia::Git { wt_error }, warning))
}

#[cfg(test)]
#[path = "scheduled_base_tests.rs"]
mod scheduled_base_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::tests::workers_in;

    #[test]
    fn explicit_model_survives_before_session_save() {
        let dir = tempfile::tempdir().unwrap();
        let target = SpawnTarget::Cwd {
            repo: dir.path().to_path_buf(),
        };
        let launch = Launch {
            id: "A",
            task: "task",
            harness: HarnessId::Codex,
            model: Some("openai/gpt-6"),
            scheduled: false,
            worktree: dir.path(),
            site: None,
            ticket: None,
            base_sha: None,
            phase: None,
            started: String::new(),
            target: &target,
        };
        workers_in(dir.path()).write_spawn_record(&launch).unwrap();
        let raw = fs::read_to_string(spawn_record_path(dir.path(), "A")).unwrap();
        let record = ralph_core::worker::decode_spawn_record(&raw).unwrap();
        assert_eq!(
            record.model.as_ref().map(|model| model.as_str()),
            Some("openai/gpt-6")
        );
    }

    #[test]
    fn files_of_each_headless_harness_put_its_id_in_use() {
        for files in [
            HandoffFiles::agy,
            HandoffFiles::cursor,
            HandoffFiles::codex,
            HandoffFiles::claude,
            HandoffFiles::opencode,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let workers = workers_in(dir.path());
            assert!(workers.refuse_running("A").is_ok());
            write_file(&files(dir.path(), "A").owner, "").unwrap();
            let refusal = workers.refuse_running("A").unwrap_err();
            assert_eq!(refusal.to_string(), "worker A is already running");
        }
    }

    fn start_error(harness: HarnessId, scheduled: bool) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        let args = SpawnArgs {
            id: "A",
            task: "t",
            harness,
            model: None,
            ticket: None,
            scheduled,
            phase: None,
            target: TargetRequest::Auto {
                repo: missing.to_str(),
            },
        };
        assert!(matches!(args.target, TargetRequest::Auto { repo: Some(_) }));
        let error = workers_in(dir.path()).spawn(&args).unwrap_err().to_string();
        (dir, error)
    }

    #[test]
    fn a_scheduled_cursor_spawn_is_refused_before_it_touches_the_repo() {
        let (dir, error) = start_error(HarnessId::Cursor, true);
        assert!(
            error.contains("scheduled cursor workers are not supported yet"),
            "{error}"
        );
        assert!(error.contains("--force"), "{error}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_scheduled_opencode_spawn_is_refused_before_it_touches_the_repo() {
        let (dir, error) = start_error(HarnessId::Opencode, true);
        assert!(
            error.contains("scheduled opencode workers are not supported yet"),
            "{error}"
        );
        assert!(error.contains("no OS sandbox"), "{error}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn attended_cursor_and_opencode_spawns_are_not_refused_as_scheduled() {
        for harness in [HarnessId::Cursor, HarnessId::Opencode] {
            let (dir, error) = start_error(harness, false);
            let missing = dir.path().join("missing");
            assert!(error.contains(&*missing.to_string_lossy()), "{error}");
            assert!(!error.contains("not supported"), "{error}");
        }
    }

    #[test]
    fn a_reused_lane_names_its_own_branch() {
        assert_eq!(
            started_text(
                "A",
                Path::new("/p/r/.worktrees/feat"),
                "feat",
                &WorktreeVia::Existing,
                &[]
            ),
            "Worker A started in /p/r/.worktrees/feat on branch feat. Reused its existing worktree."
        );
    }
}
