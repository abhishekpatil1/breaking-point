//! HDR histogram wrapper tracking microsecond latencies with additive shard merging.

use std::time::Duration;

use hdrhistogram::Histogram;
use serde::{Deserialize, Serialize};

use crate::error::MetricsError;

const MIN_VALUE_US: u64 = 1;
const MAX_VALUE_US: u64 = 3_600_000_000;
const SIGFIGS: u8 = 3;

/// Summary latency quantiles and bounds expressed in milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LatencySummaryMs {
    /// Minimum observed latency in milliseconds.
    pub min: f64,
    /// Median (50th percentile) latency in milliseconds.
    pub p50: f64,
    /// 95th percentile latency in milliseconds.
    pub p95: f64,
    /// 99th percentile latency in milliseconds.
    pub p99: f64,
    /// 99.9th percentile latency in milliseconds.
    pub p999: f64,
    /// Maximum observed latency in milliseconds.
    pub max: f64,
    /// Arithmetic mean latency in milliseconds.
    pub mean: f64,
}

/// Microsecond-resolution HDR histogram (`1 us` to `1 hr`, 3 significant digits).
#[derive(Debug, Clone)]
pub struct LatencyHistogram {
    inner: Histogram<u64>,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new().expect("default HDR histogram bounds are valid")
    }
}

impl LatencyHistogram {
    /// Creates an empty auto-resizing HDR histogram with `[1 us, 1 hr]` bounds and 3 sigfigs.
    pub fn new() -> Result<Self, MetricsError> {
        let mut inner = Histogram::<u64>::new_with_bounds(MIN_VALUE_US, MAX_VALUE_US, SIGFIGS)
            .map_err(|err| MetricsError::HistogramCreation(err.to_string()))?;
        inner.auto(true);
        Ok(Self { inner })
    }

    /// Records a [`Duration`] in microseconds (clamped to `>= 1 us`).
    pub fn record_duration(&mut self, duration: Duration) -> Result<(), MetricsError> {
        let micros = duration.as_micros().clamp(1, u64::MAX as u128) as u64;
        self.record_micros(micros)
    }

    /// Records a raw microsecond measurement (clamped to `>= 1 us`).
    pub fn record_micros(&mut self, micros: u64) -> Result<(), MetricsError> {
        self.inner
            .record(micros.max(MIN_VALUE_US))
            .map_err(|err| MetricsError::HistogramRecord(err.to_string()))
    }

    /// Additively merges all samples from `other` into `self` without percentile distortion.
    pub fn merge(&mut self, other: &Self) -> Result<(), MetricsError> {
        self.inner
            .add(&other.inner)
            .map_err(|err| MetricsError::HistogramMerge(err.to_string()))
    }

    /// Returns the total number of recorded observations.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.inner.len()
    }

    /// Returns `true` when zero observations have been recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Computes summary statistics in milliseconds.
    #[must_use]
    pub fn summary_ms(&self) -> LatencySummaryMs {
        if self.inner.is_empty() {
            return LatencySummaryMs::default();
        }

        LatencySummaryMs {
            min: self.inner.min() as f64 / 1000.0,
            p50: self.inner.value_at_quantile(0.50) as f64 / 1000.0,
            p95: self.inner.value_at_quantile(0.95) as f64 / 1000.0,
            p99: self.inner.value_at_quantile(0.99) as f64 / 1000.0,
            p999: self.inner.value_at_quantile(0.999) as f64 / 1000.0,
            max: self.inner.max() as f64 / 1000.0,
            mean: self.inner.mean() / 1000.0,
        }
    }
}
