//! Closed-loop (`constant-vus`) load executor.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use torr_metrics::{LoadSummary, MetricsCollector, RequestSample};
use torr_spec::ResolvedRequest;

use crate::config::ClosedLoopConfig;
use crate::error::LoadError;
use crate::request::{PreparedRequest, build_http_client, execute_prepared};
use crate::snapshot::{LoadSnapshot, ProgressTracker};

const SAMPLE_CHANNEL_CAPACITY: usize = 4096;
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(200);

/// Executes a closed-loop load test with `config.vus` concurrent virtual users.
///
/// Each VU issues requests sequentially until `config.duration` elapses or `cancel` is triggered.
pub async fn run_closed_loop(
    request: Arc<ResolvedRequest>,
    config: ClosedLoopConfig,
    cancel: CancellationToken,
) -> Result<LoadSummary, LoadError> {
    run_closed_loop_with_progress(request, config, cancel, None).await
}

/// Executes a closed-loop load test and optionally publishes periodic [`LoadSnapshot`] updates.
pub async fn run_closed_loop_with_progress(
    request: Arc<ResolvedRequest>,
    config: ClosedLoopConfig,
    cancel: CancellationToken,
    progress_tx: Option<watch::Sender<Option<LoadSnapshot>>>,
) -> Result<LoadSummary, LoadError> {
    config.validate()?;

    let prepared = Arc::new(PreparedRequest::from_resolved(&request)?);
    let client = build_http_client(
        prepared.timeout,
        prepared.follow_redirects,
        config.vus as usize,
    )?;

    let (tx, mut rx) = mpsc::channel::<RequestSample>(SAMPLE_CHANNEL_CAPACITY);
    let run_started = Instant::now();
    let target_duration = config.duration;

    let aggregator = tokio::spawn(async move {
        let mut collector = MetricsCollector::new()?;
        if let Some(progress) = progress_tx {
            let mut tracker = ProgressTracker::new(run_started, target_duration, false);
            let mut ticker = tokio::time::interval(SNAPSHOT_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    maybe_sample = rx.recv() => {
                        match maybe_sample {
                            Some(sample) => collector.record_sample(sample)?,
                            None => break,
                        }
                    }
                    _ = ticker.tick() => {
                        let snapshot = tracker.build_snapshot(&collector);
                        progress.send_replace(Some(snapshot));
                    }
                }
            }
            let final_snapshot = tracker.build_snapshot(&collector);
            progress.send_replace(Some(final_snapshot));
        } else {
            while let Some(sample) = rx.recv().await {
                collector.record_sample(sample)?;
            }
        }
        Ok::<MetricsCollector, torr_metrics::MetricsError>(collector)
    });

    let deadline = tokio::time::Instant::now() + config.duration;
    let mut workers = JoinSet::new();

    for _ in 0..config.vus {
        let worker_client = client.clone();
        let worker_req = Arc::clone(&prepared);
        let worker_tx = tx.clone();
        let worker_cancel = cancel.clone();

        workers.spawn(async move {
            loop {
                if tokio::time::Instant::now() >= deadline || worker_cancel.is_cancelled() {
                    break;
                }

                let started = Instant::now();
                let outcome = tokio::select! {
                    biased;
                    _ = worker_cancel.cancelled() => break,
                    _ = tokio::time::sleep_until(deadline) => break,
                    res = execute_prepared(&worker_client, &worker_req) => res,
                };
                let elapsed = started.elapsed();

                let sample = match outcome {
                    Ok(status) => RequestSample {
                        latency: elapsed,
                        service_latency: elapsed,
                        schedule_lag: None,
                        status: Some(status),
                        error: None,
                    },
                    Err(err) => RequestSample {
                        latency: elapsed,
                        service_latency: elapsed,
                        schedule_lag: None,
                        status: None,
                        error: Some(err),
                    },
                };

                if worker_tx.send(sample).await.is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    let drain_future = async { while workers.join_next().await.is_some() {} };
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    let total_wait = remaining.saturating_add(config.graceful_stop);
    if tokio::time::timeout(total_wait, drain_future)
        .await
        .is_err()
    {
        workers.abort_all();
        while workers.join_next().await.is_some() {}
    }

    let elapsed = run_started.elapsed();
    let collector = aggregator
        .await
        .map_err(|err| LoadError::AggregatorJoin(err.to_string()))??;

    Ok(collector.finalize(elapsed, None))
}
