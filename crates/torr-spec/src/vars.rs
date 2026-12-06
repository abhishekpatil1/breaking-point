//! Layered variable interpolation, secret resolution, and request resolution.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use crate::error::SpecError;
use crate::types::{
    ApiKeyLocation, AssertionSpec, AuthSpec, BodySpec, EnvSpec, RequestSpec, WorkspaceDefaults,
    WorkspaceSpec,
};

const DEFAULT_TIMEOUT_SECS: u64 = 30;

/// Variable and secret context used to interpolate request templates.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VarResolver {
    /// Resolved plain variables.
    pub vars: BTreeMap<String, String>,
    /// Resolved secret values indexed by secret key name (referenced as `secrets.<key>`).
    pub secrets: BTreeMap<String, String>,
    typed_vars: BTreeMap<String, serde_json::Value>,
}

impl VarResolver {
    /// Builds a resolver from workspace, environment, and CLI `--var` layers.
    ///
    /// Precedence (highest wins): `overrides` (`--var`) > `env.vars` & resolved `env.secrets` > `workspace.vars`.
    pub fn from_layers(
        workspace: Option<&WorkspaceSpec>,
        env: Option<&EnvSpec>,
        overrides: &BTreeMap<String, String>,
    ) -> Result<Self, SpecError> {
        let mut resolver = Self::default();

        if let Some(ws) = workspace {
            for (k, v) in &ws.vars {
                resolver.set_var(k.clone(), v.clone());
            }
        }

        if let Some(env_spec) = env {
            for (k, v) in &env_spec.vars {
                resolver.set_var(k.clone(), v.clone());
            }
            for (k, uri) in &env_spec.secrets {
                resolver.secrets.insert(k.clone(), resolve_secret_uri(uri)?);
            }
        }

        for (k, v) in overrides {
            resolver.set_var(k.clone(), serde_json::Value::String(v.clone()));
        }

        Ok(resolver)
    }

    /// Inserts or overwrites a variable for both template interpolation and CEL `vars.*` scope.
    pub fn set_var(&mut self, name: impl Into<String>, value: serde_json::Value) {
        let key = name.into();
        self.vars.insert(key.clone(), value_to_string(&value));
        self.typed_vars.insert(key, value);
    }

    /// Returns all resolved variables as JSON values for CEL `vars.*` evaluation.
    #[must_use]
    pub fn vars_as_json(&self) -> BTreeMap<String, serde_json::Value> {
        let mut out = BTreeMap::new();
        for (k, str_val) in &self.vars {
            let val = match self.typed_vars.get(k) {
                Some(typed) if value_to_string(typed) == *str_val => typed.clone(),
                _ => serde_json::Value::String(str_val.clone()),
            };
            out.insert(k.clone(), val);
        }
        out
    }

    /// Resolves a `secret://<scheme>/<target>` URI into its plaintext secret value.
    pub fn resolve_secret_uri(uri: &str) -> Result<String, SpecError> {
        resolve_secret_uri(uri)
    }

    /// Interpolates all `{{ var }}` and `{{ secrets.key }}` placeholders in `input`.
    pub fn interpolate_str(&self, input: &str) -> Result<String, SpecError> {
        let mut out = String::with_capacity(input.len());
        let mut rest = input;

        while let Some(open_idx) = rest.find("{{") {
            out.push_str(&rest[..open_idx]);
            let after_open = &rest[open_idx + 2..];
            let Some(close_idx) = after_open.find("}}") else {
                return Err(SpecError::UnclosedTemplate {
                    input: input.to_string(),
                });
            };
            let expr = after_open[..close_idx].trim();
            let resolved = self.lookup(expr)?;
            out.push_str(resolved);
            rest = &after_open[close_idx + 2..];
        }

        out.push_str(rest);
        Ok(out)
    }

