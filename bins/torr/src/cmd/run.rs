//! Declarative single-request and multi-step flow execution (`torr run`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Args;
use reqwest::{Client, Method, redirect::Policy};
use serde::Serialize;
use serde_json::Value;
use torr_expr::{CompiledExpr, EnvContext, EvalContext, ResponseContext};
use torr_spec::{
    AssertionSpec, EnvSpec, FieldMatcher, FlowStepSpec, MatcherCondition, RequestSpec,
    ResolvedBody, ResolvedRequest, VarResolver, WorkspaceSpec, find_workspace_root, load_env,
    load_flow, load_request, load_workspace,
};

/// Arguments for the `torr run` subcommand.
#[derive(Debug, Clone, Args)]
pub struct RunArgs {
    /// Path to a declarative `.req.yaml` or `.flow.yaml` file.
    pub file: PathBuf,
    /// Target environment name (loads `environments/<name>.env.yaml`).
    #[arg(short = 'e', long = "env")]
    pub env: Option<String>,
    /// Variable override in `KEY=VALUE` format (repeatable, highest precedence).
    #[arg(long = "var", value_name = "KEY=VALUE")]
    pub vars: Vec<String>,
    /// Emit machine-readable JSON output matching the Torr functional result contract.
    #[arg(long)]
    pub json: bool,
}

/// Outcome returned by executing a declarative `.req.yaml` or `.flow.yaml` file.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// Whether all assertions and extractions passed.
    pub passed: bool,
    /// Structured functional result payload.
    pub result: RunResultPayload,
}

/// Unified JSON payload emitted by `torr run --json`.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum RunResultPayload {
    /// Result of a single `.req.yaml` execution.
    Single(FunctionalResult),
    /// Result of a multi-step `.flow.yaml` execution.
    Flow(FlowResult),
}

/// Structured single-request functional test result (`docs/04-spec.md` §10).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionalResult {
    /// Spec version (`"0.1"`).
    pub torr: &'static str,
    /// Result payload kind (`"functional-result"`).
    pub kind: &'static str,
    /// Request display name.
    pub name: String,
    /// Verdict (`"passed"` or `"failed"`).
    pub verdict: &'static str,
    /// Summary counts and duration.
    pub summary: RunSummary,
    /// Captured HTTP response snapshot.
    pub response: ResponseSnapshot,
    /// Per-assertion outcome checks.
    pub checks: Vec<AssertionCheck>,
    /// Extracted variables from `extract:` rules.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extracted: BTreeMap<String, Value>,
    /// List of failed assertions (empty when `passed`).
    pub failures: Vec<AssertionFailure>,
}

/// Structured multi-step flow test result (`docs/04-spec.md` §10).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowResult {
    /// Spec version (`"0.1"`).
    pub torr: &'static str,
    /// Result payload kind (`"functional-result"`).
    pub kind: &'static str,
    /// Flow display name.
    pub name: String,
    /// Verdict (`"passed"` or `"failed"`).
    pub verdict: &'static str,
    /// Flow summary counts and total duration.
    pub summary: FlowSummary,
    /// Executed steps in order.
    pub steps: Vec<StepResult>,
    /// Aggregated failures across executed steps.
    pub failures: Vec<FlowFailure>,
}

/// Assertion count, step count, and latency summary for a flow run.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowSummary {
    /// Total assertions evaluated across executed steps.
    pub total: usize,
    /// Passed assertion count.
    pub passed: usize,
    /// Failed assertion count.
    pub failed: usize,
    /// Total number of steps defined in the flow.
    pub steps_total: usize,
    /// Number of steps that passed.
    pub steps_passed: usize,
    /// Number of executed steps that failed.
    pub steps_failed: usize,
    /// Total flow execution duration in milliseconds.
    pub duration_ms: f64,
}

/// Per-step execution record within [`FlowResult`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepResult {
    /// Step ID (or generated `step-<N>`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Resolved HTTP method.
    pub method: String,
    /// Resolved target URL.
    pub url: String,
    /// Whether this step passed all assertions and extractions.
    pub passed: bool,
    /// Step round-trip duration in milliseconds.
    pub duration_ms: f64,
    /// Captured HTTP response snapshot.
    pub response: ResponseSnapshot,
    /// Individual assertion outcomes.
    pub assertions: Vec<AssertionCheck>,
    /// Variables extracted by this step.
    pub extracted: BTreeMap<String, Value>,
    /// Failures recorded in this step.
    pub failures: Vec<AssertionFailure>,
}

/// Flow-level failure entry identifying the step path (`<file>#<step_id>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowFailure {
    /// Step locator (`<flow_file>#<step_id>`).
    pub path: String,
    /// Failing assertion or extraction expression.
    pub assertion: String,
    /// Failure diagnostic message.
    pub message: String,
}

