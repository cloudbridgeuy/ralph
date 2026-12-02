use serde::{Deserialize, Serialize};

use crate::chat_thread::{AutoMode, ThreadId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloseId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Consent {
    Yes,
    No,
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
    pub(crate) fn reserve(&mut self, name: &ThreadId) -> Result<(), String> {
        match self.closing(name) {
            true => Err(closing_refusal(name)),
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

    pub(crate) fn consent(&mut self, name: &ThreadId, id: CloseId) -> Result<Offer, String> {
        let entry = self
            .open
            .iter_mut()
            .find(|(held, _)| held == name)
            .ok_or_else(|| format!("thread {name} has no close waiting"))?;
        match &entry.1 {
            Closing::Offered(offer) if offer.id == id => {
                let offer = offer.clone();
                entry.1 = Closing::Settling;
                Ok(offer)
            }
            Closing::Offered(_) => Err(format!("thread {name} has a newer close")),
            _ => Err(format!("thread {name} has no close waiting")),
        }
    }

    pub(crate) fn withdraw(&mut self, name: &ThreadId) -> Result<(), String> {
        match self.open.iter().find(|(held, _)| held == name) {
            Some((_, Closing::Offered(_))) | None => {
                self.release(name);
                Ok(())
            }
            Some(_) => Err(closing_refusal(name)),
        }
    }

    pub(crate) fn closing(&self, name: &ThreadId) -> bool {
        self.open.iter().any(|(held, _)| held == name)
    }

    #[allow(dead_code, reason = "wired by the settle-hold commit")]
    pub(crate) fn in_flight(&self) -> bool {
        self.open
            .iter()
            .any(|(_, closing)| !matches!(closing, Closing::Offered(_)))
    }
}

fn closing_refusal(name: &ThreadId) -> String {
    format!("thread {name} is closing")
}
