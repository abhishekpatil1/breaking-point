//! Standalone CLI binary for running the Torr latency calibration target server.

#![forbid(unsafe_code)]

use std::error::Error;
use std::net::SocketAddr;

use clap::Parser;
use torr_testbench::{TestbenchConfig, spawn};

#[derive(Parser, Debug)]
#[command(
    name = "torr-testbench",
    version,
    about = "Deterministic latency and periodic stall HTTP server for Torr calibration"
)]
struct Args {
    /// Socket address to bind.
    #[arg(long, default_value = "127.0.0.1:9876")]
    bind: SocketAddr,
    /// Baseline per-request latency (e.g. `5ms`).
    #[arg(long = "base-latency", default_value = "5ms")]
    base_latency: String,
    /// Interval between stop-the-world stalls (e.g. `2s`).
    #[arg(long = "stall-every", default_value = "2s")]
    stall_every: String,
    /// Duration of each periodic stall (e.g. `200ms`).
    #[arg(long = "stall-duration", default_value = "200ms")]
    stall_duration: String,
    /// Disable periodic stall injection and serve steady `base-latency`.
    #[arg(long = "no-stalls")]
    no_stalls: bool,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args = Args::parse();
    let base_latency = humantime::parse_duration(args.base_latency.trim())?;
    let stall_duration = humantime::parse_duration(args.stall_duration.trim())?;
    let stall_every = if args.no_stalls {
        None
    } else {
        Some(humantime::parse_duration(args.stall_every.trim())?)
    };

    let handle = spawn(TestbenchConfig {
        bind_addr: args.bind,
        base_latency,
        stall_every,
        stall_duration,
    })
    .await?;

    println!(
        "torr-testbench listening on {} (base_latency={:?}, stall_every={:?}, stall_duration={:?})",
        handle.addr(),
        base_latency,
        stall_every,
        stall_duration
    );

    tokio::signal::ctrl_c().await?;
    handle.shutdown().await;
    Ok(())
}
