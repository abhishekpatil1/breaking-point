//! Load testing CLI command (`torr load`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::Args;
use tokio_util::sync::CancellationToken;
use torr_load::{ClosedLoopConfig, run_closed_loop};
use torr_metrics::LoadSummary;
use torr_spec::{ExecutorSpec, find_workspace_root, load_load_spec};

use crate::cmd::run::resolve_request_file;

const DEFAULT_VUS: u32 = 1;
const DEFAULT_DURATION: Duration = Duration::from_secs(5);
const DEFAULT_GRACEFUL_STOP: Duration = Duration::from_secs(2);

/// Arguments for the `torr load` subcommand.
#[derive(Debug, Clone, Args)]
pub struct LoadArgs {
    /// Path to a `.req.yaml` or `.load.yaml` file.
    pub file: PathBuf,
    /// Number of concurrent virtual users (closed-loop).
    #[arg(long)]
    pub vus: Option<u32>,
    /// Test duration (e.g. `10s`, `1m`).
    #[arg(long)]
    pub duration: Option<String>,
    /// Target environment name (loads `environments/<name>.env.yaml`).
    #[arg(short = 'e', long = "env")]
    pub env: Option<String>,
    /// Variable override in `KEY=VALUE` format (repeatable, highest precedence).
    #[arg(long = "var", value_name = "KEY=VALUE")]
    pub vars: Vec<String>,
    /// Emit machine-readable JSON output.
    #[arg(long)]
    pub json: bool,
}

/// Executes a load test from a `.req.yaml` or `.load.yaml` specification.
pub async fn execute(args: &LoadArgs) -> Result<()> {
    let cli_duration = match &args.duration {
        Some(raw) => Some(
            humantime::parse_duration(raw.trim())
                .with_context(|| format!("invalid --duration '{raw}'"))?,
        ),
        None => None,
    };

    let (resolved, config, profile_name) = if is_load_spec_path(&args.file) {
        let load_spec = load_load_spec(&args.file)?;
        let scenario = load_spec
            .scenarios
            .values()
            .next()
            .context("load spec contains no scenarios")?;
        let req_path = resolve_scenario_path(&args.file, &scenario.run);
        let env_name = args.env.as_deref().or(load_spec.environment.as_deref());
        let (resolved, _) = resolve_request_file(&req_path, env_name, &args.vars)?;

        let config = match load_spec.executor {
            ExecutorSpec::ConstantVus {
                vus,
                duration,
                graceful_stop,
            } => ClosedLoopConfig {
                vus: args.vus.unwrap_or(vus),
                duration: cli_duration.unwrap_or_else(|| duration.as_std()),
                graceful_stop: graceful_stop.map_or(DEFAULT_GRACEFUL_STOP, |d| d.as_std()),
            },
            ExecutorSpec::ConstantArrivalRate { .. } => {
                bail!("open-loop constant-arrival-rate profiles require Stage 4 support")
            }
        };

        (resolved, config, load_spec.name)
    } else {
        let (resolved, _) = resolve_request_file(&args.file, args.env.as_deref(), &args.vars)?;
        let config = ClosedLoopConfig {
            vus: args.vus.unwrap_or(DEFAULT_VUS),
            duration: cli_duration.unwrap_or(DEFAULT_DURATION),
            graceful_stop: DEFAULT_GRACEFUL_STOP,
        };
        let name = resolved.name.clone();
        (resolved, config, name)
    };

    let cancel = CancellationToken::new();
    let ctrl_c_cancel = cancel.clone();
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c_cancel.cancel();
        }
    });

    let summary = run_closed_loop(Arc::new(resolved), config, cancel).await?;
    signal_task.abort();

    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print_summary(&profile_name, config.vus, &summary);
    }

    Ok(())
}

fn is_load_spec_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.ends_with(".load.yaml") || text.ends_with(".load.yml")
}

fn resolve_scenario_path(load_file: &Path, scenario_run: &Path) -> PathBuf {
    if scenario_run.is_absolute() {
        return scenario_run.to_path_buf();
    }
    if let Some(parent) = load_file.parent() {
        let relative = parent.join(scenario_run);
        if relative.is_file() {
            return relative;
        }
    }
    if let Some(root) = find_workspace_root(load_file) {
        let from_root = root.join(scenario_run);
        if from_root.is_file() {
            return from_root;
        }
    }
    load_file
        .parent()
        .map_or_else(|| scenario_run.to_path_buf(), |p| p.join(scenario_run))
}

fn print_summary(name: &str, vus: u32, summary: &LoadSummary) {
    println!(
        "LOAD [closed-loop] {name} | vus={vus} duration={:.2}s",
        summary.duration_secs
    );
    println!(
        "  requests: total={} ok={} errors={} dropped={} rps={:.2} error_rate={:.2}%",
        summary.total,
        summary.ok,
        summary.errors,
        summary.dropped_iterations,
        summary.rps,
        summary.error_rate * 100.0
    );
    println!(
        "  latency (ms): min={:.2} p50={:.2} p95={:.2} p99={:.2} p999={:.2} max={:.2} mean={:.2}",
        summary.latency_ms.min,
        summary.latency_ms.p50,
        summary.latency_ms.p95,
        summary.latency_ms.p99,
        summary.latency_ms.p999,
        summary.latency_ms.max,
        summary.latency_ms.mean,
    );
    if !summary.status_counts.is_empty() {
        println!("  status codes: {:?}", summary.status_counts);
    }
    if !summary.error_counts.is_empty() {
        println!("  errors: {:?}", summary.error_counts);
    }
}
