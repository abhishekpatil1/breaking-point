//! Validated configuration types for closed-loop load executors.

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
