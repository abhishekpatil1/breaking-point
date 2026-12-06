//! Generator saturation detection and measurement Trust Score evaluation.

use serde::{Deserialize, Serialize};

/// Measurement reliability grade for a load-test run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustLevel {
    /// Generator kept pace cleanly with negligible scheduling lag or drops.
    Green,
    /// Mild generator lag or non-zero dropped iterations may skew tail percentiles.
    Amber,
    /// Significant generator saturation invalidated tail-latency fidelity.
    Red,
}

/// Trust evaluation output surfaced in CLI summaries and JSON reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustReport {
    /// Overall trust level (`green`, `amber`, or `red`).
    pub level: TrustLevel,
    /// Human-readable explanations for any trust degradation.
    pub reasons: Vec<String>,
}

/// Generator health inputs collected during an open-loop load run.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrustInputs {
    /// 99th-percentile scheduler dispatch lag (`actual_start - intended_start`) in ms.
    pub schedule_lag_p99_ms: f64,
    /// Mean observed request latency in milliseconds.
    pub mean_latency_ms: f64,
    /// Completed iterations count.
    pub total_iterations: u64,
    /// Iterations dropped because `maxVUs` were all busy.
    pub dropped_iterations: u64,
}

/// Evaluates the generator [`TrustReport`] according to Torr LLD §5.4 thresholds.
#[must_use]
pub fn evaluate_trust(inputs: &TrustInputs) -> TrustReport {
    let denom = inputs.total_iterations + inputs.dropped_iterations;
    let drop_rate = if denom > 0 {
        inputs.dropped_iterations as f64 / denom as f64
    } else {
        0.0
    };

    let mut level = TrustLevel::Green;
    let mut reasons = Vec::new();

    if inputs.schedule_lag_p99_ms > 15.0 {
        level = level.max(TrustLevel::Red);
        reasons.push(format!(
            "schedule lag p99 is {:.2} ms (> 15.0 ms threshold)",
            inputs.schedule_lag_p99_ms
        ));
    } else if inputs.schedule_lag_p99_ms > 2.0 {
        level = level.max(TrustLevel::Amber);
        reasons.push(format!(
            "schedule lag p99 is {:.2} ms (> 2.0 ms threshold)",
            inputs.schedule_lag_p99_ms
        ));
    }

    if inputs.mean_latency_ms > 0.0 {
        if inputs.schedule_lag_p99_ms > 2.0
            && inputs.schedule_lag_p99_ms > inputs.mean_latency_ms * 0.20
        {
            level = level.max(TrustLevel::Red);
            reasons.push(format!(
                "schedule lag p99 ({:.2} ms) exceeds 20% of mean latency ({:.2} ms)",
                inputs.schedule_lag_p99_ms, inputs.mean_latency_ms
            ));
        } else if inputs.schedule_lag_p99_ms > 1.0
            && inputs.schedule_lag_p99_ms > inputs.mean_latency_ms * 0.05
        {
            level = level.max(TrustLevel::Amber);
            reasons.push(format!(
                "schedule lag p99 ({:.2} ms) exceeds 5% of mean latency ({:.2} ms)",
                inputs.schedule_lag_p99_ms, inputs.mean_latency_ms
            ));
        }
    }

    if drop_rate > 0.02 {
        level = level.max(TrustLevel::Red);
        reasons.push(format!(
            "dropped {:.2}% of target arrivals ({}/{}) due to maxVUs saturation (> 2.0%)",
            drop_rate * 100.0,
            inputs.dropped_iterations,
            denom
        ));
    } else if inputs.dropped_iterations > 0 {
        level = level.max(TrustLevel::Amber);
        reasons.push(format!(
            "dropped {} iteration(s) ({:.2}%) due to maxVUs saturation",
            inputs.dropped_iterations,
            drop_rate * 100.0
        ));
    }

    TrustReport { level, reasons }
}
