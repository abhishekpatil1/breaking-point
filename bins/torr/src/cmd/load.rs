//! Load testing CLI command (`torr load`).

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::Args;
use tokio_util::sync::CancellationToken;
use torr_load::{
    ClosedLoopConfig, OpenLoopConfig, run_closed_loop, run_closed_loop_with_progress,
    run_open_loop, run_open_loop_with_progress,
};
use torr_metrics::{LoadSummary, TrustLevel};
use torr_spec::{ExecutorSpec, find_workspace_root, load_load_spec};

use crate::cmd::run::resolve_request_file;
use crate::tui::{DashboardState, run_tui_loop, should_enable_tui};

const DEFAULT_VUS: u32 = 1;
const DEFAULT_MAX_VUS: u32 = 64;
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
    /// Target arrival rate in requests per second (selects open-loop executor).
    #[arg(long)]
    pub rate: Option<f64>,
    /// Maximum concurrent VUs allowed in open-loop mode.
    #[arg(long = "max-vus")]
    pub max_vus: Option<u32>,
    /// Test duration (e.g. `10s`, `1m`).
    #[arg(long)]
    pub duration: Option<String>,
    /// Target environment name (loads `environments/<name>.env.yaml`).
    #[arg(short = 'e', long = "env")]
    pub env: Option<String>,
    /// Variable override in `KEY=VALUE` format (repeatable, highest precedence).
    #[arg(long = "var", value_name = "KEY=VALUE")]
    pub vars: Vec<String>,
    /// Emit machine-readable JSON output (disables live terminal dashboard).
    #[arg(long)]
    pub json: bool,
    /// Disable the live interactive terminal dashboard and print summary lines only.
    #[arg(long = "no-tui")]
    pub no_tui: bool,
}

enum LoadMode {
    Closed(ClosedLoopConfig),
    Open(OpenLoopConfig),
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

    let (resolved, mode, profile_name) = if is_load_spec_path(&args.file) {
        let load_spec = load_load_spec(&args.file)?;
        let scenario = load_spec
            .scenarios
            .values()
            .next()
            .context("load spec contains no scenarios")?;
        let req_path = resolve_scenario_path(&args.file, &scenario.run);
        let env_name = args.env.as_deref().or(load_spec.environment.as_deref());
        let (resolved, _) = resolve_request_file(&req_path, env_name, &args.vars)?;

        let mode = match (args.rate, load_spec.executor) {
            (Some(rate), executor) => {
                let (default_dur, default_max_vus, default_grace) = match executor {
                    ExecutorSpec::ConstantArrivalRate {
                        duration,
                        max_vus,
                        graceful_stop,
                        ..
                    } => (
                        duration.as_std(),
                        max_vus,
                        graceful_stop.map_or(DEFAULT_GRACEFUL_STOP, |d| d.as_std()),
                    ),
                    ExecutorSpec::ConstantVus {
                        duration,
                        graceful_stop,
                        ..
                    } => (
                        duration.as_std(),
                        DEFAULT_MAX_VUS,
                        graceful_stop.map_or(DEFAULT_GRACEFUL_STOP, |d| d.as_std()),
                    ),
                };
                LoadMode::Open(OpenLoopConfig {
                    rate_per_sec: rate,
                    duration: cli_duration.unwrap_or(default_dur),
                    max_vus: args.max_vus.unwrap_or(default_max_vus),
                    graceful_stop: default_grace,
                })
            }
            (
                None,
                ExecutorSpec::ConstantVus {
                    vus,
                    duration,
                    graceful_stop,
                },
            ) => LoadMode::Closed(ClosedLoopConfig {
                vus: args.vus.unwrap_or(vus),
                duration: cli_duration.unwrap_or_else(|| duration.as_std()),
                graceful_stop: graceful_stop.map_or(DEFAULT_GRACEFUL_STOP, |d| d.as_std()),
            }),
            (
                None,
                ExecutorSpec::ConstantArrivalRate {
                    rate,
                    time_unit,
                    duration,
                    max_vus,
                    graceful_stop,
                    ..
                },
            ) => {
                let unit_secs = time_unit.map_or(1.0, |u| u.as_std().as_secs_f64());
                LoadMode::Open(OpenLoopConfig {
                    rate_per_sec: rate / unit_secs,
                    duration: cli_duration.unwrap_or_else(|| duration.as_std()),
                    max_vus: args.max_vus.unwrap_or(max_vus),
                    graceful_stop: graceful_stop.map_or(DEFAULT_GRACEFUL_STOP, |d| d.as_std()),
                })
            }
        };

        (resolved, mode, load_spec.name)
    } else {
        let (resolved, _) = resolve_request_file(&args.file, args.env.as_deref(), &args.vars)?;
        let duration = cli_duration.unwrap_or(DEFAULT_DURATION);
        let mode = match args.rate {
            Some(rate) => LoadMode::Open(OpenLoopConfig {
                rate_per_sec: rate,
                duration,
                max_vus: args.max_vus.unwrap_or(DEFAULT_MAX_VUS),
                graceful_stop: DEFAULT_GRACEFUL_STOP,
            }),
            None => LoadMode::Closed(ClosedLoopConfig {
                vus: args.vus.unwrap_or(DEFAULT_VUS),
                duration,
                graceful_stop: DEFAULT_GRACEFUL_STOP,
            }),
        };
        let name = resolved.name.clone();
        (resolved, mode, name)
    };

