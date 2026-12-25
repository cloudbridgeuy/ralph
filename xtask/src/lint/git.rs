use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy)]
pub(super) struct Git<'a> {
    pub(super) dir: &'a Path,
    pub(super) env: &'a [(&'a str, Option<&'a str>)],
}

impl Git<'_> {
    pub(super) fn command(&self) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(self.dir);
        for (name, value) in self.env {
            match value {
                Some(value) => cmd.env(name, value),
                None => cmd.env_remove(name),
            };
        }
        cmd
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::lint) const ISOLATED: &[(&str, Option<&str>)] = &[
        ("GIT_DIR", None),
        ("GIT_WORK_TREE", None),
        ("GIT_INDEX_FILE", None),
        ("GIT_COMMON_DIR", None),
        ("GIT_CONFIG_PARAMETERS", None),
        ("GIT_CONFIG_COUNT", None),
        ("GIT_CONFIG_GLOBAL", Some("/dev/null")),
        ("GIT_CONFIG_NOSYSTEM", Some("1")),
        ("GIT_AUTHOR_NAME", Some("test")),
        ("GIT_AUTHOR_EMAIL", Some("test@example.invalid")),
        ("GIT_COMMITTER_NAME", Some("test")),
        ("GIT_COMMITTER_EMAIL", Some("test@example.invalid")),
    ];

    pub(in crate::lint) fn isolated(dir: &Path) -> Git<'_> {
        Git { dir, env: ISOLATED }
    }

    pub(in crate::lint) fn run(dir: &Path, args: &[&str]) -> String {
        let output = isolated(dir).command().args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}
