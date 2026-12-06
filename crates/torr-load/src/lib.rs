//! Closed-loop and open-loop load execution engine for Torr.

#![forbid(unsafe_code)]

pub mod closed_loop;
pub mod config;
pub mod error;
pub mod open_loop;
pub mod request;
pub mod snapshot;

pub use closed_loop::{run_closed_loop, run_closed_loop_with_progress};
pub use config::{ClosedLoopConfig, OpenLoopConfig};
pub use error::LoadError;
pub use open_loop::{run_open_loop, run_open_loop_with_progress};
pub use request::{PreparedRequest, build_http_client, execute_prepared};
pub use snapshot::LoadSnapshot;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_util::sync::CancellationToken;
    use torr_spec::ResolvedRequest;

    use super::*;

    async fn spawn_mock_http_server() -> (SocketAddr, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        tokio::spawn(async move {
            while !stop_flag.load(Ordering::Relaxed) {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let conn_stop = Arc::clone(&stop_flag);
                tokio::spawn(async move {
                    let mut buf = [0_u8; 1024];
                    while !conn_stop.load(Ordering::Relaxed) {
                        let Ok(n) = socket.read(&mut buf).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok";
                        if socket.write_all(resp).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });

        (addr, stop)
    }

    fn loopback_get_request(addr: SocketAddr) -> Arc<ResolvedRequest> {
        Arc::new(ResolvedRequest {
            name: "mock-get".to_string(),
            method: "GET".to_string(),
            url: format!("http://{addr}/ping"),
            query: BTreeMap::new(),
            headers: BTreeMap::new(),
            body: None,
            timeout: Duration::from_secs(2),
            follow_redirects: true,
            assertions: Vec::new(),
        })
    }

    #[tokio::test]
    async fn closed_loop_executes_requests_and_honors_cancellation() {
        let (addr, stop) = spawn_mock_http_server().await;
        let req = loopback_get_request(addr);

        let summary = run_closed_loop(
            Arc::clone(&req),
            ClosedLoopConfig {
                vus: 4,
                duration: Duration::from_millis(250),
                graceful_stop: Duration::from_millis(500),
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

        assert!(summary.total > 0);
        assert_eq!(summary.errors, 0);
        assert_eq!(summary.ok, summary.total);
        assert!(summary.rps > 0.0);

        let cancel = CancellationToken::new();
        let cancel_trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            cancel_trigger.cancel();
        });

        let cancelled = run_closed_loop(
            req,
            ClosedLoopConfig {
                vus: 2,
                duration: Duration::from_secs(10),
                graceful_stop: Duration::from_millis(200),
            },
            cancel,
        )
        .await
        .unwrap();

        assert!(cancelled.duration_secs < 2.0);
        stop.store(true, Ordering::Relaxed);
    }

    #[tokio::test]
    async fn closed_loop_publishes_progress_snapshots() {
        let (addr, stop) = spawn_mock_http_server().await;
        let req = loopback_get_request(addr);
        let (tx, rx) = tokio::sync::watch::channel(None);

        let summary = run_closed_loop_with_progress(
            req,
            ClosedLoopConfig {
                vus: 2,
                duration: Duration::from_millis(450),
                graceful_stop: Duration::from_millis(300),
            },
            CancellationToken::new(),
            Some(tx),
        )
        .await
        .unwrap();

        let _ = rx.has_changed();
        let last = rx.borrow().clone().expect("expected final LoadSnapshot");
        assert_eq!(last.target_duration, Duration::from_millis(450));
        assert_eq!(last.summary.total, summary.total);
        assert!(last.recent_rps >= 0.0);

        stop.store(true, Ordering::Relaxed);
    }
}
