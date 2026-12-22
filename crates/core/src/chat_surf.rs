use crate::chat_status::Route;
use crate::chat_switch::SwitchRequest;
use crate::chat_thread::ThreadRef;
use crate::chat_thread_id::MAIN;
use std::fmt;

const NO_EARLIER: &str = "no earlier thread; /thread switch <name> goes to one.";

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Place {
    #[default]
    Main,
    Thread(ThreadRef),
}

impl Place {
    pub fn parse(raw: &str) -> Result<Self, String> {
        if raw.trim() == MAIN {
            return Ok(Self::Main);
        }
        ThreadRef::parse(raw).map(Self::Thread)
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Main => f.write_str(MAIN),
            Self::Thread(name) => name.fmt(f),
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Trail {
    current: Place,
    earlier: Option<Place>,
}

impl Trail {
    pub fn new(thread: Option<ThreadRef>, earlier: Option<Place>) -> Self {
        let current = thread.map_or(Place::Main, Place::Thread);
        let earlier = earlier.filter(|place| place != &current);
        Self { current, earlier }
    }

    pub fn thread(&self) -> Option<ThreadRef> {
        match &self.current {
            Place::Main => None,
            Place::Thread(name) => Some(name.clone()),
        }
    }

    pub fn earlier(&self) -> Option<&Place> {
        self.earlier.as_ref()
    }

    pub fn moved(self, to: Place) -> Self {
        if self.current == to {
            return self;
        }
        Self {
            earlier: Some(self.current),
            current: to,
        }
    }

    pub fn dropped_to_main(self) -> Self {
        let earlier = self.earlier.filter(|place| *place != Place::Main);
        Self {
            current: Place::Main,
            earlier,
        }
    }
}

pub fn surf_request(earlier: Option<&Place>) -> Result<SwitchRequest, String> {
    match earlier {
        Some(Place::Main) => Ok(SwitchRequest::Main),
        Some(Place::Thread(name)) => Ok(SwitchRequest::Thread(name.clone())),
        None => Err(NO_EARLIER.to_string()),
    }
}

impl Route {
    pub fn retraced(self, earlier: Option<&Place>) -> Self {
        match self {
            Self::Surf { line } => Self::Switch {
                parsed: surf_request(earlier),
                line,
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_status::Route;
    use crate::chat_switch::SwitchRequest;
    use crate::chat_thread::ThreadRef;

    fn thread(s: &str) -> ThreadRef {
        ThreadRef::parse(s).unwrap()
    }

    fn place(s: &str) -> Place {
        Place::Thread(thread(s))
    }

    fn current_place(trail: &Trail) -> Place {
        trail.thread().map_or(Place::Main, Place::Thread)
    }

    fn walk(trail: &Trail, depth: usize, a: &Place, b: &Place) {
        let current = current_place(trail);
        assert_ne!(trail.earlier(), Some(&current));
        if depth == 0 {
            return;
        }
        for next in [a.clone(), b.clone(), Place::Main] {
            walk(&trail.clone().moved(next), depth - 1, a, b);
        }
        let after_surf = match surf_request(trail.earlier()) {
            Ok(SwitchRequest::Main) => trail.clone().moved(Place::Main),
            Ok(SwitchRequest::Thread(name)) => trail.clone().moved(Place::Thread(name)),
            Ok(SwitchRequest::Create(_)) => panic!("surf never creates a thread"),
            Err(_) => trail.clone(),
        };
        if trail.earlier().is_some() {
            assert_eq!(after_surf.earlier(), Some(&current));
        } else {
            assert_eq!(after_surf, *trail);
        }
        walk(&after_surf, depth - 1, a, b);
        let after_refused = trail.clone();
        assert_eq!(after_refused, *trail);
        walk(&after_refused, depth - 1, a, b);
        walk(&trail.clone().dropped_to_main(), depth - 1, a, b);
    }

    #[test]
    fn a_move_remembers_the_old_place() {
        let at_a = Trail::default().moved(place("a"));
        assert_eq!(at_a.thread(), Some(thread("a")));
        assert_eq!(at_a.earlier(), Some(&Place::Main));
        assert_eq!(surf_request(at_a.earlier()), Ok(SwitchRequest::Main));

        let at_b = at_a.moved(place("b"));
        assert_eq!(at_b.thread(), Some(thread("b")));
        assert_eq!(at_b.earlier(), Some(&place("a")));
        assert_eq!(
            surf_request(at_b.earlier()),
            Ok(SwitchRequest::Thread(thread("a")))
        );
    }

    #[test]
    fn a_second_surf_comes_back() {
        let at_b = Trail::default().moved(place("a")).moved(place("b"));
        let first = surf_request(at_b.earlier()).unwrap();
        assert_eq!(first, SwitchRequest::Thread(thread("a")));
        let at_a = at_b.moved(place("a"));
        let second = surf_request(at_a.earlier()).unwrap();
        assert_eq!(second, SwitchRequest::Thread(thread("b")));
        let back = at_a.moved(place("b"));
        assert_eq!(back.thread(), Some(thread("b")));
        assert_eq!(back.earlier(), Some(&place("a")));

        let on_a = Trail::default().moved(place("a"));
        assert_eq!(surf_request(on_a.earlier()), Ok(SwitchRequest::Main));
        let on_main = on_a.moved(Place::Main);
        assert_eq!(
            surf_request(on_main.earlier()),
            Ok(SwitchRequest::Thread(thread("a")))
        );
    }

    #[test]
    fn a_move_to_the_same_place_changes_nothing() {
        let at_b = Trail::default().moved(place("a")).moved(place("b"));
        assert_eq!(at_b.clone().moved(place("b")), at_b);

        let at_main = Trail::new(None, Some(place("a")));
        assert_eq!(at_main.clone().moved(Place::Main), at_main);

        let fresh = Trail::default();
        assert_eq!(fresh.clone().moved(Place::Main), fresh);
    }

    #[test]
    fn closing_skips_the_closed_thread() {
        let trail = Trail::default()
            .moved(place("a"))
            .moved(place("b"))
            .dropped_to_main();
        assert_eq!(trail.thread(), None);
        assert_eq!(trail.earlier(), Some(&place("a")));
        assert_eq!(
            surf_request(trail.earlier()),
            Ok(SwitchRequest::Thread(thread("a")))
        );
    }

    #[test]
    fn closing_the_only_thread_leaves_no_earlier_place() {
        let trail = Trail::default().moved(place("a")).dropped_to_main();
        assert_eq!(trail.thread(), None);
        assert_eq!(trail.earlier(), None);
        assert!(surf_request(trail.earlier()).is_err());
    }

    #[test]
    fn no_earlier_place_is_refused_with_a_hint() {
        let err = surf_request(None).unwrap_err();
        assert_eq!(err, "no earlier thread; /thread switch <name> goes to one.");
        assert_eq!(surf_request(Trail::default().earlier()), Err(err));
    }

    #[test]
    fn a_place_survives_its_text_form() {
        assert_eq!(Place::Main.to_string(), "main");
        assert_eq!(Place::parse(&Place::Main.to_string()), Ok(Place::Main));

        let t1 = place("t1");
        assert_eq!(t1.to_string(), "t1");
        assert_eq!(Place::parse(&t1.to_string()), Ok(t1));

        assert!(Place::parse("").is_err());
        assert!(Place::parse("   ").is_err());
        assert!(Place::parse("a\nb").is_err());
    }

    #[test]
    fn every_order_of_moves_keeps_two_different_places() {
        let a = place("a");
        let b = place("b");
        walk(&Trail::default(), 6, &a, &b);
        assert_eq!(Trail::new(None, Some(Place::Main)).earlier(), None);
        assert_eq!(Trail::new(Some(thread("a")), Some(a)).earlier(), None);
    }

    #[test]
    fn surf_becomes_a_switch_to_the_earlier_place() {
        let surf = Route::Surf {
            line: "/thread surf".to_string(),
        };
        assert_eq!(
            surf.clone().retraced(Some(&Place::Main)),
            Route::Switch {
                parsed: Ok(SwitchRequest::Main),
                line: "/thread surf".to_string(),
            }
        );
        let side = place("side");
        assert_eq!(
            surf.clone().retraced(Some(&side)),
            Route::Switch {
                parsed: Ok(SwitchRequest::Thread(thread("side"))),
                line: "/thread surf".to_string(),
            }
        );
        assert_eq!(
            surf.retraced(None),
            Route::Switch {
                parsed: Err("no earlier thread; /thread switch <name> goes to one.".to_string()),
                line: "/thread surf".to_string(),
            }
        );
    }

    #[test]
    fn other_routes_are_not_retraced() {
        let send = Route::Send("hello".to_string());
        assert_eq!(send.clone().retraced(Some(&Place::Main)), send);
        assert_eq!(send.clone().retraced(None), send);
        let switch = Route::Switch {
            parsed: Ok(SwitchRequest::Thread(thread("a"))),
            line: "/thread switch a".to_string(),
        };
        assert_eq!(switch.clone().retraced(Some(&place("b"))), switch);
    }
}