/// Assertion count and latency summary.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    /// Total assertions evaluated.
    pub total: usize,
    /// Passed assertion count.
    pub passed: usize,
    /// Failed assertion count.
    pub failed: usize,
    /// Request round-trip duration in milliseconds.
    pub duration_ms: f64,
}

/// HTTP response snapshot included in functional results.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResponseSnapshot {
    /// HTTP status code.
    pub status: u16,
    /// Response headers (lowercase names).
    pub headers: BTreeMap<String, String>,
    /// Raw response body text.
    pub body: String,
}

/// Individual assertion check outcome (passed or failed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionCheck {
    /// Assertion expression or shorthand label.
    pub assertion: String,
    /// Whether the check passed.
    pub passed: bool,
    /// Failure diagnostic when `passed == false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Diagnostic details for one failed assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionFailure {
    /// Assertion expression or matcher label.
    pub assertion: String,
    /// Human-readable failure reason.
    pub message: String,
}

/// Workspace manifest, environment spec, and layered variable resolver for a target file.
pub struct LoadedWorkspaceContext {
    /// Loaded workspace manifest when running inside a `torr.yaml` workspace.
    pub workspace: Option<WorkspaceSpec>,
    /// Loaded environment spec when selected.
    pub env_spec: Option<EnvSpec>,
    /// CLI `--var KEY=VALUE` overrides parsed into key-value pairs.
    pub cli_overrides: BTreeMap<String, String>,
    /// Variable resolver initialized with workspace, environment, and CLI override layers.
    pub resolver: VarResolver,
}

impl LoadedWorkspaceContext {
    fn to_env_context(&self) -> EnvContext {
        match &self.env_spec {
            Some(env) => EnvContext {
                name: Some(env.name.clone()),
                protected: env.protected,
                vars: env.vars.clone(),
            },
            None => EnvContext::default(),
        }
    }
}

/// Parses `--var KEY=VALUE` overrides into an ordered map.
pub fn parse_var_overrides(raw_vars: &[String]) -> Result<BTreeMap<String, String>> {
    let mut overrides = BTreeMap::new();
    for entry in raw_vars {
        let Some((key, val)) = entry.split_once('=') else {
            bail!("invalid --var argument '{entry}': expected KEY=VALUE");
        };
        let trimmed_key = key.trim();
        if trimmed_key.is_empty() {
            bail!("invalid --var argument '{entry}': variable name cannot be empty");
        }
        overrides.insert(trimmed_key.to_string(), val.to_string());
    }
    Ok(overrides)
}

/// Loads workspace/environment context for `target_path`.
pub fn load_workspace_context(
    target_path: &Path,
    env_override: Option<&str>,
    raw_vars: &[String],
) -> Result<LoadedWorkspaceContext> {
    let ws_root = find_workspace_root(target_path);
    let workspace = match &ws_root {
        Some(root) => Some(load_workspace(&root.join("torr.yaml"))?),
        None => None,
    };

    let selected_env = env_override.map(str::to_string).or_else(|| {
        workspace
            .as_ref()
            .and_then(|ws| ws.default_environment.clone())
    });

    let env_spec: Option<EnvSpec> = match (selected_env, &ws_root) {
        (Some(env_name), Some(root)) => {
            let env_path = root
                .join("environments")
                .join(format!("{env_name}.env.yaml"));
            if env_path.is_file() {
                Some(load_env(&env_path)?)
            } else if env_override.is_some() {
                bail!(
                    "environment '{env_name}' not found at {}",
                    env_path.display()
                );
            } else {
                bail!(
                    "workspace defaultEnvironment '{env_name}' not found at {}",
                    env_path.display()
                );
            }
        }
        (Some(env_name), None) => {
            bail!(
                "--env '{env_name}' specified, but no torr.yaml workspace root found above {}",
                target_path.display()
            );
        }
        (None, _) => None,
    };

    let cli_overrides = parse_var_overrides(raw_vars)?;
    let resolver = VarResolver::from_layers(workspace.as_ref(), env_spec.as_ref(), &cli_overrides)?;

    Ok(LoadedWorkspaceContext {
        workspace,
        env_spec,
        cli_overrides,
        resolver,
    })
}

/// Loads workspace/environment context and resolves a `.req.yaml` file.
pub fn resolve_request_file(
    req_path: &Path,
    env_override: Option<&str>,
    raw_vars: &[String],
) -> Result<(ResolvedRequest, Option<WorkspaceSpec>)> {
    let spec = load_request(req_path)?;
    let ctx = load_workspace_context(req_path, env_override, raw_vars)?;
    let resolved = spec.resolve(
        &ctx.resolver,
        ctx.workspace.as_ref().and_then(|ws| ws.defaults.as_ref()),
    )?;

    Ok((resolved, ctx.workspace))
}

