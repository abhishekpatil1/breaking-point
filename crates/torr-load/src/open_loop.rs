//! Open-loop arrival-rate load executor with coordinated-omission accounting and Trust Score.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use torr_metrics::{LoadSummary, MetricsCollector, RequestSample, TrustInputs, evaluate_trust};
use torr_spec::ResolvedRequest;

use crate::config::OpenLoopConfig;
use crate::error::LoadError;
use crate::request::{PreparedRequest, build_http_client, execute_prepared};
use crate::snapshot::{LoadSnapshot, ProgressTracker};

const EVENT_CHANNEL_CAPACITY: usize = 16384;
const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(200);
// Windows defaults to a 15.625 ms system timer tick unless another process raises
// timer resolution; wake early enough to absorb one OS tick before yield/spin pacing.
#[cfg(windows)]
const COARSE_SLEEP_LEAD: Duration = Duration::from_millis(17);
#[cfg(not(windows))]
const COARSE_SLEEP_LEAD: Duration = Duration::from_millis(2);
const YIELD_LEAD: Duration = Duration::from_micros(250);

enum LoadEvent {
    Sample(RequestSample),
    Dropped,
}

/// Executes an open-loop constant-arrival-rate load test.
///
/// Arrivals are scheduled against deterministic `intended_start` timestamps independent of server
/// latency, recording both raw service latency (`done - actual_start`) and CO-corrected total
/// latency (`done - intended_start`), along with generator [`torr_metrics::TrustReport`] grading.
pub async fn run_open_loop(
    request: Arc<ResolvedRequest>,
    config: OpenLoopConfig,
    cancel: CancellationToken,
) -> Result<LoadSummary, LoadError> {
    run_open_loop_with_progress(request, config, cancel, None).await
}

/// Executes an open-loop constant-arrival-rate load test and optionally publishes periodic
/// [`LoadSnapshot`] updates with live Trust Score grading.
pub async fn run_open_loop_with_progress(
    request: Arc<ResolvedRequest>,
    config: OpenLoopConfig,
    cancel: CancellationToken,
    progress_tx: Option<watch::Sender<Option<LoadSnapshot>>>,
) -> Result<LoadSummary, LoadError> {
    config.validate()?;

    let prepared = Arc::new(PreparedRequest::from_resolved(&request)?);
    let client = build_http_client(
        prepared.timeout,
        prepared.follow_redirects,
        config.max_vus as usize,
    )?;

    let tokio_t0 = tokio::time::Instant::now();
    let std_t0 = tokio_t0.into_std();
    let target_duration = config.duration;

    let (tx, mut rx) = mpsc::channel::<LoadEvent>(EVENT_CHANNEL_CAPACITY);
    let aggregator = tokio::spawn(async move {
        let mut collector = MetricsCollector::new()?;
        if let Some(progress) = progress_tx {
            let mut tracker = ProgressTracker::new(std_t0, target_duration, true);
            let mut ticker = tokio::time::interval(SNAPSHOT_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    maybe_event = rx.recv() => {
                        match maybe_event {
                            Some(LoadEvent::Sample(sample)) => collector.record_sample(sample)?,
                            Some(LoadEvent::Dropped) => collector.record_drop(),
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
            while let Some(event) = rx.recv().await {
                match event {
                    LoadEvent::Sample(sample) => collector.record_sample(sample)?,
                    LoadEvent::Dropped => collector.record_drop(),
                }
            }
        }
        Ok::<MetricsCollector, torr_metrics::MetricsError>(collector)
    });

    let semaphore = Arc::new(Semaphore::new(config.max_vus as usize));
    let mut in_flight = JoinSet::new();

    let deadline = tokio_t0 + config.duration;

    let mut index: u64 = 0;
    loop {
        let offset = Duration::from_secs_f64(index as f64 / config.rate_per_sec);
        let intended_tokio = tokio_t0 + offset;
        if intended_tokio >= deadline {
            break;
        }

        let now_tokio = tokio::time::Instant::now();
        if intended_tokio > now_tokio + COARSE_SLEEP_LEAD {
            let wake_at = intended_tokio - COARSE_SLEEP_LEAD;
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep_until(wake_at) => {}
            }
        }
        let intended_start = std_t0 + offset;
        while let Some(rem) = intended_start.checked_duration_since(Instant::now()) {
            if cancel.is_cancelled() {
                break;
            }
            if rem > YIELD_LEAD {
                tokio::task::yield_now().await;
            } else {
                std::hint::spin_loop();
            }
        }
        if cancel.is_cancelled() {
            break;
        }

        let actual_start = Instant::now();
        let schedule_lag = actual_start.saturating_duration_since(intended_start);

        match Arc::clone(&semaphore).try_acquire_owned() {
            Ok(permit) => {
                let worker_client = client.clone();
                let worker_req = Arc::clone(&prepared);
                let worker_tx = tx.clone();

                in_flight.spawn(async move {
                    let outcome = execute_prepared(&worker_client, &worker_req).await;
                    let done = Instant::now();
                    let service_latency = done.saturating_duration_since(actual_start);
                    let latency = done.saturating_duration_since(intended_start);

                    let sample = match outcome {
                        Ok(status) => RequestSample {
                            latency,
                            service_latency,
                            schedule_lag: Some(schedule_lag),
                            status: Some(status),
                            error: None,
                        },
                        Err(err) => RequestSample {
                            latency,
                            service_latency,
                            schedule_lag: Some(schedule_lag),
                            status: None,
                            error: Some(err),
                        },
                    };

                    let _ = worker_tx.send(LoadEvent::Sample(sample)).await;
                    drop(permit);
                });
            }
            Err(_) => {
                let _ = tx.try_send(LoadEvent::Dropped);
            }
        }

        index += 1;
    }

    let drain_future = async { while in_flight.join_next().await.is_some() {} };
    if tokio::time::timeout(config.graceful_stop, drain_future)
        .await
        .is_err()
    {
        in_flight.abort_all();
        while in_flight.join_next().await.is_some() {}
    }

    drop(tx);
    let elapsed = std_t0.elapsed();

    let collector = aggregator
        .await
        .map_err(|err| LoadError::AggregatorJoin(err.to_string()))??;

    let prelim = collector.finalize(elapsed, None);
    let trust = evaluate_trust(&TrustInputs {
        schedule_lag_p99_ms: prelim.schedule_lag_ms.as_ref().map_or(0.0, |s| s.p99),
        mean_latency_ms: prelim.latency_ms.mean,
        total_iterations: prelim.total,
        dropped_iterations: prelim.dropped_iterations,
    });

    Ok(collector.finalize(elapsed, Some(trust)))
}
