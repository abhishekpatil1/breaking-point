//! Typed errors produced by [`crate::spawn`] and configuration validation.

use std::net::SocketAddr;

use thiserror::Error;

/// Errors returned by `torr-testbench`.
#[derive(Debug, Error)]
pub enum TestbenchError {
    /// Failed binding the TCP listener to the requested socket address.
    #[error("failed binding testbench listener on {addr}: {source}")]
    Bind {
        addr: SocketAddr,
        #[source]
        source: std::io::Error,
    },

    /// Failed reading the OS-assigned local address from the bound listener.
    #[error("failed reading local address from listener: {0}")]
    LocalAddr(#[source] std::io::Error),

    /// Invalid latency or stall period parameters.
    #[error("invalid testbench configuration: {0}")]
    InvalidConfig(String),
}
