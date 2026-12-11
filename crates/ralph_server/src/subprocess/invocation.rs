use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: &'static str,
    pub args: Vec<OsString>,
    pub env: Vec<(&'static str, OsString)>,
    pub cwd: Option<PathBuf>,
}

impl Invocation {
    pub(super) fn command(&self) -> Command {
        let mut command = Command::new(self.program);
        command
            .args(&self.args)
            .envs(self.env.iter().map(|(key, value)| (key, value)));
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        command
    }

    pub(super) fn spawn_error(&self, error: io::Error) -> io::Error {
        io::Error::new(error.kind(), format!("{}: {error}", self.program))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn a_command_gets_each_argument_and_variable_as_written() {
        let invocation = Invocation {
            program: "claude",
            args: vec!["--model".into(), "x; id $(id)".into()],
            env: vec![("RALPH_INBOX", "/a b".into())],
            cwd: None,
        };
        let command = invocation.command();
        assert_eq!(command.get_program(), "claude");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--model", "x; id $(id)"]
        );
        assert_eq!(
            command.get_envs().collect::<Vec<_>>(),
            [(OsStr::new("RALPH_INBOX"), Some(OsStr::new("/a b")))]
        );
    }

    #[test]
    fn a_spawn_error_names_the_program_and_keeps_the_kind() {
        let invocation = Invocation {
            program: "claude",
            args: Vec::new(),
            env: Vec::new(),
            cwd: None,
        };
        let error = invocation.spawn_error(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(error.to_string().starts_with("claude: "), "{error}");
    }

    #[test]
    fn invocation_applies_cwd_without_mutating_env() {
        let invocation = Invocation {
            program: "fx",
            args: vec!["ask".into()],
            env: Vec::new(),
            cwd: Some(PathBuf::from("/tmp/neutral")),
        };
        let command = invocation.command();
        assert_eq!(
            command.get_current_dir(),
            Some(std::path::Path::new("/tmp/neutral"))
        );
        assert_eq!(command.get_envs().count(), 0);
    }
}
