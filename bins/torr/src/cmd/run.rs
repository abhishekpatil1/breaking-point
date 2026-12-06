//! Declarative single-request execution and assertion verification (`torr run`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Args;
use reqwest::{Client, Method, redirect::Policy};
use serde::Serialize;
use serde_json::Value;
use torr_spec::{
    AssertionSpec, EnvSpec, FieldMatcher, MatcherCondition, ResolvedBody, ResolvedRequest,
    VarResolver, WorkspaceSpec, find_workspace_root, load_env, load_request, load_workspace,
};

/// Arguments for the `torr run` subcommand.
#[derive(Debug, Clone, Args)]
pub struct RunArgs {
    /// Path to a declarative `.req.yaml` file.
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

/// Outcome returned by executing a declarative `.req.yaml` file.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    /// Whether all assertions passed.
    pub passed: bool,
    /// Structured functional result payload.
    pub result: FunctionalResult,
}

/// Structured functional test result (`docs/04-spec.md` §10).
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
    /// List of failed assertions (empty when `passed`).
    pub failures: Vec<AssertionFailure>,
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

/// Diagnostic details for one failed assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssertionFailure {
    /// Assertion expression or matcher label.
    pub assertion: String,
    /// Human-readable failure reason.
    pub message: String,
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

/// Loads workspace/environment context and resolves a `.req.yaml` file.
pub fn resolve_request_file(
    req_path: &Path,
    env_override: Option<&str>,
    raw_vars: &[String],
) -> Result<(ResolvedRequest, Option<WorkspaceSpec>)> {
    let spec = load_request(req_path)?;
    let ws_root = find_workspace_root(req_path);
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
                req_path.display()
            );
        }
        (None, _) => None,
    };

    let overrides = parse_var_overrides(raw_vars)?;
    let resolver = VarResolver::from_layers(workspace.as_ref(), env_spec.as_ref(), &overrides)?;
    let resolved = spec.resolve(
        &resolver,
        workspace.as_ref().and_then(|ws| ws.defaults.as_ref()),
    )?;

    Ok((resolved, workspace))
}

/// Executes a declarative `.req.yaml` file and verifies its assertions.
pub async fn execute(args: &RunArgs) -> Result<RunOutcome> {
    let (resolved, _) = resolve_request_file(&args.file, args.env.as_deref(), &args.vars)?;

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

    let failures = evaluate_assertions(&resolved.assertions, status, &raw_headers, &body_text);
    let total = count_assertions(&resolved.assertions);
    let failed = failures.len();
    let passed = failed == 0;

    let headers_map: BTreeMap<String, String> = raw_headers.into_iter().collect();
    let outcome = RunOutcome {
        passed,
        result: FunctionalResult {
            torr: "0.1",
            kind: "functional-result",
            name: resolved.name.clone(),
            verdict: if passed { "passed" } else { "failed" },
            summary: RunSummary {
                total,
                passed: total.saturating_sub(failed),
                failed,
                duration_ms,
            },
            response: ResponseSnapshot {
                status,
                headers: headers_map,
                body: body_text,
            },
            failures,
        },
    };

    if args.json {
        println!("{}", serde_json::to_string_pretty(&outcome.result)?);
    } else {
        let badge = if outcome.passed { "PASS" } else { "FAIL" };
        println!(
            "{badge} {} {} -> HTTP {} ({:.1} ms) [{}/{} assertions passed]",
            resolved.method,
            resolved.url,
            outcome.result.response.status,
            outcome.result.summary.duration_ms,
            outcome.result.summary.passed,
            outcome.result.summary.total,
        );
        for failure in &outcome.result.failures {
            println!("  x {}: {}", failure.assertion, failure.message);
        }
    }

    Ok(outcome)
}

fn count_assertions(assertions: &[AssertionSpec]) -> usize {
    assertions
        .iter()
        .map(|a| match a {
            AssertionSpec::Status(_) | AssertionSpec::Expr(_) => 1,
            AssertionSpec::Header(h) => h.header.len(),
            AssertionSpec::Body(b) => b.body.len(),
        })
        .sum()
}

