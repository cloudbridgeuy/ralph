use crate::prelude::*;
use clap::builder::TypedValueParser;
use error::Result;
use git::Git;
use std::ffi::OsString;
use std::io::BufRead;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod book;
mod colour;
mod deps;
mod docs;
pub mod error;
mod git;
mod hooks;
mod install;
mod purity;
mod typos;
mod web_colour;
#[cfg(test)]
mod web_colour_corpus;
mod web_colour_names;
mod web_colour_scan;

/// Code quality checks and git hooks management
#[derive(Debug, clap::Parser)]
#[command(
    long_about = "Run code quality checks including formatting, compilation, linting, and dependency audits.

This command runs the following checks in order:

Rust checks:
1. cargo fmt - Code formatting (auto-fix with --fix)
2. cargo check - Compilation check
3. cargo clippy - Linting with all warnings treated as errors
4. cargo test - Run all tests including doctests
5. cargo rail unify --check - Dependency unification, unused deps, dead features
6. File length check - Ensures no .rs file exceeds 1000 lines
7. Raw colour check - Ensures no colour SGR escapes outside the ansi module
8. Server deps check - Ensures ralph_server pulls no terminal crates
9. Web colour check - Ensures web assets use only var(--r-*) colours and primitive elements
10. Workspace deps check - Ensures no workspace crate pulls serial_test
11. core_is_pure - Ensures ralph_core pulls no tokio or reqwest and uses no std::fs, std::process or std::env (split_paths excepted)
12. doc_index_complete - Ensures CLAUDE.md links every docs/context/*.md
13. docs_paths_exist - Ensures backticked crates/, xtask/ and docs/ paths in agent docs exist
14. docs_symbols_exist - Ensures backticked fn() and CONST names in agent docs appear in crates/ or xtask/
15. typos - Spelling check with the typos version that CI pins

When used with --install-hooks, this command also manages git pre-commit hooks that
run these same checks automatically before each commit.

The pre-commit hook will:
- Only check staged Rust files by default
- Auto-fix formatting issues and re-stage files
- Refuse to commit, changing nothing, if formatting is needed and a staged file has unstaged changes
- Block commits if checks fail
- Support --force flag to check all files"
)]
pub struct LintCommand {
    /// Auto-fix issues when possible (applies to fmt and clippy)
    #[arg(long)]
    pub fix: bool,

    /// Check all files instead of just staged files (for hooks)
    #[arg(long)]
    pub force: bool,

    /// Only check staged files (used by git hooks)
    #[arg(long, hide = true)]
    pub staged_only: bool,

    /// Install git pre-commit hooks
    #[arg(long, conflicts_with_all = &["uninstall_hooks", "hooks_status", "test_hooks"])]
    pub install_hooks: bool,

    /// Uninstall git pre-commit hooks
    #[arg(long, conflicts_with_all = &["install_hooks", "hooks_status", "test_hooks"])]
    pub uninstall_hooks: bool,

    /// Show git hooks installation status
    #[arg(long, conflicts_with_all = &["install_hooks", "uninstall_hooks", "test_hooks"])]
    pub hooks_status: bool,

    /// Test installed git hooks
    #[arg(long, conflicts_with_all = &["install_hooks", "uninstall_hooks", "hooks_status"])]
    pub test_hooks: bool,

    #[arg(
        long,
        value_name = "DIR",
        help = "Build directory for cargo check, clippy and test"
    )]
    pub target_dir: Option<PathBuf>,

    #[arg(
        long = "skip-tests",
        action = clap::ArgAction::SetTrue,
        value_parser = clap::builder::BoolValueParser::new().map(|skip| if skip { TestChoice::Skip } else { TestChoice::Run }),
        help = "Skip tests only immediately after cargo test --workspace --no-fail-fast passed on the same tree"
    )]
    tests: TestChoice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestChoice {
    Run,
    Skip,
}

fn summary(all_passed: bool, tests: TestChoice) -> &'static str {
    match (all_passed, tests) {
        (true, TestChoice::Run) => "All checks passed!",
        (true, TestChoice::Skip) => "Checks passed. Tests skipped",
        (false, TestChoice::Run) => "Some checks failed",
        (false, TestChoice::Skip) => "Some checks failed. Tests skipped",
    }
}

pub async fn run(command: LintCommand, global: crate::Global) -> Result<()> {
    // Handle hooks management commands
    if command.install_hooks {
        return hooks::install_hooks(&global).await;
    }

    if command.uninstall_hooks {
        return hooks::uninstall_hooks(&global).await;
    }

    if command.hooks_status {
        return hooks::show_status().await;
    }

    if command.test_hooks {
        return hooks::test_hooks().await;
    }

    // Run lint checks
    run_lint_checks(&command, &global).await
}

async fn run_lint_checks(command: &LintCommand, global: &crate::Global) -> Result<()> {
    use error::require_command;

    let tests = command.tests;

    require_command("cargo", "Required for Rust development: https://rustup.rs/")?;
    require_command(
        "cargo-rail",
        "Required for dependency unification: cargo install cargo-rail or cargo binstall cargo-rail",
    )?;

    if !global.is_silent() {
        aprintln!("{}", p_b("Running code quality checks..."));
        aprintln!();
    }

    let mut all_passed = true;

    if !run_cargo_fmt(command, global).await? {
        all_passed = false;
    }

    let target_dir = command.target_dir.as_deref();

    if !run_cargo_check(global, target_dir).await? {
        all_passed = false;
    }

    if !run_cargo_clippy(global, target_dir).await? {
        all_passed = false;
    }

    if tests == TestChoice::Run && !run_cargo_test(global, target_dir).await? {
        all_passed = false;
    }

    if !run_cargo_rail_unify(global).await? {
        all_passed = false;
    }

    if !run_file_length_check(global).await? {
        all_passed = false;
    }

    if !colour::run_raw_colour_check(global).await? {
        all_passed = false;
    }

    if !web_colour::run_web_colour_check(global).await? {
        all_passed = false;
    }

    if !install::run_install_lock_check(global).await? {
        all_passed = false;
    }

    if !deps::run_server_deps_check(global).await? {
        all_passed = false;
    }

    if !deps::run_workspace_deps_check(global).await? {
        all_passed = false;
    }

    if !purity::run_core_is_pure_check(global).await? {
        all_passed = false;
    }

    if !docs::run_doc_checks(global).await? {
        all_passed = false;
    }

    if !typos::run_typos_check(global).await? {
        all_passed = false;
    }

    aprintln!();
    if all_passed {
        aprintln!("{} {}", p_g("✅"), p_g(summary(true, tests)));
        Ok(())
    } else {
        aprintln!("{} {}", p_r("❌"), p_r(summary(false, tests)));
        aprintln!();
        if !global.is_silent() {
            aprintln!("{}", p_b("Quick fixes:"));
            aprintln!("  • {} - Format code", p_c("cargo xtask lint --fix"));
            aprintln!("  • {} - Auto-fix clippy issues", p_c("cargo clippy --fix"));
            aprintln!("  • {} - Check compilation", p_c("cargo check"));
            aprintln!("  • {} - Fix dependency issues", p_c("cargo rail unify"));
        }
        Err(error::LintError::ChecksFailed)?
    }
}

async fn run_cargo_fmt(command: &LintCommand, global: &crate::Global) -> Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Running cargo fmt..."));
    }

    // First check if formatting is needed
    let check_output = tokio::process::Command::new("cargo")
        .args(["fmt", "--check"])
        .output()
        .await?;

    if check_output.status.success() {
        if !global.is_silent() {
            aprintln!("{} {}", p_g("✅"), "Code formatting is correct");
        }
        return Ok(true);
    }

    // If --fix is enabled or we're in staged_only mode, auto-fix
    if command.fix || command.staged_only {
        if global.is_verbose() {
            aprintln!(
                "{} {}",
                p_y("⚠️"),
                "Code formatting issues found. Auto-fixing..."
            );
        }

        let mut format = tokio::process::Command::new("cargo");
        format.arg("fmt");

        let outcome = if command.staged_only {
            let repository = Git {
                dir: Path::new("."),
                env: &[],
            };
            format_and_restage(repository, format, global).await?
        } else if format.status().await?.success() {
            FormatOutcome::Formatted
        } else {
            FormatOutcome::Failed
        };

        match outcome {
            FormatOutcome::Formatted => {
                if !global.is_silent() {
                    let done = if command.staged_only {
                        "Code formatted and re-staged"
                    } else {
                        "Code formatted"
                    };
                    aprintln!("{} {}", p_g("✅"), done);
                }
                Ok(true)
            }
            FormatOutcome::Failed => {
                aprintln!("{} {}", p_r("❌"), "cargo fmt failed");
                Ok(false)
            }
            FormatOutcome::Refused(files) => {
                aprintln!(
                    "{} {}",
                    p_r("❌"),
                    "Code needs formatting, but these staged files also have unstaged changes:"
                );
                for file in &files {
                    aprintln!("  {}", p_r(file));
                }
                aprintln!("Run cargo fmt, stage what you want to commit, and commit again");
                Ok(false)
            }
        }
    } else {
        aprintln!(
            "{} {}",
            p_r("❌"),
            "Code formatting check failed. Run with --fix to auto-format"
        );
        Ok(false)
    }
}

fn target_dir_args(target_dir: Option<&Path>) -> Vec<OsString> {
    target_dir
        .map(|dir| vec![OsString::from("--target-dir"), dir.into()])
        .unwrap_or_default()
}

async fn run_cargo_check(global: &crate::Global, target_dir: Option<&Path>) -> Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Running cargo check..."));
    }

    let mut cmd = tokio::process::Command::new("cargo");
    cmd.args(["check", "--all-targets"]);
    cmd.args(target_dir_args(target_dir));

    if !global.is_verbose() {
        cmd.arg("--quiet");
    }

    let status = cmd.status().await?;

    if status.success() {
        if !global.is_silent() {
            aprintln!("{} {}", p_g("✅"), "Cargo check passed");
        }
        Ok(true)
    } else {
        aprintln!("{} {}", p_r("❌"), "Cargo check failed");
        aprintln!("{}", p_r("Please fix compilation errors before proceeding"));
        Ok(false)
    }
}

async fn run_cargo_clippy(global: &crate::Global, target_dir: Option<&Path>) -> Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Running cargo clippy..."));
    }

    let mut cmd = tokio::process::Command::new("cargo");
    cmd.args(["clippy", "--all-targets"]);
    cmd.args(target_dir_args(target_dir));

    if !global.is_verbose() {
        cmd.arg("--quiet");
    }

    cmd.args(["--", "-D", "warnings"]);

    let status = cmd.status().await?;

    if status.success() {
        if !global.is_silent() {
            aprintln!("{} {}", p_g("✅"), "Clippy checks passed");
        }
        Ok(true)
    } else {
        aprintln!("{} {}", p_r("❌"), "Clippy checks failed");
        aprintln!("{}", p_r("Please fix clippy warnings before proceeding"));
        if !global.is_silent() {
            aprintln!(
                "{} Run {} to auto-fix some issues",
                p_b("Tip:"),
                p_c("cargo clippy --fix")
            );
        }
        Ok(false)
    }
}

const GIT_ENV_SCRUBBED: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
];

fn test_command(verbose: bool, target_dir: Option<&Path>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("cargo");
    cmd.args(["test", "--all-targets", "--no-fail-fast"]);
    cmd.args(target_dir_args(target_dir));

    if !verbose {
        cmd.arg("--quiet");
    }

    for name in GIT_ENV_SCRUBBED {
        cmd.env_remove(name);
    }

    cmd
}

async fn run_cargo_test(global: &crate::Global, target_dir: Option<&Path>) -> Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Running cargo test..."));
    }

    let status = test_command(global.is_verbose(), target_dir)
        .status()
        .await?;

    if status.success() {
        if !global.is_silent() {
            aprintln!("{} {}", p_g("✅"), "All tests passed");
        }
        Ok(true)
    } else {
        aprintln!("{} {}", p_r("❌"), "Tests failed");
        aprintln!("{}", p_r("Please fix failing tests before proceeding"));
        Ok(false)
    }
}

async fn run_cargo_rail_unify(global: &crate::Global) -> Result<bool> {
    if !global.is_silent() {
        aprintln!(
            "{} {}",
            p_b("🔧"),
            p_b("Running cargo rail unify --check...")
        );
    }

    let output = tokio::process::Command::new("cargo")
        .args(["rail", "unify", "--check"])
        .output()
        .await?;

    // Exit code 0 means no drift, exit code 1 means issues found
    if output.status.success() {
        if !global.is_silent() {
            aprintln!("{} {}", p_g("✅"), "Dependency unification check passed");
        }
        Ok(true)
    } else {
        aprintln!("{} {}", p_r("❌"), "Dependency unification check failed");
        aprintln!(
            "{}",
            p_r("Run 'cargo rail unify' to auto-fix dependency issues")
        );
        // Show the actual output if verbose
        if global.is_verbose() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stdout.is_empty() {
                aprintln!("Output: {}", stdout);
            }
            if !stderr.is_empty() {
                aprintln!("Errors: {}", stderr);
            }
        }
        Ok(false)
    }
}

enum FormatOutcome {
    Formatted,
    Failed,
    Refused(Vec<String>),
}

async fn format_and_restage(
    repository: Git<'_>,
    mut format: tokio::process::Command,
    global: &crate::Global,
) -> Result<FormatOutcome> {
    let staged = rust_files(
        repository,
        &["diff", "--cached", "--name-only", "--diff-filter=ACM"],
    )
    .await?;
    let unstaged = rust_files(repository, &["diff", "--name-only"]).await?;
    let partial: Vec<String> = staged
        .iter()
        .filter(|file| unstaged.contains(file))
        .cloned()
        .collect();

    if !partial.is_empty() {
        return Ok(FormatOutcome::Refused(partial));
    }

    if !format.status().await?.success() {
        return Ok(FormatOutcome::Failed);
    }

    restage(repository, &staged, global).await?;
    Ok(FormatOutcome::Formatted)
}

async fn rust_files(repository: Git<'_>, args: &[&str]) -> Result<Vec<String>> {
    let output = tokio::process::Command::from(repository.command())
        .args(args)
        .output()
        .await?;

    if !output.status.success() {
        Err(std::io::Error::other(format!(
            "git {} failed",
            args.join(" ")
        )))?;
    }

    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.ends_with(".rs"))
        .map(str::to_string)
        .collect())
}

async fn restage(repository: Git<'_>, files: &[String], global: &crate::Global) -> Result<()> {
    if !files.is_empty() {
        let mut cmd = tokio::process::Command::from(repository.command());
        cmd.arg("add");
        cmd.args(files);
        cmd.status().await?;

        if global.is_verbose() {
            aprintln!("{} Re-staged {} Rust files", p_b("Info:"), files.len());
        }
    }

    Ok(())
}

/// Maximum allowed lines per Rust file
const MAX_FILE_LINES: usize = 1000;

/// File path with its line count (for violations)
type FileLineCount = (String, usize);

/// File path with the I/O error that occurred
type FileError = (String, std::io::Error);

/// Pure function: Find files that exceed the maximum line count.
/// Separates business logic from I/O per Functional Core pattern.
fn find_file_length_violations(
    file_paths: &[&str],
    max_lines: usize,
) -> (Vec<FileLineCount>, Vec<FileError>) {
    let mut violations = Vec::new();
    let mut errors = Vec::new();

    for &path in file_paths {
        match std::fs::File::open(path) {
            Ok(file) => {
                let line_count = std::io::BufReader::new(file).lines().count();
                if line_count > max_lines {
                    violations.push((path.to_string(), line_count));
                }
            }
            Err(e) => {
                errors.push((path.to_string(), e));
            }
        }
    }

    (violations, errors)
}

async fn run_file_length_check(global: &crate::Global) -> Result<bool> {
    if !global.is_silent() {
        aprintln!("{} {}", p_b("🔧"), p_b("Checking file lengths..."));
    }

    // Find all .rs files in the workspace
    let output = tokio::process::Command::new("git")
        .args(["ls-files", "*.rs", "**/*.rs", ":(exclude)vendor/**"])
        .output()
        .await?;

    if !output.status.success() {
        aprintln!("{} Failed to list Rust files", p_r("❌"));
        return Ok(false);
    }

    let files_output = String::from_utf8_lossy(&output.stdout);
    let file_paths: Vec<&str> = files_output.lines().filter(|l| !l.is_empty()).collect();

    let (violations, errors) = find_file_length_violations(&file_paths, MAX_FILE_LINES);

    // Log skipped files in verbose mode
    if global.is_verbose() {
        for (path, err) in &errors {
            aprintln!("{} Skipping {}: {}", p_y("⚠️"), path, err);
        }
    }

    if violations.is_empty() {
        if !global.is_silent() {
            aprintln!(
                "{} {}",
                p_g("✅"),
                format!("All files under {} lines", MAX_FILE_LINES)
            );
        }
        Ok(true)
    } else {
        aprintln!(
            "{} {} file(s) exceed {} lines:",
            p_r("❌"),
            violations.len(),
            MAX_FILE_LINES
        );
        for (path, count) in &violations {
            aprintln!("  {} ({} lines)", p_r(path), count);
        }
        if !global.is_silent() {
            aprintln!();
            aprintln!(
                "{} Consider splitting large files into modules",
                p_b("Tip:")
            );
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::ffi::OsStr;

    #[test]
    fn accepts_skip_tests() {
        assert!(LintCommand::try_parse_from(["lint", "--skip-tests"]).is_ok());
    }

    #[test]
    fn test_choice_defaults_to_run_and_skips_when_requested() {
        assert_eq!(LintCommand::parse_from(["lint"]).tests, TestChoice::Run);
        assert_eq!(
            LintCommand::parse_from(["lint", "--skip-tests"]).tests,
            TestChoice::Skip
        );
    }

    #[test]
    fn summary_reports_skipped_tests() {
        assert_eq!(
            summary(true, TestChoice::Skip),
            "Checks passed. Tests skipped"
        );
        assert_eq!(
            summary(false, TestChoice::Skip),
            "Some checks failed. Tests skipped"
        );
    }

    #[tokio::test]
    async fn an_unstaged_hunk_is_never_staged() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let file = dir.join("b.rs");
        git::tests::run(dir, &["init", "-q"]);
        std::fs::write(
            &file,
            "one\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\ntwo\n",
        )
        .unwrap();
        git::tests::run(dir, &["add", "b.rs"]);
        git::tests::run(dir, &["commit", "-qm", "base"]);
        std::fs::write(
            &file,
            "STAGED\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\ntwo\n",
        )
        .unwrap();
        git::tests::run(dir, &["add", "b.rs"]);
        std::fs::write(
            &file,
            "STAGED\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nkeep\nUNSTAGED\n",
        )
        .unwrap();
        let global = crate::Global {
            silent: true,
            verbose: false,
        };

        format_and_restage(
            git::tests::isolated(dir),
            tokio::process::Command::new("true"),
            &global,
        )
        .await
        .unwrap();

        let staged = git::tests::run(dir, &["show", ":b.rs"]);
        assert!(!staged.contains("UNSTAGED"), "staged content:\n{staged}");
        assert!(staged.contains("STAGED"), "staged content:\n{staged}");
    }

    fn args_of(cmd: &tokio::process::Command) -> Vec<String> {
        cmd.as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn target_dir_reaches_the_cargo_arguments() {
        assert_eq!(
            args_of(&test_command(true, Some(Path::new("/tmp/build")))),
            [
                "test",
                "--all-targets",
                "--no-fail-fast",
                "--target-dir",
                "/tmp/build"
            ]
        );
    }

    #[test]
    fn test_command_removes_git_env() {
        let cmd = test_command(false, None);
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        let expected = [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
        ];
        for name in expected {
            assert!(
                envs.contains(&(OsStr::new(name), None)),
                "{name} not removed"
            );
        }
    }

    #[test]
    fn test_command_verbose_omits_quiet() {
        assert_eq!(
            args_of(&test_command(true, None)),
            ["test", "--all-targets", "--no-fail-fast"]
        );
    }

    #[test]
    fn test_command_quiet_when_not_verbose() {
        assert_eq!(
            args_of(&test_command(false, None)),
            ["test", "--all-targets", "--no-fail-fast", "--quiet"]
        );
    }
}
