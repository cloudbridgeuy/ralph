use super::cancel::Cancellation;
use super::*;
use crate::worker_mcp::remove_if_present;
use futures::select_biased;
use ralph_core::worker::WorkerId;
use ralph_core::worker::{turn_end_activity, ActivityState, AgyUsage};

pub(super) struct Turns {
    pub(super) agent: AcpAgent,
    pub(super) permissions: Arc<Permissions>,
    pub(super) session: SessionId,
    pub(super) worker_id: String,
    pub(super) model: Option<String>,
    pub(super) store: Option<PathBuf>,
    pub(super) usage_path: PathBuf,
    pub(super) turn_usage: Arc<Mutex<Option<AgyUsage>>>,
    pub(super) markers: WorkerMarkers,
    pub(super) results: PathBuf,
    pub(super) inbox: Inbox,
    pub(super) closing: Arc<AtomicBool>,
    pub(super) changes: Option<WorkerChanges>,
    pub(super) heartbeat: Arc<Heartbeat>,
    pub(super) events: Events,
    pub(super) generation: Arc<AtomicU64>,
    pub(super) group: u32,
    pub(super) cancellation: Arc<Mutex<Cancellation>>,
}

impl Turns {
    fn inbox_dir(&self) -> Option<PathBuf> {
        (self.agent == AGY_AGENT)
            .then(|| {
                self.results
                    .parent()?
                    .parent()
                    .map(|store| journal::directory(store, &self.worker_id))
            })
            .flatten()
    }
}

fn run_steps(connection: &ConnectionTo<Agent>, turns: &Turns, steps: Vec<Step>) {
    for step in steps {
        match step {
            Step::CancelPermissions => turns.permissions.cancel_all(),
            Step::CancelSession => {
                if let Some(AcpCall::Cancel) = encode(WorkerCommand::Interrupt(String::new())) {
                    connection
                        .send_notification(CancelNotification::new(turns.session.clone()))
                        .ok();
                }
            }
        }
    }
}

fn accept_inbound(
    connection: &ConnectionTo<Agent>,
    turns: &Turns,
    queue: &mut PromptQueue,
    item: Inbound,
    cancellation: &mut Cancellation,
) {
    if let Inbound::TrackedInterrupt(text, entry, receipt, target) = item {
        if turns.closing.load(Ordering::SeqCst) {
            write_interrupt_result(
                &turns.results,
                &entry,
                ralph_core::worker::InterruptOutcome::Gone,
            );
            return;
        }
        let held = (text.clone(), receipt.clone());
        queue.accept_ordered_interrupt(text, receipt);
        let outcome = cancellation.request(
            entry.clone(),
            target,
            turns.generation.load(Ordering::SeqCst),
            || {
                let sent = connection
                    .send_notification(CancelNotification::new(turns.session.clone()))
                    .is_ok();
                if sent {
                    turns.permissions.cancel_all();
                }
                sent
            },
        );
        match outcome {
            Some(outcome) => write_interrupt_result(&turns.results, &entry, outcome),
            None => cancellation.hold(held.0, held.1),
        }
        return;
    }
    let entry = match &item {
        Inbound::Interrupt(_, entry) => Some(entry.clone()),
        Inbound::Prompt(_)
        | Inbound::TrackedPrompt(_, _)
        | Inbound::TrackedInterrupt(_, _, _, _) => None,
    };
    let steps = queue.accept(item);
    if let Some(entry) = entry {
        write_interrupt_result(&turns.results, &entry, cancels_turn(&steps).into());
    }
    run_steps(connection, turns, steps);
}

