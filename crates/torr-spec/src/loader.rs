//! YAML loading, `x-*` extension extraction, workspace discovery, and validation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;

use crate::error::SpecError;
use crate::types::{
    AssertionSpec, EnvSpec, ExecutorSpec, FieldMatcher, FlowSpec, HttpRequestSpec, LoadSpec,
    RequestSpec, WorkspaceSpec,
};

const SUPPORTED_SPEC_VERSION: &str = "0.1";

/// Walks upward from `start` to locate the nearest directory containing `torr.yaml`.
#[must_use]
pub fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let abs_start = if start.is_absolute() {
        start.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(start)
    };

    let search_from = if abs_start.is_dir() {
        abs_start.as_path()
    } else {
        abs_start.parent()?
    };

    for dir in search_from.ancestors() {
        if dir.join("torr.yaml").is_file() {
            return Some(dir.to_path_buf());
        }
    }

    None
}

/// Loads and validates a workspace manifest (`torr.yaml`).
pub fn load_workspace(path: &Path) -> Result<WorkspaceSpec, SpecError> {
    let raw = read_file_to_string(path)?;
    parse_workspace_str(&raw, path)
}

/// Parses and validates a workspace manifest from a YAML string.
pub fn parse_workspace_str(raw: &str, path: &Path) -> Result<WorkspaceSpec, SpecError> {
    let (mut spec, extensions): (WorkspaceSpec, _) = parse_yaml_with_extensions(raw, path)?;
    spec.extensions = extensions;
    validate_header(&spec.torr, &spec.kind, "workspace", &spec.name, path)?;
    if let Some(defaults) = &spec.defaults
        && let Some(timeout) = defaults.timeout
        && timeout.as_std().is_zero()
    {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "defaults.timeout must be greater than 0".to_string(),
        });
    }
    Ok(spec)
}

/// Loads and validates an environment file (`*.env.yaml`).
pub fn load_env(path: &Path) -> Result<EnvSpec, SpecError> {
    let raw = read_file_to_string(path)?;
    parse_env_str(&raw, path)
}

/// Parses and validates an environment spec from a YAML string.
pub fn parse_env_str(raw: &str, path: &Path) -> Result<EnvSpec, SpecError> {
    let (mut spec, extensions): (EnvSpec, _) = parse_yaml_with_extensions(raw, path)?;
    spec.extensions = extensions;
    validate_header(&spec.torr, &spec.kind, "environment", &spec.name, path)?;
    for (key, uri) in &spec.secrets {
        if !uri.starts_with("secret://") {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: format!("secret '{key}' must use a secret:// reference URI, got '{uri}'"),
            });
        }
    }
    Ok(spec)
}

/// Loads and validates a request spec (`*.req.yaml`).
pub fn load_request(path: &Path) -> Result<RequestSpec, SpecError> {
    let raw = read_file_to_string(path)?;
    parse_request_str(&raw, path)
}

/// Parses and validates a request spec from a YAML string.
pub fn parse_request_str(raw: &str, path: &Path) -> Result<RequestSpec, SpecError> {
    let (mut spec, extensions): (RequestSpec, _) = parse_yaml_with_extensions(raw, path)?;
    spec.extensions = extensions;
    validate_header(&spec.torr, &spec.kind, "request", &spec.name, path)?;
    validate_request(&spec, path)?;
    Ok(spec)
}

/// Loads and validates a load profile (`*.load.yaml`).
pub fn load_load_spec(path: &Path) -> Result<LoadSpec, SpecError> {
    let raw = read_file_to_string(path)?;
    parse_load_spec_str(&raw, path)
}

/// Parses and validates a load profile from a YAML string.
pub fn parse_load_spec_str(raw: &str, path: &Path) -> Result<LoadSpec, SpecError> {
    let (mut spec, extensions): (LoadSpec, _) = parse_yaml_with_extensions(raw, path)?;
    spec.extensions = extensions;
    validate_header(&spec.torr, &spec.kind, "load", &spec.name, path)?;
    validate_load_spec(&spec, path)?;
    Ok(spec)
}

/// Loads and validates a multi-step flow spec (`*.flow.yaml`).
pub fn load_flow(path: &Path) -> Result<FlowSpec, SpecError> {
    let raw = read_file_to_string(path)?;
    parse_flow_str(&raw, path)
}

