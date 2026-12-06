//! Load-test sample collection, multi-worker merging, and JSON-serializable summaries.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::MetricsError;
use crate::histogram::{LatencyHistogram, LatencySummaryMs};
use crate::trust::TrustReport;

/// Single request timing and outcome sample emitted by a load worker.
#[derive(Debug, Clone)]
pub struct RequestSample {
    /// Total observed latency (`done - intended_start` in open-loop; `done - start` in closed-loop).
    pub latency: Duration,
    /// Server/wire execution time (`done - actual_start`).
    pub service_latency: Duration,
    /// Optional open-loop scheduler dispatch lag (`actual_start - intended_start`).
    pub schedule_lag: Option<Duration>,
    /// HTTP status code if a response was received.
    pub status: Option<u16>,
    /// Transport or client error string if the request failed before receiving a status.
    pub error: Option<String>,
}

/// Aggregated load-test result summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSummary {
    /// Total measured run duration in seconds.
    pub duration_secs: f64,
    /// Total completed iterations (both successful and failed).
    pub total: u64,
    /// Successful iterations (`error.is_none()` and HTTP status `< 400`).
    pub ok: u64,
    /// Failed iterations (HTTP status `>= 400` or transport error).
    pub errors: u64,
    /// Fraction of failed iterations (`errors / total`, or `0.0` when `total == 0`).
    pub error_rate: f64,
    /// Achieved requests per second (`total / duration_secs`).
    pub rps: f64,
    /// Iterations dropped due to generator VU capacity saturation.
    pub dropped_iterations: u64,
    /// Headline latency summary in milliseconds (CO-corrected when open-loop).
    pub latency_ms: LatencySummaryMs,
    /// Raw service-time latency summary in milliseconds (`done - actual_start`).
    pub service_latency_ms: LatencySummaryMs,
    /// Scheduler dispatch lag summary in milliseconds (present for open-loop runs).
    pub schedule_lag_ms: Option<LatencySummaryMs>,
    /// Count of responses grouped by HTTP status code.
    pub status_counts: BTreeMap<u16, u64>,
    /// Count of transport errors grouped by error message.
    pub error_counts: BTreeMap<String, u64>,
    /// Measurement reliability trust report (present for open-loop runs).
    pub trust: Option<TrustReport>,
}

/// Accumulates request samples and dropped-iteration counters for a shard or full run.
#[derive(Debug, Clone)]
pub struct MetricsCollector {
    latency: LatencyHistogram,
    service_latency: LatencyHistogram,
    schedule_lag: LatencyHistogram,
    has_schedule_lag: bool,
    total: u64,
    ok: u64,
    errors: u64,
    dropped_iterations: u64,
    status_counts: BTreeMap<u16, u64>,
    error_counts: BTreeMap<String, u64>,
}

impl Default for MetricsCollector {
    fn default() -> Self {
        Self::new().expect("default MetricsCollector initialization succeeds")
    }
}

impl MetricsCollector {
    /// Creates an empty [`MetricsCollector`].
    pub fn new() -> Result<Self, MetricsError> {
        Ok(Self {
            latency: LatencyHistogram::new()?,
            service_latency: LatencyHistogram::new()?,
            schedule_lag: LatencyHistogram::new()?,
            has_schedule_lag: false,
            total: 0,
            ok: 0,
            errors: 0,
            dropped_iterations: 0,
            status_counts: BTreeMap::new(),
            error_counts: BTreeMap::new(),
        })
    }

    /// Records a single completed request sample.
    ///
    /// Iterations without a transport error and with HTTP status `< 400` count toward `ok`;
    /// transport failures or HTTP `4xx`/`5xx` responses increment `errors`.
    pub fn record_sample(&mut self, sample: RequestSample) -> Result<(), MetricsError> {
        self.total += 1;
        self.latency.record_duration(sample.latency)?;
        self.service_latency
            .record_duration(sample.service_latency)?;

        if let Some(lag) = sample.schedule_lag {
            self.has_schedule_lag = true;
            self.schedule_lag.record_duration(lag)?;
        }

        if let Some(status) = sample.status {
            *self.status_counts.entry(status).or_insert(0) += 1;
        }
        if let Some(err) = &sample.error {
            *self.error_counts.entry(err.clone()).or_insert(0) += 1;
        }

        let is_ok = sample.error.is_none() && sample.status.is_some_and(|code| code < 400);
        if is_ok {
            self.ok += 1;
        } else {
            self.errors += 1;
        }

        Ok(())
    }

    /// Records one iteration dropped due to generator saturation.
    pub fn record_drop(&mut self) {
        self.dropped_iterations += 1;
    }

    /// Additively merges another collector into `self`.
    pub fn merge(&mut self, other: &Self) -> Result<(), MetricsError> {
        self.latency.merge(&other.latency)?;
        self.service_latency.merge(&other.service_latency)?;
        if other.has_schedule_lag {
            self.has_schedule_lag = true;
            self.schedule_lag.merge(&other.schedule_lag)?;
        }

        self.total += other.total;
        self.ok += other.ok;
        self.errors += other.errors;
        self.dropped_iterations += other.dropped_iterations;

        for (&status, &count) in &other.status_counts {
            *self.status_counts.entry(status).or_insert(0) += count;
        }
        for (err, &count) in &other.error_counts {
            *self.error_counts.entry(err.clone()).or_insert(0) += count;
        }

        Ok(())
    }

    /// Produces a finalized [`LoadSummary`] over `elapsed`.
    #[must_use]
    pub fn finalize(&self, elapsed: Duration, trust: Option<TrustReport>) -> LoadSummary {
        let duration_secs = elapsed.as_secs_f64();
        let rps = if duration_secs > 0.0 {
            self.total as f64 / duration_secs
        } else {
            0.0
        };
        let error_rate = if self.total > 0 {
            self.errors as f64 / self.total as f64
        } else {
            0.0
        };

        LoadSummary {
            duration_secs,
            total: self.total,
            ok: self.ok,
            errors: self.errors,
            error_rate,
            rps,
            dropped_iterations: self.dropped_iterations,
            latency_ms: self.latency.summary_ms(),
            service_latency_ms: self.service_latency.summary_ms(),
            schedule_lag_ms: self
                .has_schedule_lag
                .then(|| self.schedule_lag.summary_ms()),
            status_counts: self.status_counts.clone(),
            error_counts: self.error_counts.clone(),
            trust,
        }
    }
}