/// Executes a declarative `.req.yaml` or `.flow.yaml` file and verifies assertions.
pub async fn execute(args: &RunArgs) -> Result<RunOutcome> {
    let outcome = if is_flow_spec_path(&args.file) {
        execute_flow_file(args).await?
    } else {
        execute_single_request(args).await?
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome.result)?);
    }

    Ok(outcome)
}

fn is_flow_spec_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.ends_with(".flow.yaml") || text.ends_with(".flow.yml")
}

async fn execute_single_request(args: &RunArgs) -> Result<RunOutcome> {
    let spec = load_request(&args.file)?;
    let mut ctx = load_workspace_context(&args.file, args.env.as_deref(), &args.vars)?;
    let defaults = ctx.workspace.as_ref().and_then(|ws| ws.defaults.as_ref());
    let env_ctx = ctx.to_env_context();

    let step_exec = execute_request_step(
        &spec,
        &spec.assert,
        &spec.extract,
        defaults,
        &mut ctx.resolver,
        &env_ctx,
    )
    .await?;

    let passed_count = step_exec.checks.iter().filter(|c| c.passed).count();
    let total = step_exec.checks.len();
    let failed = step_exec.failures.len();
    let passed = failed == 0;

    let result = FunctionalResult {
        torr: "0.1",
        kind: "functional-result",
        name: spec.name,
        verdict: if passed { "passed" } else { "failed" },
        summary: RunSummary {
            total,
            passed: passed_count,
            failed,
            duration_ms: step_exec.duration_ms,
        },
        response: step_exec.response,
        checks: step_exec.checks,
        extracted: step_exec.extracted,
        failures: step_exec.failures,
    };

    if !args.json {
        let badge = if passed { "PASS" } else { "FAIL" };
        println!(
            "{badge} {} {} -> HTTP {} ({:.1} ms) [{}/{} assertions passed]",
            step_exec.method,
            step_exec.url,
            result.response.status,
            result.summary.duration_ms,
            result.summary.passed,
            result.summary.total,
        );
        print_step_details(&result.checks, &result.extracted, "  ");
    }

    Ok(RunOutcome {
        passed,
        result: RunResultPayload::Single(result),
    })
}

async fn execute_flow_file(args: &RunArgs) -> Result<RunOutcome> {
    let flow = load_flow(&args.file)?;
    let mut ctx = load_workspace_context(&args.file, args.env.as_deref(), &args.vars)?;

    // Layering: workspace.vars < env.vars < flow.vars < CLI --var < extracted step vars.
    for (k, v) in &flow.vars {
        ctx.resolver.set_var(k.clone(), v.clone());
    }
    for (k, v) in &ctx.cli_overrides {
        ctx.resolver.set_var(k.clone(), Value::String(v.clone()));
    }

    let defaults = ctx.workspace.as_ref().and_then(|ws| ws.defaults.as_ref());
    let env_ctx = ctx.to_env_context();
    let flow_started = Instant::now();

    let mut step_results = Vec::with_capacity(flow.steps.len());
    let mut all_failures = Vec::new();
    let mut total_assertions = 0usize;
    let mut passed_assertions = 0usize;
    let mut failed_assertions = 0usize;
    let mut steps_passed = 0usize;
    let mut steps_failed = 0usize;
    let mut all_passed = true;

    for (idx, step) in flow.steps.iter().enumerate() {
        let step_id = step.display_id(idx);
        let (mut req_spec, step_asserts, step_extract) =
            prepare_flow_step(&args.file, step, &step_id)?;
        req_spec.apply_with_overrides(&step.with)?;

        let step_name = step
            .name
            .clone()
            .unwrap_or_else(|| format!("{} ({})", step_id, req_spec.name));

        let step_exec = execute_request_step(
            &req_spec,
            &step_asserts,
            &step_extract,
            defaults,
            &mut ctx.resolver,
            &env_ctx,
        )
        .await?;

        let step_passed = step_exec.failures.is_empty();
        let step_total = step_exec.checks.len();
        let step_pass_count = step_exec.checks.iter().filter(|c| c.passed).count();
        let step_fail_count = step_exec.failures.len();

        total_assertions += step_total;
        passed_assertions += step_pass_count;
        failed_assertions += step_fail_count;

        if step_passed {
            steps_passed += 1;
        } else {
            steps_failed += 1;
            all_passed = false;
            for failure in &step_exec.failures {
                all_failures.push(FlowFailure {
                    path: format!("{}#{step_id}", args.file.display()),
                    assertion: failure.assertion.clone(),
                    message: failure.message.clone(),
                });
            }
        }

        if !args.json {
            let badge = if step_passed { "PASS" } else { "FAIL" };
            println!(
                "{badge} [{step_id}] {} {} -> HTTP {} ({:.1} ms) [{step_pass_count}/{step_total} assertions passed]",
                step_exec.method, step_exec.url, step_exec.response.status, step_exec.duration_ms,
            );
            print_step_details(&step_exec.checks, &step_exec.extracted, "    ");
        }

        step_results.push(StepResult {
            id: step_id,
            name: step_name,
            method: step_exec.method,
            url: step_exec.url,
            passed: step_passed,
            duration_ms: step_exec.duration_ms,
            response: step_exec.response,
            assertions: step_exec.checks,
            extracted: step_exec.extracted,
            failures: step_exec.failures,
        });

        if !step_passed {
            break;
        }
    }

    let flow_duration_ms = flow_started.elapsed().as_secs_f64() * 1000.0;
    let steps_total = flow.steps.len();

    let result = FlowResult {
        torr: "0.1",
        kind: "functional-result",
        name: flow.name.clone(),
        verdict: if all_passed { "passed" } else { "failed" },
        summary: FlowSummary {
            total: total_assertions,
            passed: passed_assertions,
            failed: failed_assertions,
            steps_total,
            steps_passed,
            steps_failed,
            duration_ms: flow_duration_ms,
        },
        steps: step_results,
        failures: all_failures,
    };

    if !args.json {
        let badge = if all_passed { "PASS" } else { "FAIL" };
        println!(
            "{badge} flow '{}' ({steps_passed}/{steps_total} steps passed, {passed_assertions}/{total_assertions} assertions passed, {flow_duration_ms:.1} ms)",
            flow.name
        );
    }

    Ok(RunOutcome {
        passed: all_passed,
        result: RunResultPayload::Flow(result),
    })
}

