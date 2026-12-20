use crate::chat::queue::{Queue, Queued};
use crate::chat::remote::stage::stage_ask;
use ralph_core::chat_pane::{mid_turn, MidTurn};
use ralph_core::chat_runs::{lands, Lands};
use ralph_core::chat_status::Route;
use ralph_core::chat_thread::ThreadRef;
use ralph_core::program_status::MarkdownLinks;
use ralph_server::chat::serve_proto::{ClientMsg, SendTarget, StageForm};

pub(super) trait CommandOut {
    fn command(&mut self, msg: ClientMsg, landing: Lands);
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

fn thread_of(target: &SendTarget) -> Option<ThreadRef> {
    match target {
        SendTarget::Thread(thread) => Some(thread.clone()),
        SendTarget::Attached | SendTarget::Main => None,
    }
}

fn stage_form(route: &Route) -> Option<StageForm> {
    match route {
        Route::Stage(command) => stage_ask(command),
        _ => None,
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
        turn_on: Option<&ThreadRef>,
        queue: Queue,
    ) -> Queue {
        let thread = thread_of(typed.target);
        let msg = match mid_turn(route, thread.as_ref(), turn_on) {
            MidTurn::Serve => Some(ClientMsg::Command {
                thread,
                line: typed.line.to_string(),
                width: self.width,
                links: self.links,
            }),
            MidTurn::Show => stage_form(route).map(|form| ClientMsg::Stage { thread, form }),
            MidTurn::Steer(_) | MidTurn::Queue => None,
        };
        match msg {
            Some(msg) => {
                self.out.command(msg, lands(route));
                queue
            }
            None => held(queue, typed),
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
    }

    impl CommandOut for &mut Recorded {
        fn command(&mut self, msg: ClientMsg, _: Lands) {
            self.commands.push(msg);
        }
    }

    fn route(line: &str) -> Route {
        route_input(line, 0, &EmptySubmit::Inbox, &BTreeSet::new())
    }

    fn side() -> ThreadRef {
        ThreadRef::parse("side").unwrap()
    }

    fn typed_mid_turn(
        line: &str,
        viewing: &SendTarget,
        turn_on: Option<&ThreadRef>,
    ) -> (Vec<ClientMsg>, Queue) {
        let mut out = Recorded::default();
        let typed = Typed {
            line,
            target: viewing,
        };
        let queue = CommandSink::new(&mut out, 80, MarkdownLinks::default()).command(
            &route(line),
            &typed,
            turn_on,
            Queue::default(),
        );
        (out.commands, queue)
    }

    fn command(thread: Option<ThreadRef>, line: &str) -> ClientMsg {
        ClientMsg::Command {
            thread,
            line: line.into(),
            width: 80,
            links: MarkdownLinks::default(),
        }
    }

    #[test]
    fn a_workers_command_during_a_turn_is_sent_at_once() {
        let (commands, queue) = typed_mid_turn("/workers", &SendTarget::Main, None);
        assert_eq!(queue, Queue::default());
        assert_eq!(commands, [command(None, "/workers")]);
    }

    #[test]
    fn a_stage_add_for_an_idle_thread_is_served_during_a_main_turn() {
        let line = "/stage add owed x";
        let (commands, queue) = typed_mid_turn(line, &SendTarget::Thread(side()), None);
        assert_eq!(queue, Queue::default());
        assert_eq!(commands, [command(Some(side()), line)]);
    }

    #[test]
    fn a_stage_add_on_the_busy_thread_waits_for_the_turn() {
        let line = "/stage add owed x";
        let target = SendTarget::Thread(side());
        let (commands, queue) = typed_mid_turn(line, &target, Some(&side()));
        assert!(commands.is_empty());
        assert_eq!(
            queue.entries,
            [Queued {
                target,
                line: line.into()
            }]
        );
    }

    #[test]
    fn stage_show_during_a_turn_is_shown_at_once() {
        let (commands, queue) = typed_mid_turn("/stage", &SendTarget::Main, None);
        assert_eq!(queue, Queue::default());
        assert_eq!(
            commands,
            [ClientMsg::Stage {
                thread: None,
                form: StageForm::View
            }]
        );
    }

    #[test]
    fn a_message_typed_during_a_turn_queues_on_the_thread_it_was_typed_in() {
        let target = SendTarget::Thread(side());
        let (commands, queue) = typed_mid_turn("hello", &target, None);
        assert!(commands.is_empty());
        assert_eq!(
            queue.entries,
            [Queued {
                target,
                line: "hello".into()
            }]
        );
    }
}
