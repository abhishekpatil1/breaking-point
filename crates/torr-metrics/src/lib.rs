//! Additive HDR histogram metrics and load-summary aggregation for Torr.

#![forbid(unsafe_code)]

pub mod error;
pub mod histogram;
pub mod summary;

pub use error::MetricsError;
pub use histogram::{LatencyHistogram, LatencySummaryMs};
pub use summary::{LoadSummary, MetricsCollector, RequestSample};

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sample_ms(ms: u64, status: Option<u16>, error: Option<&str>) -> RequestSample {
        let d = Duration::from_millis(ms);
        RequestSample {
            latency: d,
            service_latency: d,
            schedule_lag: None,
            status,
            error: error.map(str::to_string),
        }
    }

    #[test]
    fn additive_merge_matches_single_collector() {
        let mut combined = MetricsCollector::new().unwrap();
        let mut shard_a = MetricsCollector::new().unwrap();
        let mut shard_b = MetricsCollector::new().unwrap();

        for ms in 1..=100 {
            let s = sample_ms(ms, Some(200), None);
            combined.record_sample(s.clone()).unwrap();
            if ms % 2 == 0 {
                shard_a.record_sample(s).unwrap();
            } else {
                shard_b.record_sample(s).unwrap();
            }
        }
        let err_sample = sample_ms(250, Some(503), None);
        combined.record_sample(err_sample.clone()).unwrap();
        shard_b.record_sample(err_sample).unwrap();
        combined.record_drop();
        shard_a.record_drop();

        shard_a.merge(&shard_b).unwrap();

        let expected = combined.finalize(Duration::from_secs(10));
        let merged = shard_a.finalize(Duration::from_secs(10));
        assert_eq!(merged, expected);
        assert_eq!(merged.total, 101);
        assert_eq!(merged.ok, 100);
        assert_eq!(merged.errors, 1);
        assert_eq!(merged.dropped_iterations, 1);
        assert_eq!(merged.status_counts.get(&200), Some(&100));
        assert_eq!(merged.status_counts.get(&503), Some(&1));
    }

    #[test]
    fn computes_quantiles_and_clamps_zero_duration() {
        let mut hist = LatencyHistogram::new().unwrap();
        hist.record_duration(Duration::ZERO).unwrap();
        for i in 1..=99 {
            hist.record_duration(Duration::from_millis(i)).unwrap();
        }
        let summary = hist.summary_ms();
        assert_eq!(hist.len(), 100);
        assert!((summary.min - 0.001).abs() < 0.01);
        assert!((49.0..=51.0).contains(&summary.p50));
        assert!((94.0..=96.0).contains(&summary.p95));
        assert!((98.0..=100.0).contains(&summary.p99));
        assert!((98.0..=100.0).contains(&summary.max));
    }

    #[test]
    fn load_summary_roundtrips_through_json() {
        let mut collector = MetricsCollector::new().unwrap();
        collector
            .record_sample(sample_ms(12, Some(200), None))
            .unwrap();
        collector
            .record_sample(sample_ms(40, None, Some("timeout")))
            .unwrap();

        let summary = collector.finalize(Duration::from_secs(2));
        let json = serde_json::to_string_pretty(&summary).unwrap();
        let decoded: LoadSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, summary);
        assert!((decoded.rps - 1.0).abs() < 1e-6);
        assert!((decoded.error_rate - 0.5).abs() < 1e-6);
    }
}
