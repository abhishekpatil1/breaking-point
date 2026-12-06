//! End-to-end integration tests for multi-step flow execution against `torr-testbench`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::Duration;

use serde_json::Value;
use torr_testbench::{TestbenchConfig, spawn};

fn torr_bin() -> &'static str {
    env!("CARGO_BIN_EXE_torr")
}

async fn run_torr(args: &[&str]) -> Output {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    tokio::task::spawn_blocking(move || Command::new(torr_bin()).args(&owned).output().unwrap())
        .await
        .unwrap()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn flow_runner_chains_extracted_vars_across_steps_and_supports_json_output() {
    let bench = spawn(TestbenchConfig {
        base_latency: Duration::ZERO,
        stall_every: None,
        ..TestbenchConfig::default()
    })
    .await
    .unwrap();

    let temp_root = std::env::temp_dir().join(format!(
        "torr-flow-test-{}-{}",
        std::process::id(),
        bench.addr().port()
    ));
    let _ = fs::remove_dir_all(&temp_root);
    fs::create_dir_all(&temp_root).unwrap();

    write_file(
        &temp_root.join("torr.yaml"),
        r#"
torr: "0.1"
kind: workspace
name: flow-test
defaultEnvironment: testbench
"#,
    );

    write_file(
        &temp_root.join("environments/testbench.env.yaml"),
        &format!(
            r#"
torr: "0.1"
kind: environment
name: testbench
protected: false
vars:
  baseUrl: "http://{}"
  initialTag: "step-1-seed"
"#,
            bench.addr()
        ),
    );

    write_file(
        &temp_root.join("requests/fetch-token.req.yaml"),
        r#"
torr: "0.1"
kind: request
name: Fetch echo token
http:
  method: GET
  url: "{{ baseUrl }}/echo"
  headers:
    X-Seed: "{{ initialTag }}"
"#,
    );

    write_file(
        &temp_root.join("requests/verify-chain.req.yaml"),
        r#"
torr: "0.1"
kind: request
name: Echo POST verification
http:
  method: POST
  url: "{{ baseUrl }}/echo"
  headers:
    Content-Type: application/json
  body:
    json:
      stage: 2
      token: "placeholder"
"#,
    );

    let flow_path = temp_root.join("flows/chain.flow.yaml");
    write_file(
        &flow_path,
        r#"
torr: "0.1"
kind: flow
name: Two-step extraction chain
steps:
  - id: fetch_token
    ref: ../requests/fetch-token.req.yaml
    extract:
      authToken: res.body.token
      stepOneMethod: res.body.method
    assert:
      - res.status == 200
      - res.body.ok == true
      - regex(res.body.token, "^tok_[a-z]+_[0-9]+$")
      - res.body.headers["x-seed"] == vars.initialTag
  - id: post_with_token
    ref: ../requests/verify-chain.req.yaml
    with:
      headers.X-Auth-Token: "{{ authToken }}"
      body.json.token: "{{ authToken }}"
    assert:
      - res.status == 200
      - res.body.method == "POST"
      - res.body.headers["x-auth-token"] == vars.authToken
      - res.body.json.token == vars.authToken
      - res.body.json.stage == 2
      - vars.stepOneMethod == "GET"
      - env.name == "testbench"
"#,
    );

    let flow_arg = flow_path.to_string_lossy().into_owned();
    let pretty_out = run_torr(&["run", &flow_arg]).await;
    let pretty_stdout = String::from_utf8_lossy(&pretty_out.stdout);
    let pretty_stderr = String::from_utf8_lossy(&pretty_out.stderr);
    assert!(
        pretty_out.status.success(),
        "expected exit 0, got {:?}\nstdout:\n{pretty_stdout}\nstderr:\n{pretty_stderr}",
        pretty_out.status.code()
    );
    assert!(pretty_stdout.contains("PASS [fetch_token]"));
    assert!(pretty_stdout.contains("PASS [post_with_token]"));
    assert!(pretty_stdout.contains("authToken"));

    let json_out = run_torr(&["run", "--json", &flow_arg]).await;
    let json_stdout = String::from_utf8_lossy(&json_out.stdout);
    assert!(json_out.status.success());
    let payload: Value = serde_json::from_str(&json_stdout).unwrap();
    assert_eq!(payload["kind"], "functional-result");
    assert_eq!(payload["verdict"], "passed");
    assert_eq!(payload["steps"].as_array().unwrap().len(), 2);
    assert_eq!(payload["summary"]["stepsPassed"], 2);
    assert_eq!(payload["steps"][0]["extracted"]["authToken"], "tok_torr_42");

    // Failing assertion flow must exit 1 and name the failing expression.
    let fail_flow = temp_root.join("flows/failing.flow.yaml");
    write_file(
        &fail_flow,
        r#"
torr: "0.1"
kind: flow
name: Failing flow
steps:
  - id: bad_check
    ref: ../requests/fetch-token.req.yaml
    assert:
      - res.status == 200
      - res.body.token == "wrong_token"
"#,
    );
    let fail_arg = fail_flow.to_string_lossy().into_owned();
    let fail_out = run_torr(&["run", &fail_arg]).await;
    assert_eq!(fail_out.status.code(), Some(1));
    let fail_stdout = String::from_utf8_lossy(&fail_out.stdout);
    assert!(fail_stdout.contains("res.body.token == \"wrong_token\""));

    // Invalid CEL syntax must exit 10 cleanly.
    let bad_cel_flow = temp_root.join("flows/bad-cel.flow.yaml");
    write_file(
        &bad_cel_flow,
        r#"
torr: "0.1"
kind: flow
name: Bad CEL
steps:
  - id: invalid_cel
    ref: ../requests/fetch-token.req.yaml
    assert:
      - "res.status =="
"#,
    );
    let bad_cel_arg = bad_cel_flow.to_string_lossy().into_owned();
    let bad_cel_out = run_torr(&["run", &bad_cel_arg]).await;
    assert_eq!(bad_cel_out.status.code(), Some(10));

    let _ = fs::remove_dir_all(&temp_root);
    bench.shutdown().await;
}