/// Parses and validates a multi-step flow spec from a YAML string.
pub fn parse_flow_str(raw: &str, path: &Path) -> Result<FlowSpec, SpecError> {
    let (mut spec, extensions): (FlowSpec, _) = parse_yaml_with_extensions(raw, path)?;
    spec.extensions = extensions;
    validate_header(&spec.torr, &spec.kind, "flow", &spec.name, path)?;
    validate_flow(&spec, path)?;
    Ok(spec)
}

fn read_file_to_string(path: &Path) -> Result<String, SpecError> {
    std::fs::read_to_string(path).map_err(|source| SpecError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Strips top-level `x-*` extension keys before strictly deserializing `T` with `deny_unknown_fields`.
fn parse_yaml_with_extensions<T: DeserializeOwned>(
    raw: &str,
    path: &Path,
) -> Result<(T, BTreeMap<String, serde_json::Value>), SpecError> {
    let yaml_value: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(raw).map_err(|source| SpecError::Yaml {
            path: path.to_path_buf(),
            source,
        })?;

    let mut mapping = match yaml_value {
        serde_yaml_ng::Value::Mapping(map) => map,
        _ => {
            return Err(SpecError::InvalidTopLevel {
                path: path.to_path_buf(),
                detail: "expected a YAML mapping at document root".to_string(),
            });
        }
    };

    let extension_keys: Vec<serde_yaml_ng::Value> = mapping
        .keys()
        .filter(|k| k.as_str().is_some_and(|s| s.starts_with("x-")))
        .cloned()
        .collect();

    let mut extensions = BTreeMap::new();
    for key in extension_keys {
        if let Some(val) = mapping.remove(&key)
            && let Some(key_str) = key.as_str()
        {
            let json_val = serde_json::to_value(val).map_err(|source| SpecError::Json {
                path: path.to_path_buf(),
                source,
            })?;
            extensions.insert(key_str.to_string(), json_val);
        }
    }

    let parsed = serde_yaml_ng::from_value::<T>(serde_yaml_ng::Value::Mapping(mapping)).map_err(
        |source| SpecError::Yaml {
            path: path.to_path_buf(),
            source,
        },
    )?;

    Ok((parsed, extensions))
}

fn validate_header(
    version: &str,
    kind: &str,
    expected_kind: &'static str,
    name: &str,
    path: &Path,
) -> Result<(), SpecError> {
    if version != SUPPORTED_SPEC_VERSION {
        return Err(SpecError::InvalidVersion {
            path: path.to_path_buf(),
            found: version.to_string(),
        });
    }
    if kind != expected_kind {
        return Err(SpecError::InvalidKind {
            path: path.to_path_buf(),
            expected: expected_kind,
            found: kind.to_string(),
        });
    }
    if name.trim().is_empty() {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "name must not be empty".to_string(),
        });
    }
    Ok(())
}

fn is_valid_http_method_token(method: &str) -> bool {
    let trimmed = method.trim();
    !trimmed.is_empty()
        && trimmed.bytes().all(|b| {
            matches!(
                b,
                b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.'
                    | b'^' | b'_' | b'`' | b'|' | b'~' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z'
            )
        })
}

fn validate_request(spec: &RequestSpec, path: &Path) -> Result<(), SpecError> {
    validate_http_request(&spec.http, path)?;
    validate_assertions(&spec.assert, path)?;
    validate_extract(&spec.extract, path)
}

fn validate_http_request(http: &HttpRequestSpec, path: &Path) -> Result<(), SpecError> {
    if !is_valid_http_method_token(&http.method) {
        return Err(SpecError::InvalidMethod {
            path: path.to_path_buf(),
            method: http.method.clone(),
        });
    }
    if http.url.trim().is_empty() {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "http.url must not be empty".to_string(),
        });
    }
    if let Some(body) = &http.body {
        let count = usize::from(body.json.is_some())
            + usize::from(body.text.is_some())
            + usize::from(body.form.is_some());
        if count != 1 {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: "http.body must specify exactly one of 'json', 'text', or 'form'"
                    .to_string(),
            });
        }
    }
    if let Some(options) = &http.options
        && let Some(timeout) = options.timeout
        && timeout.as_std().is_zero()
    {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "http.options.timeout must be greater than 0".to_string(),
        });
    }
    Ok(())
}

