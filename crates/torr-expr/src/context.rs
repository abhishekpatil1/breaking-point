//! Evaluation contexts and JSON-to-CEL value mapping without exposing CEL internals.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use cel::objects::Map as CelMap;
use cel::{Context as CelContext, Value as CelValue};

/// HTTP response snapshot exposed under `res` in CEL expressions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResponseContext {
    /// HTTP status code (`res.status`).
    pub status: u16,
    /// Lowercase response headers (`res.headers["content-type"]`).
    pub headers: BTreeMap<String, String>,
    /// Parsed JSON body when valid JSON, otherwise a JSON string with raw body text (`res.body`).
    pub body: serde_json::Value,
    /// Raw UTF-8 response body text (`res.text`).
    pub text: String,
    /// Request round-trip duration in milliseconds (`res.durationMs`).
    pub duration_ms: f64,
}

impl ResponseContext {
    /// Builds a [`ResponseContext`] from raw HTTP response metadata and body text.
    ///
    /// Header names are normalized to ASCII lowercase for case-insensitive lookup in CEL
    /// expressions, and `body` is parsed as JSON when valid (falling back to a string value).
    #[must_use]
    pub fn from_raw(
        status: u16,
        headers: impl IntoIterator<Item = (String, String)>,
        body_text: impl Into<String>,
        duration_ms: f64,
    ) -> Self {
        let mut normalized_headers = BTreeMap::new();
        for (name, val) in headers {
            normalized_headers.insert(name.to_ascii_lowercase(), val);
        }

        let text = body_text.into();
        let body = serde_json::from_str::<serde_json::Value>(&text)
            .unwrap_or_else(|_| serde_json::Value::String(text.clone()));

        Self {
            status,
            headers: normalized_headers,
            body,
            text,
            duration_ms,
        }
    }
}

/// Environment metadata and variables exposed under `env` in CEL expressions.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EnvContext {
    /// Active environment name (`env.name`, empty string when unset).
    pub name: Option<String>,
    /// Whether the active environment is marked protected (`env.protected`).
    pub protected: bool,
    /// Environment-scoped variables accessible under `env.*`.
    pub vars: BTreeMap<String, serde_json::Value>,
}

/// Runtime variable bindings exposed to CEL expressions (`res`, `vars`, `env`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EvalContext {
    /// Optional HTTP response context (`res`).
    pub res: Option<ResponseContext>,
    /// Flow/run variables (`vars`).
    pub vars: BTreeMap<String, serde_json::Value>,
    /// Environment metadata and variables (`env`).
    pub env: EnvContext,
}

impl EvalContext {
    /// Creates an empty evaluation context.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches an HTTP response snapshot under `res`.
    #[must_use]
    pub fn with_response(mut self, response: ResponseContext) -> Self {
        self.res = Some(response);
        self
    }

    /// Replaces the `vars` map in this context.
    #[must_use]
    pub fn with_vars(mut self, vars: BTreeMap<String, serde_json::Value>) -> Self {
        self.vars = vars;
        self
    }

    /// Inserts or updates a single variable entry under `vars`.
    #[must_use]
    pub fn with_var(mut self, name: impl Into<String>, value: serde_json::Value) -> Self {
        self.vars.insert(name.into(), value);
        self
    }

    /// Attaches environment metadata and variables under `env`.
    #[must_use]
    pub fn with_env(mut self, env: EnvContext) -> Self {
        self.env = env;
        self
    }

    /// Builds an internal `cel::Context` containing `res`, `vars`, `env`, and Torr helpers.
    pub(crate) fn to_cel_context(&self) -> CelContext<'static> {
        let mut ctx = CelContext::default();
        ctx.add_function("regex", cel::functions::matches);

        let res_val = match &self.res {
            Some(res) => {
                let mut res_map = HashMap::with_capacity(5);
                res_map.insert("status".to_string(), CelValue::Int(i64::from(res.status)));

                let headers_map: HashMap<String, CelValue> = res
                    .headers
                    .iter()
                    .map(|(k, v)| (k.clone(), CelValue::String(Arc::new(v.clone()))))
                    .collect();
                res_map.insert(
                    "headers".to_string(),
                    CelValue::Map(CelMap::from(headers_map)),
                );

                res_map.insert("body".to_string(), json_to_cel(&res.body));
                res_map.insert(
                    "text".to_string(),
                    CelValue::String(Arc::new(res.text.clone())),
                );
                res_map.insert("durationMs".to_string(), CelValue::Float(res.duration_ms));

                CelValue::Map(CelMap::from(res_map))
            }
            None => CelValue::Map(CelMap::from(HashMap::<String, CelValue>::new())),
        };
        ctx.add_variable_from_value("res", res_val);

        let vars_map: HashMap<String, CelValue> = self
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), json_to_cel(v)))
            .collect();
        ctx.add_variable_from_value("vars", CelValue::Map(CelMap::from(vars_map)));

        let mut env_map: HashMap<String, CelValue> = self
            .env
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), json_to_cel(v)))
            .collect();
        env_map.insert(
            "name".to_string(),
            CelValue::String(Arc::new(self.env.name.clone().unwrap_or_default())),
        );
        env_map.insert("protected".to_string(), CelValue::Bool(self.env.protected));
        ctx.add_variable_from_value("env", CelValue::Map(CelMap::from(env_map)));

        ctx
    }
}

/// Converts JSON values into CEL values, preserving signed `Int` for `i64` numbers so CEL
/// integer literals (e.g. `res.status == 200`, `res.body.stage == 2`) match without UInt mismatches.
pub(crate) fn json_to_cel(value: &serde_json::Value) -> CelValue {
    match value {
        serde_json::Value::Null => CelValue::Null,
        serde_json::Value::Bool(b) => CelValue::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                CelValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                CelValue::UInt(u)
            } else {
                CelValue::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => CelValue::String(Arc::new(s.clone())),
        serde_json::Value::Array(items) => {
            CelValue::List(Arc::new(items.iter().map(json_to_cel).collect()))
        }
        serde_json::Value::Object(map) => {
            let cel_map: HashMap<String, CelValue> = map
                .iter()
                .map(|(k, v)| (k.clone(), json_to_cel(v)))
                .collect();
            CelValue::Map(CelMap::from(cel_map))
        }
    }
}
