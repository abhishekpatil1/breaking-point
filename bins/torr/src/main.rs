//! Torr CLI entrypoint.

#![forbid(unsafe_code)]

mod cmd;
mod tui;

use std::process::ExitCode;

use clap::{Parser, Subcommand};
use torr_expr::ExprError;
use torr_load::LoadError;
use torr_spec::SpecError;

#[derive(Parser, Debug)]
#[command(
    name = "torr",
    version,
    about = "Open-source API testing & load workbench"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Send a single ad-hoc HTTP request and print status, latency, and response body.
    Send(cmd::send::SendArgs),
    /// Execute a declarative `.req.yaml` or `.flow.yaml` file and verify assertions.
    Run(cmd::run::RunArgs),
    /// Run a load test against a `.req.yaml` or `.load.yaml` specification.
    Load(cmd::load::LoadArgs),
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Command::Send(args) => match cmd::send::execute(&args).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("error: {err:#}");
                ExitCode::from(12)
            }
        },
        Command::Run(args) => match cmd::run::execute(&args).await {
            Ok(outcome) if outcome.passed => ExitCode::SUCCESS,
            Ok(_) => ExitCode::from(1),
            Err(err) => {
                let code = if err.chain().any(|cause| {
                    cause.is::<SpecError>()
                        || matches!(
                            cause.downcast_ref::<ExprError>(),
                            Some(ExprError::Compile { .. })
                        )
                }) {
                    10
                } else {
                    12
                };
                eprintln!("error: {err:#}");
                ExitCode::from(code)
            }
        },
        Command::Load(args) => match cmd::load::execute(&args).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                let code = if err.chain().any(|cause| {
                    cause.is::<SpecError>()
                        || matches!(
                            cause.downcast_ref::<LoadError>(),
                            Some(LoadError::RequestBuild(_))
                        )
                }) {
                    10
                } else {
                    12
                };
                eprintln!("error: {err:#}");
                ExitCode::from(code)
            }
        },
    }
}
