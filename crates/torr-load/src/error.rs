//! Typed errors returned by the Torr load execution engine.

use thiserror::Error;

/// Errors produced when validating load configs, preparing HTTP requests, or running load.
#[derive(Debug, Error)]
pub enum LoadError {
    /// Load executor configuration parameters failed validation.
    #[error("invalid load configuration: {0}")]
    InvalidConfig(String),

    /// Failed to compile a [`torr_spec::ResolvedRequest`] into a reusable HTTP template.
    #[error("failed to prepare request: {0}")]
    RequestBuild(String),

    /// HTTP client construction failure.
    #[error("HTTP client error: {0}")]
    HttpClient(#[from] reqwest::Error),

    /// Histogram recording or merge error.
    #[error("metrics error: {0}")]
    Metrics(#[from] torr_metrics::MetricsError),

    /// Background aggregator task panicked or aborted unexpectedly.
    #[error("metrics aggregator task failed: {0}")]
    AggregatorJoin(String),
}