fn validate_assertions(assertions: &[AssertionSpec], path: &Path) -> Result<(), SpecError> {
    for assertion in assertions {
        match assertion {
            AssertionSpec::Header(h) => validate_matchers(&h.header, path)?,
            AssertionSpec::Body(b) => validate_matchers(&b.body, path)?,
            AssertionSpec::Expr(expr) if expr.trim().is_empty() => {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "assertion expression must not be empty".to_string(),
                });
            }
            AssertionSpec::Status(_) | AssertionSpec::Expr(_) => {}
        }
    }
    Ok(())
}

fn validate_extract(extract: &BTreeMap<String, String>, path: &Path) -> Result<(), SpecError> {
    for (key, expr) in extract {
        if key.trim().is_empty() {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: "extract variable name must not be empty".to_string(),
            });
        }
        if expr.trim().is_empty() {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: format!("extract expression for '{key}' must not be empty"),
            });
        }
    }
    Ok(())
}

fn validate_flow(spec: &FlowSpec, path: &Path) -> Result<(), SpecError> {
    if spec.steps.is_empty() {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "steps must contain at least one entry".to_string(),
        });
    }

    let mut seen_ids = BTreeSet::new();
    for (idx, step) in spec.steps.iter().enumerate() {
        if let Some(id) = &step.id {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: format!("step {} id must not be empty", idx + 1),
                });
            }
            if !seen_ids.insert(trimmed.to_string()) {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: format!("duplicate step id '{trimmed}'"),
                });
            }
        }

        let step_label = step.display_id(idx);
        match (&step.request_ref, &step.request) {
            (Some(req_ref), None) => {
                if req_ref.as_os_str().is_empty() {
                    return Err(SpecError::Validation {
                        path: path.to_path_buf(),
                        message: format!("step '{step_label}' ref must not be empty"),
                    });
                }
            }
            (None, Some(inline)) => {
                validate_http_request(&inline.http, path)?;
                validate_assertions(&inline.assert, path)?;
                validate_extract(&inline.extract, path)?;
            }
            _ => {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: format!(
                        "step '{step_label}' must specify exactly one of 'ref' or 'request'"
                    ),
                });
            }
        }

        for key in step.with.keys() {
            if key.trim().is_empty() {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: format!("step '{step_label}' 'with' override key must not be empty"),
                });
            }
        }

        validate_assertions(&step.assert, path)?;
        validate_extract(&step.extract, path)?;
    }

    Ok(())
}

fn validate_matchers(
    matchers: &BTreeMap<String, FieldMatcher>,
    path: &Path,
) -> Result<(), SpecError> {
    if matchers.is_empty() {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "assertion matcher map must not be empty".to_string(),
        });
    }
    for (target, matcher) in matchers {
        if let FieldMatcher::Condition(cond) = matcher
            && cond.is_empty()
        {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: format!(
                    "matcher for '{target}' must specify at least one of equals, notEquals, contains, exists"
                ),
            });
        }
    }
    Ok(())
}

fn validate_load_spec(spec: &LoadSpec, path: &Path) -> Result<(), SpecError> {
    if spec.scenarios.is_empty() {
        return Err(SpecError::Validation {
            path: path.to_path_buf(),
            message: "scenarios must contain at least one entry".to_string(),
        });
    }
    for (name, scenario) in &spec.scenarios {
        if scenario.weight == 0 {
            return Err(SpecError::Validation {
                path: path.to_path_buf(),
                message: format!("scenario '{name}' weight must be greater than 0"),
            });
        }
    }
    match &spec.executor {
        ExecutorSpec::ConstantVus { vus, duration, .. } => {
            if *vus == 0 {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.vus must be greater than 0".to_string(),
                });
            }
            if duration.as_std().is_zero() {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.duration must be greater than 0".to_string(),
                });
            }
        }
        ExecutorSpec::ConstantArrivalRate {
            rate,
            time_unit,
            duration,
            max_vus,
            ..
        } => {
            if *rate <= 0.0 || !rate.is_finite() {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.rate must be finite and greater than 0".to_string(),
                });
            }
            if duration.as_std().is_zero() {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.duration must be greater than 0".to_string(),
                });
            }
            if let Some(unit) = time_unit
                && unit.as_std().is_zero()
            {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.timeUnit must be greater than 0".to_string(),
                });
            }
            if *max_vus == 0 {
                return Err(SpecError::Validation {
                    path: path.to_path_buf(),
                    message: "executor.maxVUs must be greater than 0".to_string(),
                });
            }
        }
    }
    Ok(())
}
