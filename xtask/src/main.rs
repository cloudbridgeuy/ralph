//! See <https://github.com/matklad/cargo-xtask/>
//!
//! This binary defines various auxiliary build commands, which are not
//! expressible with just `cargo`.
//!
//! The binary is integrated into the `cargo` command line by using an
//! alias in `.cargo/config`.

use clap::Parser;

mod bench;
mod catalogue;
mod docs_page;
mod lint;
mod prelude;
mod release;
mod shots;

/// Development tasks for the ralph repository
#[derive(Debug, Parser)]
#[command(name = "xtask")]
#[command(about = "Development tasks for ralph", long_about = None)]
struct Cli {
    #[command(flatten)]
    global: Global,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, clap::Args)]
pub struct Global {
    /// Silence the command output
    #[clap(long, global = true)]
    pub silent: bool,

    /// Enable verbose output
    #[clap(long, global = true)]
    pub verbose: bool,
}

impl Global {
    pub fn is_silent(&self) -> bool {
        self.silent
    }

    pub fn is_verbose(&self) -> bool {
        self.verbose
    }
}

#[derive(Debug, clap::Subcommand)]
enum Commands {
    /// Benchmark chat-memory reads with and without the archive indexes
    BenchMemory(bench::BenchMemoryCommand),

    /// Derive the web catalogue fixture from a copy of a chat store
    Catalogue(catalogue::CatalogueCommand),

    /// Write the generated slash-command reference page
    Docs(docs_page::DocsCommand),

    /// Code quality checks and git hooks management
    Lint(lint::LintCommand),

    /// Prepare a release commit and tag
    Release(release::ReleaseCommand),

    /// Screenshot-check the ralph web UI
    Shots(shots::ShotsCommand),
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Commands::BenchMemory(bench_cmd) => {
            bench::run(bench_cmd)?;
        }
        Commands::Catalogue(catalogue_cmd) => {
            catalogue::run(catalogue_cmd)?;
        }
        Commands::Docs(docs_cmd) => {
            docs_page::run(docs_cmd)?;
        }
        Commands::Lint(lint_cmd) => {
            lint::run(lint_cmd, cli.global).await?;
        }
        Commands::Release(release_cmd) => {
            release::run(release_cmd, cli.global).await?;
        }
        Commands::Shots(shots_cmd) => {
            shots::run(shots_cmd)?;
        }
    }

    Ok(())
}
