use crate::chat_status::Route;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runs {
    Command,
    OwnFrame,
    Turn,
    Client,
    Refused,
}

pub fn runs(_route: &Route) -> Runs {
    Runs::Refused
}

#[cfg(test)]
mod tests;