fn prepare_flow_step(
    flow_path: &Path,
    step: &FlowStepSpec,
    step_id: &str,
) -> Result<(RequestSpec, Vec<AssertionSpec>, BTreeMap<String, String>)> {
    if let Some(ref_path) = &step.request_ref {
        let resolved_ref = resolve_step_ref(flow_path, ref_path);
        let req_spec = load_request(&resolved_ref)
            .with_context(|| format!("failed loading request ref for step '{step_id}'"))?;

        let asserts = if step.assert.is_empty() {
            req_spec.assert.clone()
        } else {
            step.assert.clone()
        };

        let mut merged_extract = req_spec.extract.clone();
        for (k, v) in &step.extract {
            merged_extract.insert(k.clone(), v.clone());
        }

        return Ok((req_spec, asserts, merged_extract));
    }

    if let Some(inline) = &step.request {
        let req_spec = RequestSpec {
            torr: "0.1".to_string(),
            kind: "request".to_string(),
            name: step.name.clone().unwrap_or_else(|| step_id.to_string()),
            description: None,
            tags: Vec::new(),
            http: inline.http.clone(),
            assert: inline.assert.clone(),
            extract: inline.extract.clone(),
            extensions: BTreeMap::new(),
        };

        let mut asserts = inline.assert.clone();
        asserts.extend(step.assert.iter().cloned());

        let mut merged_extract = inline.extract.clone();
        for (k, v) in &step.extract {
            merged_extract.insert(k.clone(), v.clone());
        }

        return Ok((req_spec, asserts, merged_extract));
    }

    bail!("flow step '{step_id}' has neither 'ref' nor 'request'")
}

fn resolve_step_ref(flow_path: &Path, step_ref: &Path) -> PathBuf {
    if step_ref.is_absolute() {
        return step_ref.to_path_buf();
    }
    if let Some(parent) = flow_path.parent() {
        let relative = parent.join(step_ref);
        if relative.is_file() {
            return relative;
        }
    }
    if let Some(root) = find_workspace_root(flow_path) {
        let from_root = root.join(step_ref);
        if from_root.is_file() {
            return from_root;
        }
    }
    flow_path
        .parent()
        .map_or_else(|| step_ref.to_path_buf(), |p| p.join(step_ref))
}

struct StepExecution {
    method: String,
    url: String,
    duration_ms: f64,
    response: ResponseSnapshot,
    checks: Vec<AssertionCheck>,
    extracted: BTreeMap<String, Value>,
    failures: Vec<AssertionFailure>,
}

struct CompiledAssertions {
    compiled_exprs: Vec<(usize, CompiledExpr)>,
}