    /// Recursively interpolates template strings inside a JSON value.
    pub fn interpolate_json(
        &self,
        val: &serde_json::Value,
    ) -> Result<serde_json::Value, SpecError> {
        match val {
            serde_json::Value::String(s) => Ok(serde_json::Value::String(self.interpolate_str(s)?)),
            serde_json::Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.interpolate_json(item)?);
                }
                Ok(serde_json::Value::Array(out))
            }
            serde_json::Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    out.insert(k.clone(), self.interpolate_json(v)?);
                }
                Ok(serde_json::Value::Object(out))
            }
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
                Ok(val.clone())
            }
        }
    }

    fn lookup(&self, expr: &str) -> Result<&str, SpecError> {
        if expr.is_empty() {
            return Err(SpecError::UndefinedVariable {
                name: String::new(),
            });
        }
        if let Some(secret_key) = expr.strip_prefix("secrets.") {
            self.secrets
                .get(secret_key)
                .map(String::as_str)
                .ok_or_else(|| SpecError::UndefinedVariable {
                    name: expr.to_string(),
                })
        } else {
            self.vars
                .get(expr)
                .map(String::as_str)
                .ok_or_else(|| SpecError::UndefinedVariable {
                    name: expr.to_string(),
                })
        }
    }
}

/// Resolves a `secret://<scheme>/<target>` URI.
pub fn resolve_secret_uri(uri: &str) -> Result<String, SpecError> {
    let Some(stripped) = uri.strip_prefix("secret://") else {
        return Err(SpecError::InvalidSecretUri {
            uri: uri.to_string(),
        });
    };

    let Some((scheme, target)) = stripped.split_once('/') else {
        return Err(SpecError::InvalidSecretUri {
            uri: uri.to_string(),
        });
    };

    if scheme.is_empty() || target.is_empty() {
        return Err(SpecError::InvalidSecretUri {
            uri: uri.to_string(),
        });
    }

    match scheme {
        "env" => std::env::var(target).map_err(|_| SpecError::MissingEnvSecret {
            env_var: target.to_string(),
        }),
        _ => Err(SpecError::UnsupportedSecretScheme {
            scheme: scheme.to_string(),
        }),
    }
}

fn value_to_string(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Null => String::new(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            serde_json::to_string(v).unwrap_or_default()
        }
    }
}

/// Interpolated request body ready for HTTP execution.
#[derive(Debug, Clone, PartialEq)]
pub enum ResolvedBody {
    /// JSON payload.
    Json(serde_json::Value),
    /// Raw text payload.
    Text(String),
    /// URL-encoded form key-value payload.
    Form(BTreeMap<String, String>),
}

/// Fully interpolated HTTP request with workspace defaults applied.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRequest {
    /// Request name from spec.
    pub name: String,
    /// Uppercase HTTP method token.
    pub method: String,
    /// Interpolated target URL.
    pub url: String,
    /// Interpolated query string parameters.
    pub query: BTreeMap<String, String>,
    /// Interpolated HTTP headers (workspace defaults merged underneath request headers).
    pub headers: BTreeMap<String, String>,
    /// Optional interpolated body.
    pub body: Option<ResolvedBody>,
    /// Effective timeout duration.
    pub timeout: Duration,
    /// Effective redirect following flag.
    pub follow_redirects: bool,
    /// Assertions to verify against the response.
    pub assertions: Vec<AssertionSpec>,
}