/// Evaluates declarative assertions against an HTTP response status, headers, and body.
#[must_use]
pub fn evaluate_assertions(
    assertions: &[AssertionSpec],
    status: u16,
    headers: &[(String, String)],
    body_text: &str,
) -> Vec<AssertionFailure> {
    let mut failures = Vec::new();
    let parsed_json: Option<Result<Value, serde_json::Error>> = if assertions
        .iter()
        .any(|a| matches!(a, AssertionSpec::Body(_)) || expr_references_body(a))
    {
        Some(serde_json::from_str::<Value>(body_text))
    } else {
        None
    };

    for spec in assertions {
        match spec {
            AssertionSpec::Status(expected) => {
                if status != expected.status {
                    failures.push(AssertionFailure {
                        assertion: format!("status == {}", expected.status),
                        message: format!("expected HTTP status {}, got {status}", expected.status),
                    });
                }
            }
            AssertionSpec::Header(header_spec) => {
                for (name, matcher) in &header_spec.header {
                    let found = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        .map(|(_, v)| Value::String(v.clone()));
                    if let Err(msg) = evaluate_matcher(found.as_ref(), matcher) {
                        failures.push(AssertionFailure {
                            assertion: format!("header.{name}"),
                            message: format!("header '{name}' {msg}"),
                        });
                    }
                }
            }
            AssertionSpec::Body(body_spec) => {
                let json_doc = match parsed_json.as_ref() {
                    Some(Ok(doc)) => Some(doc),
                    Some(Err(err)) => {
                        for path in body_spec.body.keys() {
                            failures.push(AssertionFailure {
                                assertion: format!("body.{path}"),
                                message: format!("response body is not valid JSON: {err}"),
                            });
                        }
                        continue;
                    }
                    None => None,
                };

                if let Some(doc) = json_doc {
                    for (path, matcher) in &body_spec.body {
                        let actual = extract_json_path(doc, path);
                        if let Err(msg) = evaluate_matcher(actual, matcher) {
                            failures.push(AssertionFailure {
                                assertion: format!("body.{path}"),
                                message: format!("JSON path '{path}' {msg}"),
                            });
                        }
                    }
                }
            }
            AssertionSpec::Expr(expr) => {
                let json_ref = parsed_json.as_ref().and_then(|res| res.as_ref().ok());
                let json_err = parsed_json
                    .as_ref()
                    .and_then(|res| res.as_ref().err())
                    .map(ToString::to_string);
                if let Err(msg) =
                    evaluate_expr(expr, status, headers, json_ref, json_err.as_deref())
                {
                    failures.push(AssertionFailure {
                        assertion: expr.clone(),
                        message: msg,
                    });
                }
            }
        }
    }

    failures
}

fn expr_references_body(assertion: &AssertionSpec) -> bool {
    matches!(assertion, AssertionSpec::Expr(expr) if expr.contains("res.body"))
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

fn evaluate_expr(
    raw_expr: &str,
    status: u16,
    headers: &[(String, String)],
    body_json: Option<&Value>,
    body_json_err: Option<&str>,
) -> std::result::Result<(), String> {
    let expr = raw_expr.trim();

    if let Some(rhs) = expr.strip_prefix("res.status") {
        return evaluate_status_expr(rhs.trim(), status);
    }

    if let Some(after_headers) = expr.strip_prefix("res.headers[")
        && let Some(close_idx) = after_headers.find(']')
    {
        let header_name = unquote_literal(after_headers[..close_idx].trim())
            .ok_or_else(|| format!("invalid header selector in '{expr}'"))?;
        let remainder = after_headers[close_idx + 1..].trim();
        let actual = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(&header_name))
            .map(|(_, v)| v.as_str());

        if let Some(needle) = parse_contains_call(remainder) {
            return match actual {
                Some(v) if v.contains(&needle) => Ok(()),
                Some(v) => Err(format!(
                    "expected header '{header_name}' ('{v}') to contain '{needle}'"
                )),
                None => Err(format!("header '{header_name}' was not present")),
            };
        }
        if let Some((op, expected)) = parse_str_comparison(remainder) {
            return match (op, actual) {
                ("==", Some(v)) if v == expected => Ok(()),
                ("!=", Some(v)) if v != expected => Ok(()),
                (_, Some(v)) => Err(format!(
                    "header '{header_name}' was '{v}', failed '{op} {expected}'"
                )),
                (_, None) => Err(format!("header '{header_name}' was not present")),
            };
        }
    }

    if let Some(after_body) = expr.strip_prefix("res.body") {
        let doc = body_json.ok_or_else(|| {
            format!(
                "response body is not valid JSON: {}",
                body_json_err.unwrap_or("parse failed")
            )
        })?;
        return evaluate_body_expr(after_body.trim(), doc);
    }

    Err(format!("unsupported assertion expression: '{expr}'"))
}