    let cancel = CancellationToken::new();
    let ctrl_c_cancel = cancel.clone();
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            ctrl_c_cancel.cancel();
        }
    });

    let (mode_label, target_duration) = match &mode {
        LoadMode::Closed(cfg) => (format!("closed-loop vus={}", cfg.vus), cfg.duration),
        LoadMode::Open(cfg) => (
            format!(
                "open-loop rate={:.1}/s max_vus={}",
                cfg.rate_per_sec, cfg.max_vus
            ),
            cfg.duration,
        ),
    };

    let use_tui = should_enable_tui(args.json, args.no_tui, std::io::stdout().is_terminal());

    let summary = if use_tui {
        let target_url = resolved.url.clone();
        let initial_state = DashboardState::new(
            profile_name.clone(),
            mode_label.clone(),
            target_url,
            target_duration,
        );
        let (snapshot_tx, snapshot_rx) = tokio::sync::watch::channel(None);
        let done = Arc::new(AtomicBool::new(false));
        let load_done = Arc::clone(&done);
        let load_cancel = cancel.clone();
        let req_arc = Arc::new(resolved);

        struct DoneOnDrop(Arc<AtomicBool>);
        impl Drop for DoneOnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let load_handle = tokio::spawn(async move {
            let _guard = DoneOnDrop(load_done);
            match mode {
                LoadMode::Closed(cfg) => {
                    run_closed_loop_with_progress(req_arc, cfg, load_cancel, Some(snapshot_tx))
                        .await
                }
                LoadMode::Open(cfg) => {
                    run_open_loop_with_progress(req_arc, cfg, load_cancel, Some(snapshot_tx)).await
                }
            }
        });

        let tui_done = Arc::clone(&done);
        let tui_cancel = cancel.clone();
        let tui_handle = tokio::task::spawn_blocking(move || {
            run_tui_loop(initial_state, snapshot_rx, tui_done, tui_cancel)
        });

        let tui_result = tui_handle.await.context("TUI task panicked")?;
        if tui_result.is_err() {
            cancel.cancel();
        }
        let load_result = load_handle.await.context("load executor task panicked")?;
        signal_task.abort();
        tui_result?;
        load_result?
    } else {
        let summary = match mode {
            LoadMode::Closed(cfg) => run_closed_loop(Arc::new(resolved), cfg, cancel).await?,
            LoadMode::Open(cfg) => run_open_loop(Arc::new(resolved), cfg, cancel).await?,
        };
        signal_task.abort();
        summary
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        print_summary(&profile_name, &mode_label, &summary);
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

fn print_summary(name: &str, mode_label: &str, summary: &LoadSummary) {
    println!(
        "LOAD [{mode_label}] {name} | duration={:.2}s",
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
    println!(
        "  service (ms): min={:.2} p50={:.2} p95={:.2} p99={:.2} p999={:.2} max={:.2} mean={:.2}",
        summary.service_latency_ms.min,
        summary.service_latency_ms.p50,
        summary.service_latency_ms.p95,
        summary.service_latency_ms.p99,
        summary.service_latency_ms.p999,
        summary.service_latency_ms.max,
        summary.service_latency_ms.mean,
    );
    if let Some(lag) = &summary.schedule_lag_ms {
        println!(
            "  schedule_lag (ms): p50={:.2} p95={:.2} p99={:.2} max={:.2}",
            lag.p50, lag.p95, lag.p99, lag.max
        );
    }
    if let Some(trust) = &summary.trust {
        let label = match trust.level {
            TrustLevel::Green => "green",
            TrustLevel::Amber => "amber",
            TrustLevel::Red => "red",
        };
        if trust.reasons.is_empty() {
            println!("  trust: {label}");
        } else {
            println!("  trust: {label} ({})", trust.reasons.join("; "));
        }
    }
    if !summary.status_counts.is_empty() {
        println!("  status codes: {:?}", summary.status_counts);
    }
    if !summary.error_counts.is_empty() {
        println!("  errors: {:?}", summary.error_counts);
    }
}
