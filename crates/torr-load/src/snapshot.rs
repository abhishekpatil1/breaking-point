//! Live load-test progress snapshots and aggregator progress helper.

use std::time::{Duration, Instant};

use torr_metrics::{LoadSummary, MetricsCollector, TrustInputs, evaluate_trust};

/// Periodic point-in-time progress snapshot published by load executors.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadSnapshot {
    /// Elapsed wall-clock time since load execution began.
    pub elapsed: Duration,
    /// Target scheduled test duration.
    pub target_duration: Duration,
    /// Instantaneous throughput observed since the previous snapshot interval.
    pub recent_rps: f64,
    /// Cumulative metrics summary up to this point.
    pub summary: LoadSummary,
}

/// Computes cumulative summaries and instantaneous RPS across snapshot ticks.
pub(crate) struct ProgressTracker {
    started_at: Instant,
    target_duration: Duration,
    last_tick: Instant,
    last_total: u64,
    with_trust: bool,
}

impl ProgressTracker {
    pub(crate) fn new(started_at: Instant, target_duration: Duration, with_trust: bool) -> Self {
        Self {
            started_at,
            target_duration,
            last_tick: started_at,
            last_total: 0,
            with_trust,
        }
    }

    pub(crate) fn build_snapshot(&mut self, collector: &MetricsCollector) -> LoadSnapshot {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.started_at);
        let trust = if self.with_trust {
            let prelim = collector.finalize(elapsed, None);
            Some(evaluate_trust(&TrustInputs {
                schedule_lag_p99_ms: prelim.schedule_lag_ms.as_ref().map_or(0.0, |s| s.p99),
                mean_latency_ms: prelim.latency_ms.mean,
                total_iterations: prelim.total,
                dropped_iterations: prelim.dropped_iterations,
            }))
        } else {
            None
        };

        let summary = collector.finalize(elapsed, trust);
        let delta_secs = now.saturating_duration_since(self.last_tick).as_secs_f64();
        let delta_total = summary.total.saturating_sub(self.last_total);
        let recent_rps = if delta_secs > 0.0 {
            delta_total as f64 / delta_secs
        } else {
            summary.rps
        };

        self.last_tick = now;
        self.last_total = summary.total;

        LoadSnapshot {
            elapsed,
            target_duration: self.target_duration,
            recent_rps,
            summary,
        }
    }
}