fn evaluate_status_expr(rhs: &str, status: u16) -> std::result::Result<(), String> {
    let ops = ["==", "!=", "<=", ">=", "<", ">"];
    for op in ops {
        if let Some(val_str) = rhs.strip_prefix(op) {
            let expected: u16 = val_str
                .trim()
                .parse()
                .map_err(|_| format!("invalid status literal '{}'", val_str.trim()))?;
            let ok = match op {
                "==" => status == expected,
                "!=" => status != expected,
                "<=" => status <= expected,
                ">=" => status >= expected,
                "<" => status < expected,
                ">" => status > expected,
                _ => false,
            };
            return if ok {
                Ok(())
            } else {
                Err(format!("expected res.status {op} {expected}, got {status}"))
            };
        }
    }
    Err(format!("unsupported status expression 'res.status {rhs}'"))
}

fn evaluate_body_expr(after_body: &str, doc: &Value) -> std::result::Result<(), String> {
    if let Some(dot_idx) = after_body.find(".contains(")
        && after_body.ends_with(')')
    {
        let path_part = &after_body[..dot_idx];
        let inner = &after_body[dot_idx + ".contains(".len()..after_body.len() - 1];
        let needle = unquote_literal(inner.trim())
            .ok_or_else(|| format!("invalid contains() argument '{inner}'"))?;
        let json_path = format!("${path_part}");
        let actual = extract_json_path(doc, &json_path);
        return match actual {
            Some(Value::String(s)) if s.contains(&needle) => Ok(()),
            Some(Value::String(s)) => Err(format!("expected '{s}' to contain '{needle}'")),
            Some(other) => Err(format!("expected string at '{json_path}', got {other}")),
            None => Err(format!("JSON path '{json_path}' was missing")),
        };
    }

    for op in ["==", "!="] {
        if let Some((path_part, val_part)) = after_body.split_once(op) {
            let json_path = format!("${}", path_part.trim());
            let expected = parse_literal_value(val_part.trim())?;
            let actual = extract_json_path(doc, &json_path);
            return match (op, actual) {
                ("==", Some(v)) if v == &expected => Ok(()),
                ("!=", Some(v)) if v != &expected => Ok(()),
                (_, Some(v)) => Err(format!("expected '{json_path}' {op} {expected}, got {v}")),
                (_, None) => Err(format!("JSON path '{json_path}' was missing")),
            };
        }
    }

    Err(format!(
        "unsupported body expression 'res.body{after_body}'"
    ))
}

fn parse_contains_call(s: &str) -> Option<String> {
    let inner = s.strip_prefix(".contains(")?.strip_suffix(')')?;
    unquote_literal(inner.trim())
}

fn parse_str_comparison(s: &str) -> Option<(&'static str, String)> {
    for op in ["==", "!="] {
        if let Some(rest) = s.strip_prefix(op) {
            let lit = unquote_literal(rest.trim())?;
            return Some((op, lit));
        }
    }
    None
}

fn unquote_literal(s: &str) -> Option<String> {
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        Some(s[1..s.len() - 1].to_string())
    } else {
        None
    }
}

fn parse_literal_value(s: &str) -> std::result::Result<Value, String> {
    if let Some(unquoted) = unquote_literal(s) {
        return Ok(Value::String(unquoted));
    }
    serde_json::from_str::<Value>(s).map_err(|_| format!("invalid literal value '{s}'"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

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
