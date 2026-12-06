//! Validated configuration types for closed-loop and open-loop load executors.

use std::time::Duration;

use crate::error::LoadError;

/// Configuration for the closed-loop (`constant-vus`) load executor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClosedLoopConfig {
    /// Number of concurrent virtual users executing back-to-back iterations.
    pub vus: u32,
    /// Active measurement window duration.
    pub duration: Duration,
    /// Maximum wait after deadline or cancellation for in-flight requests to drain.
    pub graceful_stop: Duration,
}

impl ClosedLoopConfig {
    /// Validates closed-loop executor bounds.
    pub fn validate(&self) -> Result<(), LoadError> {
        if self.vus == 0 {
            return Err(LoadError::InvalidConfig(
                "vus must be greater than 0".to_string(),
            ));
        }
        if self.duration.is_zero() {
            return Err(LoadError::InvalidConfig(
                "duration must be greater than 0".to_string(),
            ));
        }
        Ok(())
    }
}

/// Configuration for the open-loop (`constant-arrival-rate`) load executor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OpenLoopConfig {
    /// Target arrival rate in iterations per second.
    pub rate_per_sec: f64,
    /// Active arrival generation window duration.
    pub duration: Duration,
    /// Maximum concurrent in-flight virtual users permitted before dropping arrivals.
    pub max_vus: u32,
    /// Maximum wait after deadline or cancellation for in-flight requests to drain.
    pub graceful_stop: Duration,
}

impl OpenLoopConfig {
    /// Validates open-loop executor bounds.
    pub fn validate(&self) -> Result<(), LoadError> {
        if self.rate_per_sec <= 0.0 || !self.rate_per_sec.is_finite() {
            return Err(LoadError::InvalidConfig(
                "rate_per_sec must be finite and greater than 0".to_string(),
            ));
        }
        if self.duration.is_zero() {
            return Err(LoadError::InvalidConfig(
                "duration must be greater than 0".to_string(),
            ));
        }
        if self.max_vus == 0 {
            return Err(LoadError::InvalidConfig(
                "max_vus must be greater than 0".to_string(),
            ));
        }
        Ok(())
    }
}