async fn execute_request_step(
    req_spec: &RequestSpec,
    assertions: &[AssertionSpec],
    extract_rules: &BTreeMap<String, String>,
    defaults: Option<&torr_spec::WorkspaceDefaults>,
    resolver: &mut VarResolver,
    env_ctx: &EnvContext,
) -> Result<StepExecution> {
    let compiled_extracts = compile_extracts(extract_rules)?;
    let compiled_asserts = compile_assertions(assertions)?;
    let resolved = req_spec.resolve(resolver, defaults)?;

    let (status, raw_headers, body_text, duration_ms) = send_http_request(&resolved).await?;

    let mut eval_ctx = EvalContext::new()
        .with_response(ResponseContext::from_raw(
            status,
            raw_headers.iter().cloned(),
            &body_text,
            duration_ms,
        ))
        .with_vars(resolver.vars_as_json())
        .with_env(env_ctx.clone());

    let mut checks = Vec::new();
    let mut failures = Vec::new();
    let mut extracted = BTreeMap::new();

    for (var_name, compiled) in &compiled_extracts {
        match compiled.eval(&eval_ctx) {
            Ok(val) => {
                extracted.insert(var_name.clone(), val.clone());
                resolver.set_var(var_name.clone(), val.clone());
                eval_ctx.vars.insert(var_name.clone(), val);
            }
            Err(err) => {
                let msg = err.to_string();
                let label = format!("extract.{var_name}");
                failures.push(AssertionFailure {
                    assertion: label.clone(),
                    message: msg.clone(),
                });
                checks.push(AssertionCheck {
                    assertion: label,
                    passed: false,
                    message: Some(msg),
                });
            }
        }
    }

    let assert_checks = evaluate_compiled_assertions(
        assertions,
        &compiled_asserts,
        status,
        &raw_headers,
        &body_text,
        &eval_ctx,
    );
    for check in assert_checks {
        if !check.passed {
            failures.push(AssertionFailure {
                assertion: check.assertion.clone(),
                message: check.message.clone().unwrap_or_default(),
            });
        }
        checks.push(check);
    }

    let headers_map: BTreeMap<String, String> = raw_headers
        .into_iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v))
        .collect();

    Ok(StepExecution {
        method: resolved.method,
        url: resolved.url,
        duration_ms,
        response: ResponseSnapshot {
            status,
            headers: headers_map,
            body: body_text,
        },
        checks,
        extracted,
        failures,
    })
}

async fn send_http_request(
    resolved: &ResolvedRequest,
) -> Result<(u16, Vec<(String, String)>, String, f64)> {
    let redirect_policy = if resolved.follow_redirects {
        Policy::default()
    } else {
        Policy::none()
    };

    let client = Client::builder()
        .timeout(resolved.timeout)
        .redirect(redirect_policy)
        .build()
        .context("failed to build HTTP client")?;

    let method = Method::from_bytes(resolved.method.as_bytes())
        .with_context(|| format!("invalid HTTP method '{}'", resolved.method))?;

    let mut req = client.request(method, &resolved.url);
    if !resolved.query.is_empty() {
        let pairs: Vec<(&str, &str)> = resolved
            .query
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        req = req.query(&pairs);
    }

    for (key, val) in &resolved.headers {
        req = req.header(key.as_str(), val.as_str());
    }

    if let Some(body) = &resolved.body {
        req = match body {
            ResolvedBody::Json(val) => req.json(val),
            ResolvedBody::Text(text) => req.body(text.clone()),
            ResolvedBody::Form(form) => req.form(form),
        };
    }

    let started = Instant::now();
    let response = req
        .send()
        .await
        .with_context(|| format!("request to {} failed", resolved.url))?;
    let status = response.status().as_u16();
    let raw_headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                v.to_str().unwrap_or("<non-utf8>").to_string(),
            )
        })
        .collect();
    let body_text = response
        .text()
        .await
        .with_context(|| format!("failed reading response body from {}", resolved.url))?;
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;

    Ok((status, raw_headers, body_text, duration_ms))
}

fn compile_extracts(extracts: &BTreeMap<String, String>) -> Result<Vec<(String, CompiledExpr)>> {
    let mut compiled = Vec::with_capacity(extracts.len());
    for (name, expr) in extracts {
        compiled.push((name.clone(), CompiledExpr::compile(expr)?));
    }
    Ok(compiled)
}

fn compile_assertions(assertions: &[AssertionSpec]) -> Result<CompiledAssertions> {
    let mut compiled_exprs = Vec::new();
    for (idx, spec) in assertions.iter().enumerate() {
        if let AssertionSpec::Expr(expr) = spec {
            compiled_exprs.push((idx, CompiledExpr::compile(expr)?));
        }
    }
    Ok(CompiledAssertions { compiled_exprs })
}

