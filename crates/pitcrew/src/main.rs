//! The `pitcrew` command-line program.

use std::io::Write as _;

use clap::{Parser, Subcommand, ValueEnum};
use pitcrew_core::{Config, TaskCard};

#[derive(Parser)]
#[command(version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the JSON Schema of a pitcrew file format.
    Schema {
        /// Which format.
        what: Format,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    /// A task card.
    Card,
    /// `pitcrew.toml`.
    Config,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Schema { what } => {
            let schema = match what {
                Format::Card => schemars::schema_for!(TaskCard),
                Format::Config => schemars::schema_for!(Config),
            };
            writeln!(
                std::io::stdout(),
                "{}",
                serde_json::to_string_pretty(&schema)?
            )?;
        }
    }
    Ok(())
}
