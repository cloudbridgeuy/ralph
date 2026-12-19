use crate::chat::queue::{Queue, Queued};
use ralph_core::chat_pane::{Activity, Resume};
use ralph_core::chat_status::Route;
use ralph_core::chat_switch::SwitchRequest;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::program_status::MarkdownLinks;
use ralph_server::chat::serve_proto::{ClientMsg, SendTarget};

pub(super) trait CommandOut {
    fn command(&mut self, msg: ClientMsg);
    fn switch(&mut self, request: SwitchRequest);
}

pub(super) struct Typed<'a> {
    pub(super) line: &'a str,
    pub(super) target: &'a SendTarget,
}

pub(super) struct CommandSink<O> {
    out: O,
    width: u16,
    links: MarkdownLinks,
}

fn turn_runs(activity: Activity) -> bool {
    matches!(
        activity,
        Activity::TurnRunning
            | Activity::Asking {
                resume: Resume::TurnRunning,
                ..
            }
    )
}

fn thread_of(target: &SendTarget) -> Option<ThreadRef> {
    match target {
        SendTarget::Thread(thread) => Some(thread.clone()),
        SendTarget::Attached | SendTarget::Main => None,
    }
}

fn held(mut queue: Queue, typed: &Typed) -> Queue {
    queue.entries.push(Queued {
        target: typed.target.clone(),
        line: typed.line.to_string(),
    });
    queue
}

impl<O: CommandOut> CommandSink<O> {
    pub(super) fn new(out: O, width: u16, links: MarkdownLinks) -> Self {
        Self { out, width, links }
    }

    pub(super) fn command(
        &mut self,
        route: &Route,
        typed: &Typed,
        activity: Activity,
        queue: Queue,
    ) -> Queue {
        if route.runs_mid_turn() || !turn_runs(activity) {
            self.out.command(ClientMsg::Command {
                thread: thread_of(typed.target),
                line: typed.line.to_string(),
                width: self.width,
                links: self.links,
            });
            queue
        } else {
            held(queue, typed)
        }
    }

    pub(super) fn switch(
        &mut self,
        request: SwitchRequest,
        typed: &Typed,
        activity: Activity,
        queue: Queue,
    ) -> Queue {
        if turn_runs(activity) {
            held(queue, typed)
        } else {
            self.out.switch(request);
            queue
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ralph_core::chat_status::{route_input, EmptySubmit};
    use std::collections::BTreeSet;

    #[derive(Default)]
    struct Recorded {
        commands: Vec<ClientMsg>,
        switches: Vec<SwitchRequest>,
    }

    impl CommandOut for &mut Recorded {
        fn command(&mut self, msg: ClientMsg) {
            self.commands.push(msg);
        }

        fn switch(&mut self, request: SwitchRequest) {
            self.switches.push(request);
        }
    }

    fn route(line: &str) -> Route {
        route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new())
    }

    fn side() -> SendTarget {
        SendTarget::Thread(ThreadRef::parse("side").unwrap())
    }

    #[test]
    fn a_workers_command_during_a_turn_is_sent_at_once() {
        let mut out = Recorded::default();
        let target = SendTarget::Main;
        let typed = Typed {
            line: "/workers",
            target: &target,
        };
        let queue = CommandSink::new(&mut out, 80, MarkdownLinks::default()).command(
            &route("/workers"),
            &typed,
            Activity::TurnRunning,
            Queue::default(),
        );
        assert_eq!(queue, Queue::default());
        assert_eq!(
            out.commands,
            [ClientMsg::Command {
                thread: None,
                line: "/workers".into(),
                width: 80,
                links: MarkdownLinks::default(),
            }]
        );
    }

    #[test]
    fn a_stage_command_during_a_turn_is_queued_for_after_the_turn() {
        let mut out = Recorded::default();
        let target = side();
        let typed = Typed {
            line: "/stage add owed x",
            target: &target,
        };
        let queue = CommandSink::new(&mut out, 80, MarkdownLinks::default()).command(
            &route("/stage add owed x"),
            &typed,
            Activity::TurnRunning,
            Queue::default(),
        );
        assert!(out.commands.is_empty());
        assert_eq!(
            queue.entries,
            [Queued {
                target: side(),
                line: "/stage add owed x".into()
            }]
        );
    }

    #[test]
    fn a_thread_switch_during_a_turn_is_queued_with_its_target() {
        let mut out = Recorded::default();
        let target = side();
        let typed = Typed {
            line: "/thread main",
            target: &target,
        };
        let queue = CommandSink::new(&mut out, 80, MarkdownLinks::default()).switch(
            SwitchRequest::Main,
            &typed,
            Activity::TurnRunning,
            Queue::default(),
        );
        assert!(out.switches.is_empty());
        assert_eq!(
            queue.entries,
            [Queued {
                target: side(),
                line: "/thread main".into()
            }]
        );
    }

    #[test]
    fn everything_goes_out_at_once_when_idle() {
        let mut out = Recorded::default();
        let target = SendTarget::Main;
        let typed = Typed {
            line: "/stage add owed x",
            target: &target,
        };
        let mut sink = CommandSink::new(&mut out, 80, MarkdownLinks::default());
        let queue = sink.command(
            &route("/stage add owed x"),
            &typed,
            Activity::Idle,
            Queue::default(),
        );
        let queue = sink.switch(SwitchRequest::Main, &typed, Activity::Idle, queue);
        assert_eq!(queue, Queue::default());
        assert_eq!(out.commands.len(), 1);
        assert_eq!(out.switches, [SwitchRequest::Main]);
    }
}
