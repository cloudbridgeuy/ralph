use serde::{Deserialize, Serialize};

use crate::chat_thread::{AutoMode, ThreadId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Consent {
    Yes,
    No,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRefusal {
    Closing,
    Newer,
    NoneWaiting,
    Busy,
    NotOpen,
    AlreadyOpen,
    NotRunning,
}

impl SessionRefusal {
    pub fn line(self, subject: &impl std::fmt::Display) -> String {
        let state = match self {
            SessionRefusal::Closing => "is closing",
            SessionRefusal::Newer => "has a newer close",
            SessionRefusal::NoneWaiting => "has no close waiting",
            SessionRefusal::Busy => "is busy",
            SessionRefusal::NotOpen => "is not open",
            SessionRefusal::AlreadyOpen => "is already open",
            SessionRefusal::NotRunning => "is not running a turn",
        };
        format!("{subject} {state}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub name: ThreadId,
    pub auto: AutoMode,
    pub id: CloseId,
}

#[derive(Debug)]
enum Closing {
    Gating,
    Offered(Offer),
    Settling,
}

#[derive(Debug, Default)]
pub(crate) struct Closes {
    next: u64,
    open: Vec<(ThreadId, Closing)>,
}

impl Closes {
    pub(crate) fn reserve(&mut self, name: &ThreadId) -> Result<(), SessionRefusal> {
        match self.closing(name) {
            true => Err(SessionRefusal::Closing),
            false => {
                self.open.push((name.clone(), Closing::Gating));
                Ok(())
            }
        }
    }

    pub(crate) fn release(&mut self, name: &ThreadId) {
        self.open.retain(|(held, _)| held != name);
    }

    pub(crate) fn offer(&mut self, name: ThreadId, auto: AutoMode) -> Option<Offer> {
        let entry = self.open.iter_mut().find(|(held, _)| *held == name)?;
        match entry.1 {
            Closing::Gating => {
                self.next += 1;
                let offer = Offer {
                    name,
                    auto,
                    id: CloseId(self.next),
                };
                entry.1 = Closing::Offered(offer.clone());
                Some(offer)
            }
            _ => None,
        }
    }

    pub(crate) fn consent(
        &mut self,
        name: &ThreadId,
        id: CloseId,
    ) -> Result<Offer, SessionRefusal> {
        let entry = self
            .open
            .iter_mut()
            .find(|(held, _)| held == name)
            .ok_or(SessionRefusal::NoneWaiting)?;
        match &entry.1 {
            Closing::Offered(offer) if offer.id == id => {
                let offer = offer.clone();
                entry.1 = Closing::Settling;
                Ok(offer)
            }
            Closing::Offered(_) => Err(SessionRefusal::Newer),
            _ => Err(SessionRefusal::NoneWaiting),
        }
    }

    pub(crate) fn withdraw(&mut self, name: &ThreadId) -> Result<(), SessionRefusal> {
        match self.open.iter().find(|(held, _)| held == name) {
            Some((_, Closing::Offered(_))) | None => {
                self.release(name);
                Ok(())
            }
            Some(_) => Err(SessionRefusal::Closing),
        }
    }

    pub(crate) fn closing(&self, name: &ThreadId) -> bool {
        self.open.iter().any(|(held, _)| held == name)
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.open
            .iter()
            .any(|(_, closing)| !matches!(closing, Closing::Offered(_)))
    }
}