fn print_step_details(
    checks: &[AssertionCheck],
    extracted: &BTreeMap<String, Value>,
    indent: &str,
) {
    for check in checks {
        if check.passed {
            println!("{indent}+ {}", check.assertion);
        } else {
            let msg = check.message.as_deref().unwrap_or("failed");
            println!("{indent}x {}: {msg}", check.assertion);
        }
    }
    for (k, v) in extracted {
        println!("{indent}~ extract {k} = {v}");
    }
}

/// Evaluates declarative assertions against an HTTP response with full CEL context, propagating
/// compile errors so invalid expressions surface as exit code 10.
#[cfg(test)]
fn evaluate_assertions_checked(
    assertions: &[AssertionSpec],
    status: u16,
    headers: &[(String, String)],
    body_text: &str,
    duration_ms: f64,
    vars: &BTreeMap<String, Value>,
    env: &EnvContext,
) -> Result<Vec<AssertionCheck>> {
    let compiled = compile_assertions(assertions)?;
    let eval_ctx = EvalContext::new()
        .with_response(ResponseContext::from_raw(
            status,
            headers.iter().cloned(),
            body_text,
            duration_ms,
        ))
        .with_vars(vars.clone())
        .with_env(env.clone());

    Ok(evaluate_compiled_assertions(
        assertions, &compiled, status, headers, body_text, &eval_ctx,
    ))
}

/// Evaluates declarative assertions against an HTTP response status, headers, and body.
#[cfg(test)]
#[must_use]
fn evaluate_assertions(
    assertions: &[AssertionSpec],
    status: u16,
    headers: &[(String, String)],
    body_text: &str,
) -> Vec<AssertionFailure> {
    match evaluate_assertions_checked(
        assertions,
        status,
        headers,
        body_text,
        0.0,
        &BTreeMap::new(),
        &EnvContext::default(),
    ) {
        Ok(checks) => checks
            .into_iter()
            .filter(|c| !c.passed)
            .map(|c| AssertionFailure {
                assertion: c.assertion,
                message: c.message.unwrap_or_default(),
            })
            .collect(),
        Err(err) => vec![AssertionFailure {
            assertion: "compile".to_string(),
            message: err.to_string(),
        }],
    }
}

fn evaluate_compiled_assertions(
    assertions: &[AssertionSpec],
    compiled: &CompiledAssertions,
    status: u16,
    headers: &[(String, String)],
    body_text: &str,
    eval_ctx: &EvalContext,
) -> Vec<AssertionCheck> {
    let mut checks = Vec::new();
    let parsed_json: Option<std::result::Result<Value, serde_json::Error>> = if assertions
        .iter()
        .any(|a| matches!(a, AssertionSpec::Body(_)))
    {
        Some(serde_json::from_str::<Value>(body_text))
    } else {
        None
    };

    for (idx, spec) in assertions.iter().enumerate() {
        match spec {
            AssertionSpec::Status(expected) => {
                let label = format!("status == {}", expected.status);
                if status == expected.status {
                    checks.push(AssertionCheck {
                        assertion: label,
                        passed: true,
                        message: None,
                    });
                } else {
                    checks.push(AssertionCheck {
                        assertion: label,
                        passed: false,
                        message: Some(format!(
                            "expected HTTP status {}, got {status}",
                            expected.status
                        )),
                    });
                }
            }
            AssertionSpec::Header(header_spec) => {
                for (name, matcher) in &header_spec.header {
                    let found = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| Value::String(v.clone()));
                    let label = format!("header.{name}");
                    match evaluate_matcher(found.as_ref(), matcher) {
                        Ok(()) => checks.push(AssertionCheck {
                            assertion: label,
                            passed: true,
                            message: None,
                        }),
                        Err(msg) => checks.push(AssertionCheck {
                            assertion: label,
                            passed: false,
                            message: Some(format!("header '{name}' {msg}")),
                        }),
                    }
                }
            }
            AssertionSpec::Body(body_spec) => {
                let json_doc = match parsed_json.as_ref() {
                    Some(Ok(doc)) => Some(doc),
                    Some(Err(err)) => {
                        for path in body_spec.body.keys() {
                            checks.push(AssertionCheck {
                                assertion: format!("body.{path}"),
                                passed: false,
                                message: Some(format!("response body is not valid JSON: {err}")),
                            });
                        }
                        continue;
                    }
                    None => None,
                };

                if let Some(doc) = json_doc {
                    for (path, matcher) in &body_spec.body {
                        let actual = extract_json_path(doc, path);
                        let label = format!("body.{path}");
                        match evaluate_matcher(actual, matcher) {
                            Ok(()) => checks.push(AssertionCheck {
                                assertion: label,
                                passed: true,
                                message: None,
                            }),
                            Err(msg) => checks.push(AssertionCheck {
                                assertion: label,
                                passed: false,
                                message: Some(format!("JSON path '{path}' {msg}")),
                            }),
                        }
                    }
                }
            }
            AssertionSpec::Expr(expr) => {
                let expr_prog = compiled
                    .compiled_exprs
                    .iter()
                    .find(|(compiled_idx, _)| *compiled_idx == idx)
                    .map(|(_, program)| program);

                let check = match expr_prog {
                    Some(program) => match program.eval_bool(eval_ctx) {
                        Ok(true) => AssertionCheck {
                            assertion: expr.clone(),
                            passed: true,
                            message: None,
                        },
                        Ok(false) => AssertionCheck {
                            assertion: expr.clone(),
                            passed: false,
                            message: Some("expression evaluated to false".to_string()),
                        },
                        Err(err) => AssertionCheck {
                            assertion: expr.clone(),
                            passed: false,
                            message: Some(err.to_string()),
                        },
                    },
                    None => AssertionCheck {
                        assertion: expr.clone(),
                        passed: false,
                        message: Some("missing compiled expression".to_string()),
                    },
                };
                checks.push(check);
            }
        }
    }

    checks
}

