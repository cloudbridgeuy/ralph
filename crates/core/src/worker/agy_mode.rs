use super::PermissionMode;
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyMode {
    Default,
    AcceptEdits,
    Auto,
    Plan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgyLaunchMode {
    Interactive(AgyMode),
    Yolo,
}

impl AgyLaunchMode {
    pub const fn process_permissions(self) -> PermissionMode {
        match self {
            Self::Interactive(_) => PermissionMode::Ask,
            Self::Yolo => PermissionMode::Yolo,
        }
    }

    pub const fn session_mode(self) -> Option<AgyMode> {
        match self {
            Self::Interactive(mode) => Some(mode),
            Self::Yolo => None,
        }
    }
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

    #[test]
    fn agy_launch_mode_maps_process_permissions_and_session_mode() {
        for mode in AGY_MODES {
            let launch = AgyLaunchMode::Interactive(mode);
            assert_eq!(launch.process_permissions(), PermissionMode::Ask);
            assert_eq!(launch.session_mode(), Some(mode));
        }
        assert_eq!(
            AgyLaunchMode::Yolo.process_permissions(),
            PermissionMode::Yolo
        );
        assert_eq!(AgyLaunchMode::Yolo.session_mode(), None);
    }
}