impl RequestSpec {
    /// Applies per-step `with:` field overrides onto this request template before interpolation.
    pub fn apply_with_overrides(
        &mut self,
        overrides: &BTreeMap<String, serde_json::Value>,
    ) -> Result<(), SpecError> {
        for (raw_key, val) in overrides {
            let trimmed = raw_key.trim();
            if trimmed == "http.url" {
                let url = value_to_string(val);
                if val.is_null() || url.trim().is_empty() {
                    return Err(with_validation_err("http.url override must not be empty"));
                }
                self.http.url = url;
                continue;
            }
            if trimmed == "http.method" {
                let method = value_to_string(val);
                if val.is_null() || method.trim().is_empty() {
                    return Err(with_validation_err(
                        "http.method override must not be empty",
                    ));
                }
                self.http.method = method;
                continue;
            }

            let rest = trimmed.strip_prefix("http.").unwrap_or(trimmed);
            if let Some(header_name) = rest.strip_prefix("headers.") {
                if header_name.trim().is_empty() {
                    return Err(with_validation_err(
                        "header override name must not be empty",
                    ));
                }
                insert_header_case_insensitive(
                    &mut self.http.headers,
                    header_name.to_string(),
                    value_to_string(val),
                );
            } else if let Some(query_key) = rest.strip_prefix("query.") {
                if query_key.trim().is_empty() {
                    return Err(with_validation_err(
                        "query parameter override key must not be empty",
                    ));
                }
                self.http
                    .query
                    .insert(query_key.to_string(), value_to_string(val));
            } else if rest == "body.text" {
                self.http.body = Some(BodySpec {
                    json: None,
                    text: Some(value_to_string(val)),
                    form: None,
                });
            } else if rest == "body.json" {
                self.http.body = Some(BodySpec {
                    json: Some(val.clone()),
                    text: None,
                    form: None,
                });
            } else if let Some(json_path) = rest.strip_prefix("body.json.") {
                apply_json_body_override(&mut self.http.body, json_path, val.clone())?;
            } else if let Some(form_key) = rest.strip_prefix("body.form.") {
                apply_form_body_override(&mut self.http.body, form_key, val)?;
            } else {
                return Err(with_validation_err(format!(
                    "unsupported 'with' override path '{raw_key}'"
                )));
            }
        }
        Ok(())
    }

    /// Interpolates templates and merges workspace defaults into a [`ResolvedRequest`].
    pub fn resolve(
        &self,
        resolver: &VarResolver,
        defaults: Option<&WorkspaceDefaults>,
    ) -> Result<ResolvedRequest, SpecError> {
        let mut headers = BTreeMap::new();
        if let Some(ws_defaults) = defaults {
            for (k, v) in &ws_defaults.headers {
                insert_header_case_insensitive(
                    &mut headers,
                    k.clone(),
                    resolver.interpolate_str(v)?,
                );
            }
        }
        for (k, v) in &self.http.headers {
            insert_header_case_insensitive(&mut headers, k.clone(), resolver.interpolate_str(v)?);
        }

        let url = resolver.interpolate_str(&self.http.url)?;

        let mut query = BTreeMap::new();
        for (k, v) in &self.http.query {
            query.insert(k.clone(), resolver.interpolate_str(v)?);
        }

        if let Some(auth) = &self.http.auth {
            match auth {
                AuthSpec::Inherit | AuthSpec::None => {}
                AuthSpec::Bearer { token } => {
                    let resolved = resolver.interpolate_str(token)?;
                    insert_header_case_insensitive(
                        &mut headers,
                        "Authorization".to_string(),
                        format!("Bearer {resolved}"),
                    );
                }
                AuthSpec::Basic { username, password } => {
                    let user = resolver.interpolate_str(username)?;
                    let pass = resolver.interpolate_str(password)?;
                    let encoded = BASE64_STANDARD.encode(format!("{user}:{pass}"));
                    insert_header_case_insensitive(
                        &mut headers,
                        "Authorization".to_string(),
                        format!("Basic {encoded}"),
                    );
                }
                AuthSpec::Apikey {
                    location,
                    name,
                    value,
                } => {
                    let resolved = resolver.interpolate_str(value)?;
                    match location {
                        ApiKeyLocation::Header => {
                            insert_header_case_insensitive(&mut headers, name.clone(), resolved);
                        }
                        ApiKeyLocation::Query => {
                            query.insert(name.clone(), resolved);
                        }
                    }
                }
            }
        }

        let body = match &self.http.body {
            Some(b) => {
                if let Some(json_val) = &b.json {
                    Some(ResolvedBody::Json(resolver.interpolate_json(json_val)?))
                } else if let Some(text) = &b.text {
                    Some(ResolvedBody::Text(resolver.interpolate_str(text)?))
                } else if let Some(form) = &b.form {
                    let mut resolved_form = BTreeMap::new();
                    for (k, v) in form {
                        resolved_form.insert(k.clone(), resolver.interpolate_str(v)?);
                    }
                    Some(ResolvedBody::Form(resolved_form))
                } else {
                    None
                }
            }
            None => None,
        };

        let timeout = self
            .http
            .options
            .as_ref()
            .and_then(|o| o.timeout)
            .or_else(|| defaults.and_then(|d| d.timeout))
            .map_or_else(|| Duration::from_secs(DEFAULT_TIMEOUT_SECS), |d| d.as_std());

        let follow_redirects = self
            .http
            .options
            .as_ref()
            .and_then(|o| o.follow_redirects)
            .or_else(|| defaults.and_then(|d| d.follow_redirects))
            .unwrap_or(true);

        Ok(ResolvedRequest {
            name: self.name.clone(),
            method: self.http.method.trim().to_ascii_uppercase(),
            url,
            query,
            headers,
            body,
            timeout,
            follow_redirects,
            assertions: self.assert.clone(),
        })
    }
}

