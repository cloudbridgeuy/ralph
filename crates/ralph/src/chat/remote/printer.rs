use std::fmt::Display;

pub(super) trait Printer: Send + Sync {
    fn line(&self, text: &dyn Display);
    fn text(&self, text: &dyn Display);
}

pub(super) struct Stdout;

impl Printer for Stdout {
    fn line(&self, text: &dyn Display) {
        println!("{text}");
    }

    fn text(&self, text: &dyn Display) {
        print!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::pair_session;
    use super::super::{print_or_exit, Flow};
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Recorder(Arc<Mutex<Vec<String>>>);

    impl Printer for Recorder {
        fn line(&self, text: &dyn Display) {
            if let Ok(mut lines) = self.0.lock() {
                lines.push(format!("{text}\n"));
            }
        }

        fn text(&self, text: &dyn Display) {
            if let Ok(mut lines) = self.0.lock() {
                lines.push(text.to_string());
            }
        }
    }

    #[test]
    fn a_session_prints_through_its_own_printer() {
        let (mut session, _server) = pair_session(Duration::from_millis(5));
        let lines = Arc::default();
        session.printer = Arc::new(Recorder(Arc::clone(&lines)));
        assert_eq!(
            print_or_exit(&session, Some("hello".into())),
            Flow::Continue
        );
        session.printer.text(&"tail");
        assert_eq!(*lines.lock().unwrap(), ["hello\n", "tail"]);
    }
}