pub(super) async fn run_turns(
    connection: &ConnectionTo<Agent>,
    turns: &Turns,
    inbound: queue::UnboundedReceiver<Inbound>,
    mut stop: oneshot::Receiver<()>,
) {
    let mut inbound = inbound.fuse();
    let mut queue = PromptQueue::default();
    let mut stopping = false;
    loop {
        let Some((text, receipt)) = queue.start_tracked() else {
            match futures::future::select(inbound.next(), &mut stop).await {
                Either::Left((Some(item), _)) => {
                    accept_inbound(
                        connection,
                        turns,
                        &mut queue,
                        item,
                        &mut locked(&turns.cancellation),
                    );
                    continue;
                }
                _ => {
                    while let Some(Some(item)) = inbound.next().now_or_never() {
                        if let Inbound::TrackedInterrupt(_, entry, _, _) = item {
                            write_interrupt_result(
                                &turns.results,
                                &entry,
                                ralph_core::worker::InterruptOutcome::Gone,
                            );
                        }
                    }
                    return;
                }
            }
        };
        push_event(&turns.events, WorkerEvent::TurnStarted);
        turns.heartbeat.set_state(ActivityState::Running);
        if let Err(error) = remove_if_present(&turns.markers.reported) {
            queue.finish();
            let message = format!("could not clear the report receipt: {error}");
            turns.heartbeat.set_state(ActivityState::Failed);
            push_event(
                &turns.events,
                WorkerEvent::TurnEnded(TurnEnd::Failed {
                    message: message.clone(),
                    transient: false,
                }),
            );
            post_prompt_failure(turns, &message);
            continue;
        }
        let mut active_token = None;
        if turns.agent == AGY_AGENT {
            let generation = turns.generation.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(store) = turns
                .inbox_dir()
                .and_then(|dir| dir.parent()?.parent().map(Path::to_path_buf))
            {
                match journal::publish_turn(&store, &turns.worker_id, generation, turns.group) {
                    Ok(token) => active_token = Some((store, token)),
                    Err(error) => {
                        turns.generation.fetch_add(1, Ordering::SeqCst);
                        queue.finish();
                        let message = format!("could not publish agy turn: {error}");
                        turns.heartbeat.set_state(ActivityState::Failed);
                        push_event(
                            &turns.events,
                            WorkerEvent::TurnEnded(TurnEnd::Failed {
                                message: message.clone(),
                                transient: false,
                            }),
                        );
                        post_prompt_failure(turns, &message);
                        continue;
                    }
                }
            }
        }
        let Some(AcpCall::Prompt(prompt)) = encode(WorkerCommand::Prompt(text.clone())) else {
            return;
        };
        if turns.agent == AGY_AGENT {
            locked(&turns.turn_usage).take();
        }
        let mut sent = Box::pin(
            connection
                .send_request(PromptRequest::new(
                    turns.session.clone(),
                    vec![prompt.into()],
                ))
                .block_task(),
        )
        .fuse();
        let result = loop {
            select_biased! {
                result = sent => break result,
                _ = stop => {
                    stopping = true;
                    if turns.agent != AGY_AGENT || !locked(&turns.cancellation).pending() {
                        run_steps(connection, turns, vec![Step::CancelSession]);
                    }
                }
                item = inbound.select_next_some() => {
                    accept_inbound(
                        connection,
                        turns,
                        &mut queue,
                        item,
                        &mut locked(&turns.cancellation),
                    );
                }
            }
        };
        if turns.agent == AGY_AGENT {
            turns.generation.fetch_add(1, Ordering::SeqCst);
            if let Some((store, token)) = active_token {
                journal::finish_turn(&store, &turns.worker_id, &token);
            }
        }
        let queued_interrupt = queue.finish();
        let reason = result.as_ref().map(|done| {
            serde_json::to_value(done.stop_reason)
                .ok()
                .and_then(|value| value.as_str().map(str::to_string))
                .unwrap_or_default()
        });
        let stop = reason.as_deref().map_err(|e| e.message.as_str());
        let interrupted = if turns.agent == AGY_AGENT {
            stop == Ok("cancelled")
        } else {
            queued_interrupt
        };
        let finished = locked(&turns.cancellation).finish(stop, stopping);
        for (entry, outcome) in finished {
            write_interrupt_result(&turns.results, &entry, outcome);
        }
        if result.is_ok() {
            if let Some(store) = turns.inbox_dir() {
                journal::finish(&store, receipt.as_deref());
            }
        }
        let end = turn_end(&result, interrupted);
        turns.heartbeat.set_state(turn_end_activity(&end));
        let turn_id = turns
            .changes
            .as_ref()
            .filter(|_| !turns.closing.load(Ordering::SeqCst))
            .and_then(WorkerChanges::snapshot_turn_or_warn);
        let streamed_usage = (turns.agent == AGY_AGENT)
            .then(|| locked(&turns.turn_usage).take())
            .flatten();
        if turns.agent == AGY_AGENT {
            let response_usage = result
                .as_ref()
                .ok()
                .and_then(|response| response.usage.as_ref())
                .map(agy_usage::raw_usage);
            if let Some(raw) = response_usage.or(streamed_usage) {
                let session = turns.session.to_string();
                let target = agy_usage::Target {
                    worker: &turns.worker_id,
                    session: &session,
                    model: turns.model.as_deref(),
                    store: turns.store.as_deref(),
                    turn_id,
                };
                crate::warn::warn_if_err(
                    agy_usage::record_raw(&turns.usage_path, &target, &raw),
                    "Failed to record agy worker usage",
                );
            }
        }
        push_event(&turns.events, WorkerEvent::TurnEnded(end));
        let outcome = receipt_outcome(
            &turns.markers.reported,
            stop,
            text == REPORT_REMINDER,
            turns.closing.load(Ordering::SeqCst),
            interrupted,
        );
        if sweeps_permissions(stop, &outcome) {
            turns.permissions.cancel_all();
        }
        match outcome {
            TurnOutcome::Remind => queue.remind(),
            TurnOutcome::Unreported => {
                write_file(&turns.markers.unreported, "").ok();
                write_file(&turns.markers.waiting, "").ok();
            }
            TurnOutcome::Problem(problem) => post_prompt_failure(turns, &problem),
            TurnOutcome::Stopped(reason) => {
                post_prompt_failure(turns, &stop_problem(turns.agent.name, &reason));
            }
            TurnOutcome::Reported | TurnOutcome::Cancelled | TurnOutcome::Closed => {}
        }
        if stopping {
            while let Some(Some(item)) = inbound.next().now_or_never() {
                if let Inbound::TrackedInterrupt(_, entry, _, _) = item {
                    write_interrupt_result(
                        &turns.results,
                        &entry,
                        ralph_core::worker::InterruptOutcome::Gone,
                    );
                }
            }
            return;
        }
    }
}

