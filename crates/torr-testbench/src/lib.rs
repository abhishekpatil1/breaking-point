//! Deterministic HTTP target server with configurable base latency and periodic stalls.

#![forbid(unsafe_code)]

pub mod error;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

pub use error::TestbenchError;

/// Configuration for an embedded or standalone `torr-testbench` server instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestbenchConfig {
    /// Socket address to bind (`127.0.0.1:0` allocates an ephemeral port).
    pub bind_addr: SocketAddr,
    /// Baseline sleep applied to every request.
    pub base_latency: Duration,
    /// Interval between stop-the-world stall windows (`None` disables stalls).
    pub stall_every: Option<Duration>,
    /// Duration of each injected stop-the-world stall window.
    pub stall_duration: Duration,
}

impl Default for TestbenchConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
            base_latency: Duration::from_millis(5),
            stall_every: Some(Duration::from_secs(2)),
            stall_duration: Duration::from_millis(200),
        }
    }
}

impl TestbenchConfig {
    /// Validates latency and periodic stall configuration.
    pub fn validate(&self) -> Result<(), TestbenchError> {
        if let Some(period) = self.stall_every {
            if period.is_zero() {
                return Err(TestbenchError::InvalidConfig(
                    "stall_every must be greater than 0".to_string(),
                ));
            }
            if self.stall_duration.is_zero() {
                return Err(TestbenchError::InvalidConfig(
                    "stall_duration must be greater than 0 when stall_every is set".to_string(),
                ));
            }
            if self.stall_duration >= period {
                return Err(TestbenchError::InvalidConfig(
                    "stall_duration must be strictly less than stall_every".to_string(),
                ));
            }
        }
        Ok(())
    }
}

/// Handle to a running background `torr-testbench` HTTP server.
#[derive(Debug)]
pub struct TestbenchHandle {
    addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: JoinHandle<()>,
}

impl TestbenchHandle {
    /// Returns the actual bound socket address.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Builds an `http://` URL targeting `path` on this testbench instance.
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        if path.starts_with('/') {
            format!("http://{}{}", self.addr, path)
        } else {
            format!("http://{}/{}", self.addr, path)
        }
    }

    /// Gracefully shuts down the testbench server and awaits task completion.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.server_task.await;
    }
}

#[derive(Debug, Clone)]
struct TestbenchState {
    started_at: Instant,
    base_latency: Duration,
    stall_every: Option<Duration>,
    stall_duration: Duration,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkResponse {
    ok: bool,
    stalled: bool,
    delay_ms: f64,
}

#[derive(Debug, Serialize)]
struct EchoResponse {
    ok: bool,
    token: &'static str,
    method: String,
    headers: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
    json: serde_json::Value,
}

/// Spawns the `torr-testbench` server on [`TestbenchConfig::bind_addr`].
pub async fn spawn(config: TestbenchConfig) -> Result<TestbenchHandle, TestbenchError> {
    config.validate()?;

    let listener = TcpListener::bind(config.bind_addr)
        .await
        .map_err(|source| TestbenchError::Bind {
            addr: config.bind_addr,
            source,
        })?;
    let addr = listener.local_addr().map_err(TestbenchError::LocalAddr)?;

    let state = Arc::new(TestbenchState {
        started_at: Instant::now(),
        base_latency: config.base_latency,
        stall_every: config.stall_every,
        stall_duration: config.stall_duration,
    });

    let app = Router::new()
        .route("/", get(handle_request))
        .route("/health", get(handle_request))
        .route("/work", get(handle_request))
        .route("/echo", get(handle_echo).post(handle_echo))
        .with_state(state);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    Ok(TestbenchHandle {
        addr,
        shutdown_tx: Some(shutdown_tx),
        server_task,
    })
}

async fn handle_request(State(state): State<Arc<TestbenchState>>) -> Json<WorkResponse> {
    let (stalled, delay) = if let Some(period) = state.stall_every {
        let period_ns = period.as_nanos();
        let pos_ns = (state.started_at.elapsed().as_nanos() % period_ns) as u64;
        let pos = Duration::from_nanos(pos_ns);
        let stall_start = period.saturating_sub(state.stall_duration);
        if pos >= stall_start {
            (true, period.saturating_sub(pos) + state.base_latency)
        } else {
            (false, state.base_latency)
        }
    } else {
        (false, state.base_latency)
    };

    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }

    Json(WorkResponse {
        ok: true,
        stalled,
        delay_ms: delay.as_secs_f64() * 1000.0,
    })
}

async fn handle_echo(
    method: Method,
    headers: HeaderMap,
    Query(query): Query<BTreeMap<String, String>>,
    body: Bytes,
) -> Json<EchoResponse> {
    let mut normalized_headers = BTreeMap::new();
    for (name, val) in &headers {
        normalized_headers.insert(
            name.as_str().to_ascii_lowercase(),
            val.to_str().unwrap_or("<non-utf8>").to_string(),
        );
    }

    let json = if body.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null)
    };

    Json(EchoResponse {
        ok: true,
        token: "tok_torr_42",
        method: method.as_str().to_string(),
        headers: normalized_headers,
        query,
        json,
    })
}