fn evaluate_matcher(
    actual: Option<&Value>,
    matcher: &FieldMatcher,
) -> std::result::Result<(), String> {
    match matcher {
        FieldMatcher::Exact(expected) => match actual {
            Some(val) if val == expected => Ok(()),
            Some(val) => Err(format!("expected {expected}, got {val}")),
            None => Err(format!("expected {expected}, but value was missing")),
        },
        FieldMatcher::Condition(cond) => evaluate_condition(actual, cond),
    }
}

fn evaluate_condition(
    actual: Option<&Value>,
    cond: &MatcherCondition,
) -> std::result::Result<(), String> {
    if let Some(should_exist) = cond.exists {
        let is_present = actual.is_some_and(|v| !v.is_null());
        if is_present != should_exist {
            return if should_exist {
                Err("expected value to exist, but it was missing or null".to_string())
            } else {
                Err(format!(
                    "expected value not to exist, but found {}",
                    actual.unwrap_or(&Value::Null)
                ))
            };
        }
    }

    if let Some(expected) = &cond.equals {
        match actual {
            Some(val) if val == expected => {}
            Some(val) => return Err(format!("expected {expected}, got {val}")),
            None => return Err(format!("expected {expected}, but value was missing")),
        }
    }

    if let Some(forbidden) = &cond.not_equals {
        match actual {
            Some(val) if val == forbidden => {
                return Err(format!(
                    "expected value not equal to {forbidden}, got {val}"
                ));
            }
            Some(_) => {}
            None => {
                return Err(format!(
                    "expected value not equal to {forbidden}, but value was missing"
                ));
            }
        }
    }

    if let Some(needle) = &cond.contains {
        match actual {
            Some(Value::String(haystack)) if haystack.contains(needle) => {}
            Some(Value::String(haystack)) => {
                return Err(format!("expected '{haystack}' to contain '{needle}'"));
            }
            Some(other) => {
                let rendered = other.to_string();
                if !rendered.contains(needle) {
                    return Err(format!("expected {rendered} to contain '{needle}'"));
                }
            }
            None => {
                return Err(format!(
                    "expected value containing '{needle}', but it was missing"
                ));
            }
        }
    }

    Ok(())
}