fn insert_header_case_insensitive(
    headers: &mut BTreeMap<String, String>,
    key: String,
    value: String,
) {
    let existing_key = headers
        .keys()
        .find(|existing| existing.eq_ignore_ascii_case(&key))
        .cloned();
    if let Some(old) = existing_key {
        headers.remove(&old);
    }
    headers.insert(key, value);
}

fn with_validation_err(message: impl Into<String>) -> SpecError {
    SpecError::Validation {
        path: PathBuf::from("with"),
        message: message.into(),
    }
}

fn apply_json_body_override(
    body_slot: &mut Option<BodySpec>,
    json_path: &str,
    value: serde_json::Value,
) -> Result<(), SpecError> {
    if json_path.is_empty() || json_path.split('.').any(|seg| seg.trim().is_empty()) {
        return Err(with_validation_err(format!(
            "invalid body.json override path 'body.json.{json_path}'"
        )));
    }

    let body = body_slot.get_or_insert_with(|| BodySpec {
        json: Some(serde_json::Value::Object(serde_json::Map::new())),
        text: None,
        form: None,
    });

    if body.text.is_some() || body.form.is_some() {
        return Err(with_validation_err(
            "cannot apply 'body.json.*' override to a non-JSON body",
        ));
    }

    let root = body
        .json
        .get_or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    set_nested_json_path(root, json_path, value)
}

fn set_nested_json_path(
    root: &mut serde_json::Value,
    path: &str,
    value: serde_json::Value,
) -> Result<(), SpecError> {
    let mut current = root;
    let segments: Vec<&str> = path.split('.').collect();
    for (idx, segment) in segments.iter().enumerate() {
        let map = current.as_object_mut().ok_or_else(|| {
            with_validation_err(format!(
                "intermediate value before '{segment}' in 'body.json.{path}' is not a JSON object"
            ))
        })?;
        if idx + 1 == segments.len() {
            map.insert((*segment).to_string(), value);
            return Ok(());
        }
        current = map
            .entry((*segment).to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    }
    Ok(())
}

fn apply_form_body_override(
    body_slot: &mut Option<BodySpec>,
    form_key: &str,
    val: &serde_json::Value,
) -> Result<(), SpecError> {
    if form_key.trim().is_empty() {
        return Err(with_validation_err(
            "form override field name must not be empty",
        ));
    }
    let body = body_slot.get_or_insert_with(|| BodySpec {
        json: None,
        text: None,
        form: Some(BTreeMap::new()),
    });
    if body.json.is_some() || body.text.is_some() {
        return Err(with_validation_err(
            "cannot apply 'body.form.*' override to a non-form body",
        ));
    }
    let form = body.form.get_or_insert_with(BTreeMap::new);
    form.insert(form_key.to_string(), value_to_string(val));
    Ok(())
}
