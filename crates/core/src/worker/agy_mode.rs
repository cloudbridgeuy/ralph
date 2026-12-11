use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyMode {
    Default,
    AcceptEdits,
    Auto,
    Plan,
}

const AGY_MODES: [AgyMode; 4] = [
    AgyMode::Default,
    AgyMode::AcceptEdits,
    AgyMode::Auto,
    AgyMode::Plan,
];

impl AgyMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "accept-edits",
            Self::Auto => "auto",
            Self::Plan => "plan",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownAgyMode(String);

impl fmt::Display for UnknownAgyMode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "unknown agy permission mode {:?}; use one of {}",
            self.0,
            AGY_MODES.map(AgyMode::as_str).join(", ")
        )
    }
}

impl std::error::Error for UnknownAgyMode {}

impl FromStr for AgyMode {
    type Err = UnknownAgyMode;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        AGY_MODES
            .into_iter()
            .find(|mode| mode.as_str() == value)
            .ok_or_else(|| UnknownAgyMode(value.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_parses_from_its_own_name_only() {
        for mode in AGY_MODES {
            assert_eq!(mode.as_str().parse(), Ok(mode));
        }
        for value in [
            "",
            "Auto",
            "auto ",
            "acceptEdits",
            "bypassPermissions",
            "yolo",
            "auto; id",
        ] {
            assert!(value.parse::<AgyMode>().is_err(), "{value}");
        }
    }
}