/// Extracts a value at a JSONPath expression (`$.a.b`, `$.items[0].id`, `$["headers"]["X-Test"]`).
fn extract_json_path<'a>(root: &'a Value, raw_path: &str) -> Option<&'a Value> {
    let trimmed = raw_path.trim();
    let mut rest = if trimmed == "$" {
        return Some(root);
    } else if let Some(after_dollar) = trimmed.strip_prefix('$') {
        after_dollar
    } else {
        trimmed
    };

    let mut current = root;
    while !rest.is_empty() {
        if let Some(after_dot) = rest.strip_prefix('.') {
            let next_delim = after_dot.find(['.', '[']).unwrap_or(after_dot.len());
            let key = &after_dot[..next_delim];
            if key.is_empty() {
                return None;
            }
            current = current.get(key)?;
            rest = &after_dot[next_delim..];
        } else if let Some(after_bracket) = rest.strip_prefix('[') {
            let close_idx = after_bracket.find(']')?;
            let inside = after_bracket[..close_idx].trim();
            if (inside.starts_with('"') && inside.ends_with('"') && inside.len() >= 2)
                || (inside.starts_with('\'') && inside.ends_with('\'') && inside.len() >= 2)
            {
                let key = &inside[1..inside.len() - 1];
                current = current.get(key)?;
            } else {
                let index: usize = inside.parse().ok()?;
                current = current.get(index)?;
            }
            rest = &after_bracket[close_idx + 1..];
        } else {
            let next_delim = rest.find(['.', '[']).unwrap_or(rest.len());
            let key = &rest[..next_delim];
            current = current.get(key)?;
            rest = &rest[next_delim..];
        }
    }

    Some(current)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;
    use torr_expr::ExprError;
    use torr_spec::parse_request_str;

    use super::*;

    #[test]
    fn evaluates_status_header_and_nested_body_assertions() {
        let yaml = r#"
torr: "0.1"
kind: request
name: Assert test
http:
  method: POST
  url: https://example.com/items
assert:
  - status: 201
  - header:
      content-type:
        contains: application/json
      x-request-id:
        equals: req-42
  - body:
      "$.user.email": "alice@example.com"
      "$.items[1].name":
        equals: widget
      "$.items[0].id":
        exists: true
      "$.deletedAt":
        exists: false
      "$.status":
        notEquals: failed
  - res.status == 201
  - res.headers["content-type"].contains("json")
  - res.body.user.email == "alice@example.com"
  - size(res.body.items) == 2
  - res.body.user.email.regex("^alice@.*\\.com$")
"#;
        let spec = parse_request_str(yaml, Path::new("req.yaml")).unwrap();
        let headers = vec![
            (
                "Content-Type".to_string(),
                "application/json; charset=utf-8".to_string(),
            ),
            ("X-Request-Id".to_string(), "req-42".to_string()),
        ];
        let body = r#"{
            "status": "ok",
            "deletedAt": null,
            "user": { "email": "alice@example.com" },
            "items": [ { "id": 10, "name": "alpha" }, { "id": 11, "name": "widget" } ]
        }"#;

        let failures = evaluate_assertions(&spec.assert, 201, &headers, body);
        assert!(failures.is_empty(), "unexpected failures: {failures:?}");
    }

    #[test]
    fn evaluates_cel_duration_vars_and_compile_errors() {
        let assertions = vec![
            AssertionSpec::Expr("res.status == 200 && res.durationMs < 200.0".to_string()),
            AssertionSpec::Expr("res.body.token == vars.expectedToken".to_string()),
            AssertionSpec::Expr("env.name == \"staging\" && size(res.body.items) == 1".to_string()),
        ];
        let vars = BTreeMap::from([("expectedToken".to_string(), json!("tok_1"))]);
        let env = EnvContext {
            name: Some("staging".to_string()),
            protected: false,
            vars: BTreeMap::new(),
        };
        let checks = evaluate_assertions_checked(
            &assertions,
            200,
            &[],
            r#"{"token": "tok_1", "items": [1]}"#,
            42.0,
            &vars,
            &env,
        )
        .unwrap();
        assert_eq!(checks.len(), 3);
        assert!(checks.iter().all(|c| c.passed));

        let bad_compile = vec![AssertionSpec::Expr("res.status ==".to_string())];
        let err = evaluate_assertions_checked(&bad_compile, 200, &[], "{}", 5.0, &vars, &env)
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ExprError>(),
            Some(ExprError::Compile { .. })
        ));
    }

    #[test]
    fn reports_assertion_failures_and_non_json_body() {
        let yaml = r#"
torr: "0.1"
kind: request
name: Failing test
http:
  method: GET
  url: https://example.com/items
assert:
  - status: 200
  - header:
      x-missing:
        exists: true
  - body:
      "$.id":
        equals: 1
"#;
        let spec = parse_request_str(yaml, Path::new("req.yaml")).unwrap();
        let failures = evaluate_assertions(&spec.assert, 500, &[], "<html>oops</html>");
        assert_eq!(failures.len(), 3);
        assert!(failures[0].message.contains("500"));
        assert!(failures[1].message.contains("missing"));
        assert!(failures[2].message.contains("not valid JSON"));
    }

    #[test]
    fn parses_var_overrides() {
        let parsed = parse_var_overrides(&[
            "baseUrl=http://127.0.0.1:8080".to_string(),
            "token=a=b=c".to_string(),
        ])
        .unwrap();
        assert_eq!(
            parsed.get("baseUrl").map(String::as_str),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(parsed.get("token").map(String::as_str), Some("a=b=c"));

        assert!(parse_var_overrides(&["missing_equals".to_string()]).is_err());
        assert!(parse_var_overrides(&["=empty_key".to_string()]).is_err());
    }
}
