//! Typed error definitions for HDR histogram recording and aggregation.

use thiserror::Error;

/// Errors produced when creating, recording into, or merging latency histograms.
#[derive(Debug, Error)]
pub enum MetricsError {
    /// Failed to construct an HDR histogram with the configured bounds.
    #[error("failed to create HDR histogram: {0}")]
    HistogramCreation(String),

    /// Failed to record a sample value into an HDR histogram.
    #[error("failed to record value into HDR histogram: {0}")]
    HistogramRecord(String),

    /// Failed to add one HDR histogram into another.
    #[error("failed to merge HDR histograms: {0}")]
    HistogramMerge(String),
}