fn turn_end<T>(result: &Result<T, agent_client_protocol::Error>, interrupted: bool) -> TurnEnd {
    match result {
        Err(e) => TurnEnd::Failed {
            message: e.message.clone(),
            transient: false,
        },
        Ok(_) if interrupted => TurnEnd::Interrupted,
        Ok(_) => TurnEnd::Succeeded,
    }
}

fn post_prompt_failure(turns: &Turns, problem: &str) {
    let at = chrono::Utc::now();
    let report = WorkerId::parse(&turns.worker_id)
        .map(|id| prompt_failure_report(turns.agent.name, &id, at, problem));
    crate::warn::warn_if_err(
        report
            .map_err(std::io::Error::other)
            .and_then(|report| turns.inbox.post(&report, 0)),
        format!("posting the prompt failure of worker {}", turns.worker_id),
    );
}

fn receipt_outcome(
    receipt: &Path,
    stop: Result<&str, &str>,
    reminded: bool,
    closing: bool,
    interrupted: bool,
) -> TurnOutcome {
    turn_outcome(stop, receipt.exists(), reminded, closing, interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_prompt_error_is_not_reported_as_cancelled() {
        let result: Result<(), agent_client_protocol::Error> =
            Err(agent_client_protocol::Error::internal_error());
        assert!(matches!(turn_end(&result, true), TurnEnd::Failed { .. }));
    }

    #[test]
    fn rejected_report_requires_a_reminder() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let markers = WorkerMarkers::new(dir.path(), "A");
        let inbox =
            Inbox::new(dir.path().join("inbox")).requiring_owner(Some(dir.path().join("agy/A")));
        let call = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"report\",\"arguments\":{\"status\":\"done\",\"text\":\"hello\"}}}\n";
        let mut output = Vec::new();
        crate::worker_mcp::run_stdio_server("A", &inbox, None, &call[..], &mut output)?;
        let reply: serde_json::Value = serde_json::from_slice(&output)?;
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(
            receipt_outcome(&markers.reported, Ok("end_turn"), false, false, false),
            TurnOutcome::Remind
        );
        Ok(())
    }

    #[test]
    fn report_receipt_belongs_to_the_current_worker_and_turn(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let a = WorkerMarkers::new(dir.path(), "A");
        let b = WorkerMarkers::new(dir.path(), "B");
        let inbox = Inbox::new(dir.path().join("inbox"));
        let call = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"report\",\"arguments\":{\"status\":\"done\",\"text\":\"hello\"}}}\n";
        let mut output = Vec::new();
        crate::worker_mcp::run_stdio_server("A", &inbox, None, &call[..], &mut output)?;
        assert_eq!(
            receipt_outcome(&a.reported, Ok("end_turn"), false, false, false),
            TurnOutcome::Reported
        );
        assert_eq!(
            receipt_outcome(&b.reported, Ok("end_turn"), false, false, false),
            TurnOutcome::Remind
        );
        remove_if_present(&a.reported)?;
        assert_eq!(
            receipt_outcome(&a.reported, Ok("end_turn"), false, false, false),
            TurnOutcome::Remind
        );
        remove_if_present(&a.reported)?;
        Ok(())
    }

    #[test]
    fn receipt_reset_rejects_unremovable_stale_receipts() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let receipt = dir.path().join("receipt");
        fs::create_dir(&receipt)?;
        assert!(remove_if_present(&receipt).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod usage_response_tests {
    use super::*;

    #[test]
    fn agy_prompt_response_preserves_turn_usage() -> Result<(), Box<dyn std::error::Error>> {
        let response: agent_client_protocol::schema::v1::PromptResponse = serde_json::from_value(
            serde_json::json!({"stopReason":"end_turn","usage":{"inputTokens":100,"outputTokens":20,"cachedReadTokens":30,"cachedWriteTokens":10,"thoughtTokens":5,"totalTokens":120}}),
        )?;
        let value = serde_json::to_value(response)?;
        assert_eq!(value["usage"]["cachedReadTokens"], 30);
        assert_eq!(value["usage"]["thoughtTokens"], 5);
        Ok(())
    }

    #[cfg(unix)]
    fn run_scripted_agy_turns(
        model: Option<&str>,
        prompts: &[&str],
        script: impl FnOnce(std::os::unix::net::UnixStream) + Send + 'static,
    ) -> Result<Vec<serde_json::Value>, Box<dyn std::error::Error>> {
        use crate::permission_queue::PermissionQueue;
        use agent_client_protocol::{ByteStreams, Client};
        use std::os::unix::net::UnixStream;

        let dir = tempfile::tempdir()?;
        let usage_path = dir.path().join("usage.jsonl");
        let files = HandoffFiles::agy(dir.path(), "A");
        let pid = std::process::id();
        write_owner_record(&files.owner, pid, AGY_AGENT.name)?;
        let markers = WorkerMarkers::new(dir.path(), "A");
        let events = Events::default();
        let inbox = Inbox::new(dir.path().join("inbox"));
        let permissions = Permissions::new(
            &markers,
            PermissionMode::Ask,
            true,
            false,
            PermissionQueue::new(
                "host".into(),
                "A".into(),
                Inbox::new(dir.path().join("inbox")),
                Arc::clone(&events),
            ),
        );
        let heartbeat = Arc::clone(&permissions.heartbeat);
        let turn_usage = Arc::new(Mutex::new(None));
        let on_turn_usage = Arc::clone(&turn_usage);
        let turns = Turns {
            agent: AGY_AGENT,
            permissions,
            session: SessionId::new("s1"),
            worker_id: "A".into(),
            model: model.map(str::to_string),
            store: Some(dir.path().to_path_buf()),
            usage_path: usage_path.clone(),
            turn_usage,
            markers,
            results: files.interrupt_result,
            inbox,
            closing: Arc::new(AtomicBool::new(false)),
            changes: None,
            heartbeat,
            events,
            generation: Arc::new(AtomicU64::new(0)),
            group: pid,
            cancellation: Arc::default(),
        };
        let (tx, rx) = queue::unbounded();
        for text in prompts {
            tx.unbounded_send(Inbound::Prompt((*text).into())).unwrap();
        }
        drop(tx);
        let (_stop_tx, stop_rx) = oneshot::channel();

        let (client_sock, server_sock) = UnixStream::pair()?;
        let client_read = client_sock.try_clone()?;
        let hangup = client_sock.try_clone()?;
        let server = std::thread::spawn(move || script(server_sock));
        let streams = ByteStreams::new(
            blocking::Unblock::new(client_sock),
            blocking::Unblock::new(client_read),
        );
        let outcome = block_on(
            Client
                .builder()
                .on_receive_notification(
                    async move |notification: SessionNotification, _cx| {
                        agy_usage::observe_usage_update(&on_turn_usage, &notification.update);
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .connect_with(streams, |conn: ConnectionTo<Agent>| async move {
                    run_turns(&conn, &turns, rx, stop_rx).await;
                    Ok(())
                }),
        );
        hangup.shutdown(std::net::Shutdown::Both).ok();
        server.join().expect("stub server panicked");
        outcome?;
        if !usage_path.exists() {
            return Ok(Vec::new());
        }
        let rows = fs::read_to_string(usage_path)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    #[cfg(unix)]
    #[test]
    fn agy_worker_unknown_model_still_writes_usage_row() -> Result<(), Box<dyn std::error::Error>> {
        use std::io::{BufRead, BufReader, Write};

        let rows = run_scripted_agy_turns(None, &["do work"], |sock| {
            let mut writer = sock.try_clone().unwrap();
            let mut reader = BufReader::new(sock);
            let mut line = String::new();
            let mut turn = 0usize;
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                if req["method"] == "session/prompt" {
                    turn += 1;
                    let result = if turn == 1 {
                        serde_json::json!({
                            "stopReason": "end_turn",
                            "usage": {
                                "inputTokens": 29449,
                                "outputTokens": 5147,
                                "cachedReadTokens": 1404901,
                                "cachedWriteTokens": 0,
                                "thoughtTokens": 3084,
                                "totalTokens": 1439497
                            }
                        })
                    } else {
                        serde_json::json!({"stopReason": "end_turn"})
                    };
                    let reply = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": req["id"],
                        "result": result,
                    });
                    writeln!(writer, "{reply}").unwrap();
                    writer.flush().unwrap();
                }
                line.clear();
            }
        })?;
        assert_eq!(rows.len(), 1, "unknown model worker turn must write a row");
        assert!(rows[0].get("model").is_none());
        assert_eq!(rows[0]["input_tokens"], 29449);
        assert_eq!(rows[0]["output_tokens"], 5147);
        assert_eq!(rows[0]["cache_read_input_tokens"], 1404901);
        assert_eq!(rows[0]["reasoning_tokens"], 3084);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn agy_worker_error_and_missing_response_usage_fall_back_to_turn_usage(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use std::io::{BufRead, BufReader, Write};

        let rows = run_scripted_agy_turns(
            Some("gemini-4-neon-high"),
            &[
                "rpc-error",
                "cancelled-no-usage",
                "tool-only-cancel",
                "quota-empty",
            ],
            |sock| {
                let mut writer = sock.try_clone().unwrap();
                let mut reader = BufReader::new(sock);
                let mut line = String::new();
                let mut turn = 0usize;
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let req: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
                    if req["method"] == "session/prompt" {
                        turn += 1;
                        let id = req["id"].clone();
                        let send = |w: &mut std::os::unix::net::UnixStream,
                                    v: serde_json::Value| {
                            writeln!(w, "{v}").unwrap();
                            w.flush().unwrap();
                        };
                        match turn {
                            1 => {
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": {
                                            "sessionId": "s1",
                                            "update": {
                                                "sessionUpdate": "usage_update",
                                                "used": 376144,
                                                "size": 1048576,
                                                "_meta": {
                                                    "antigravity": {
                                                        "turnUsage": {
                                                            "inputTokens": 114195,
                                                            "outputTokens": 21863,
                                                            "cachedReadTokens": 7396233,
                                                            "cachedWriteTokens": 0,
                                                            "thoughtTokens": 12821,
                                                            "totalTokens": 7532291
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }),
                                );
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "error": {"code": -32000, "message": "stream closed"}
                                    }),
                                );
                            }
                            2 => {
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": {
                                            "sessionId": "s1",
                                            "update": {
                                                "sessionUpdate": "usage_update",
                                                "used": 135000,
                                                "size": 1048576,
                                                "_meta": {
                                                    "antigravity": {
                                                        "turnUsage": {
                                                            "inputTokens": 108782,
                                                            "outputTokens": 2985,
                                                            "cachedReadTokens": 537551,
                                                            "cachedWriteTokens": 0,
                                                            "thoughtTokens": 1462,
                                                            "totalTokens": 649318
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }),
                                );
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {"stopReason": "cancelled"}
                                    }),
                                );
                            }
                            3 => {
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "method": "session/update",
                                        "params": {
                                            "sessionId": "s1",
                                            "update": {
                                                "sessionUpdate": "usage_update",
                                                "used": 10000,
                                                "size": 1048576,
                                                "_meta": {
                                                    "antigravity": {
                                                        "turnUsage": {
                                                            "inputTokens": 100,
                                                            "outputTokens": 20,
                                                            "cachedReadTokens": 0,
                                                            "cachedWriteTokens": 0,
                                                            "thoughtTokens": 5,
                                                            "totalTokens": 120
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }),
                                );
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "stopReason": "cancelled",
                                            "usage": {
                                                "inputTokens": 222717,
                                                "outputTokens": 2787,
                                                "cachedReadTokens": 1445516,
                                                "cachedWriteTokens": 0,
                                                "thoughtTokens": 857,
                                                "totalTokens": 1671020
                                            }
                                        }
                                    }),
                                );
                            }
                            _ => {
                                send(
                                    &mut writer,
                                    serde_json::json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {"stopReason": "end_turn"}
                                    }),
                                );
                            }
                        }
                    }
                    line.clear();
                }
            },
        )?;
        assert_eq!(rows.len(), 3, "expected 3 usage rows, got {rows:?}");
        assert_eq!(rows[0]["input_tokens"], 114195);
        assert_eq!(rows[0]["reasoning_tokens"], 12821);
        assert_eq!(rows[0]["model"], "gemini-4-neon-high");
        assert_eq!(rows[1]["input_tokens"], 108782);
        assert_eq!(rows[1]["reasoning_tokens"], 1462);
        assert_eq!(rows[2]["input_tokens"], 222717);
        assert_eq!(rows[2]["reasoning_tokens"], 857);
        Ok(())
    }
}
