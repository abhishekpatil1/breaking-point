//! Calibration tests proving open-loop coordinated-omission accuracy against `torr-testbench`.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use torr_load::{ClosedLoopConfig, OpenLoopConfig, run_closed_loop, run_open_loop};
use torr_metrics::TrustLevel;
use torr_spec::ResolvedRequest;
use torr_testbench::{TestbenchConfig, spawn};

fn work_request(url: String) -> Arc<ResolvedRequest> {
    Arc::new(ResolvedRequest {
        name: "testbench-work".to_string(),
        method: "GET".to_string(),
        url,
        query: BTreeMap::new(),
        headers: BTreeMap::new(),
        body: None,
        timeout: Duration::from_secs(5),
        follow_redirects: true,
        assertions: Vec::new(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn open_loop_captures_periodic_stalls_while_closed_loop_omits_them() {
    let stall_cfg = TestbenchConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        base_latency: Duration::from_millis(5),
        stall_every: Some(Duration::from_secs(2)),
        stall_duration: Duration::from_millis(200),
    };

    let tb_closed = spawn(stall_cfg).await.unwrap();
    let closed = run_closed_loop(
        work_request(tb_closed.url("/work")),
        ClosedLoopConfig {
            vus: 1,
            duration: Duration::from_millis(2500),
            graceful_stop: Duration::from_secs(2),
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    tb_closed.shutdown().await;

    let tb_open = spawn(stall_cfg).await.unwrap();
    let open = run_open_loop(
        work_request(tb_open.url("/work")),
        OpenLoopConfig {
            rate_per_sec: 50.0,
            duration: Duration::from_millis(2500),
            max_vus: 64,
            graceful_stop: Duration::from_secs(2),
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();
    tb_open.shutdown().await;

    eprintln!(
        "closed-loop: total={} errors={} p50={:.2}ms p95={:.2}ms p99={:.2}ms",
        closed.total,
        closed.errors,
        closed.latency_ms.p50,
        closed.latency_ms.p95,
        closed.latency_ms.p99
    );
    eprintln!(
        "open-loop:   total={} errors={} dropped={} p50={:.2}ms p95={:.2}ms p99={:.2}ms service_p99={:.2}ms lag_p99={:.2}ms trust={:?}",
        open.total,
        open.errors,
        open.dropped_iterations,
        open.latency_ms.p50,
        open.latency_ms.p95,
        open.latency_ms.p99,
        open.service_latency_ms.p99,
        open.schedule_lag_ms.as_ref().map_or(0.0, |l| l.p99),
        open.trust
    );

    assert_eq!(closed.errors, 0);
    // On Windows' default 15.6 ms timer tick, a 5 ms server sleep rounds up to ~15.6 ms
    // (~145–155 reqs in 2.5 s with 1 VU), whereas 1 ms timers yield ~400+ reqs.
    assert!(closed.total >= 100, "closed total={}", closed.total);
    assert!(
        closed.latency_ms.p99 < 50.0,
        "closed-loop p99 unexpectedly high: {:.2}ms",
        closed.latency_ms.p99
    );

    assert_eq!(open.errors, 0);
    assert!(open.total >= 100, "open total={}", open.total);
    assert_eq!(open.dropped_iterations, 0);
    assert!(
        open.latency_ms.p99 >= 140.0,
        "open-loop CO-corrected p99 did not capture injected 200ms stall: {:.2}ms",
        open.latency_ms.p99
    );
    assert!(
        open.latency_ms.p99 > closed.latency_ms.p99 * 5.0,
        "expected open p99 ({:.2}ms) > 5x closed p99 ({:.2}ms)",
        open.latency_ms.p99,
        closed.latency_ms.p99
    );
    let trust = open.trust.as_ref().expect("open-loop populates trust");
    assert_eq!(
        trust.level,
        TrustLevel::Green,
        "unexpected trust degradation: {trust:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn open_loop_flags_generator_saturation_in_trust_score() {
    let tb = spawn(TestbenchConfig {
        bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        base_latency: Duration::from_millis(20),
        stall_every: None,
        stall_duration: Duration::from_millis(0),
    })
    .await
    .unwrap();

    let summary = run_open_loop(
        work_request(tb.url("/work")),
        OpenLoopConfig {
            rate_per_sec: 200.0,
            duration: Duration::from_millis(500),
            max_vus: 1,
            graceful_stop: Duration::from_secs(1),
        },
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let trust = summary
        .trust
        .as_ref()
        .expect("open-loop populates trust report");
    eprintln!(
        "saturation: total={} dropped={} trust={:?}",
        summary.total, summary.dropped_iterations, trust
    );

    assert!(summary.dropped_iterations > 0);
    assert_ne!(trust.level, TrustLevel::Green);
    assert!(!trust.reasons.is_empty());

    tb.shutdown().await;
}
