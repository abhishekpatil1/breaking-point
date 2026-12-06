//! Strongly typed Torr v0.1 spec AST definitions.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

use crate::duration::DurationSpec;

/// Workspace manifest (`torr.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceSpec {
    /// Spec version (`"0.1"`).
    pub torr: String,
    /// Resource kind (`"workspace"`).
    pub kind: String,
    /// Human-readable workspace name.
    pub name: String,
    /// Default environment name under `environments/<name>.env.yaml`.
    #[serde(default)]
    pub default_environment: Option<String>,
    /// Workspace-wide HTTP request defaults.
    #[serde(default)]
    pub defaults: Option<WorkspaceDefaults>,
    /// Workspace-level variables (lowest precedence after globals).
    #[serde(default)]
    pub vars: BTreeMap<String, serde_json::Value>,
    /// Preserved top-level `x-*` extension keys.
    #[serde(skip)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

/// Default HTTP settings declared in `torr.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceDefaults {
    /// Default request timeout.
    #[serde(default)]
    pub timeout: Option<DurationSpec>,
    /// Default redirect policy.
    #[serde(default)]
    pub follow_redirects: Option<bool>,
    /// Default headers merged underneath request-level headers.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

/// Environment variable and secret-reference file (`*.env.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EnvSpec {
    /// Spec version (`"0.1"`).
    pub torr: String,
    /// Resource kind (`"environment"`).
    pub kind: String,
    /// Environment name (e.g. `local`, `staging`).
    pub name: String,
    /// Whether destructive or load operations require extra protection.
    #[serde(default)]
    pub protected: bool,
    /// Plain variables available as `{{ varName }}`.
    #[serde(default)]
    pub vars: BTreeMap<String, serde_json::Value>,
    /// Secret references (`secret://...`) exposed as `{{ secrets.key }}`.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    /// Preserved top-level `x-*` extension keys.
    #[serde(skip)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

/// Declarative single-request definition (`*.req.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RequestSpec {
    /// Spec version (`"0.1"`).
    pub torr: String,
    /// Resource kind (`"request"`).
    pub kind: String,
    /// Request display name.
    pub name: String,
    /// Optional human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// Searchable classification tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// HTTP request details.
    pub http: HttpRequestSpec,
    /// Functional assertions evaluated against the response.
    #[serde(default)]
    pub assert: Vec<AssertionSpec>,
    /// Variable extractions from the response.
    #[serde(default)]
    pub extract: BTreeMap<String, String>,
    /// Preserved top-level `x-*` extension keys.
    #[serde(skip)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

/// HTTP transport details for a [`RequestSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HttpRequestSpec {
    /// HTTP method (`GET`, `POST`, etc.).
    pub method: String,
    /// Target URL template.
    pub url: String,
    /// Query string parameters appended to `url`.
    #[serde(default)]
    pub query: BTreeMap<String, String>,
    /// Request headers.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Optional authentication configuration.
    #[serde(default)]
    pub auth: Option<AuthSpec>,
    /// Optional request body.
    #[serde(default)]
    pub body: Option<BodySpec>,
    /// Per-request execution options.
    #[serde(default)]
    pub options: Option<RequestOptions>,
}

/// Per-request HTTP options overriding workspace defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RequestOptions {
    /// Request timeout override.
    #[serde(default)]
    pub timeout: Option<DurationSpec>,
    /// Redirect policy override.
    #[serde(default)]
    pub follow_redirects: Option<bool>,
}

/// Declarative request authentication schemes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum AuthSpec {
    /// Inherit authentication from folder or workspace defaults.
    Inherit,
    /// Disable inherited authentication.
    None,
    /// Bearer token in `Authorization: Bearer <token>`.
    Bearer { token: String },
    /// HTTP Basic authentication.
    Basic { username: String, password: String },
    /// API key injected into a header or query parameter.
    Apikey {
        #[serde(rename = "in")]
        location: ApiKeyLocation,
        name: String,
        value: String,
    },
}

/// Target location for [`AuthSpec::Apikey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApiKeyLocation {
    /// Inject as an HTTP header.
    Header,
    /// Inject as a URL query parameter.
    Query,
}

/// Declarative HTTP request body variants (mutually exclusive).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BodySpec {
    /// JSON body value (templates inside strings are interpolated).
    #[serde(default)]
    pub json: Option<serde_json::Value>,
    /// Plain text or raw body string.
    #[serde(default)]
    pub text: Option<String>,
    /// URL-encoded form key-value pairs.
    #[serde(default)]
    pub form: Option<BTreeMap<String, String>>,
}

/// Response assertion specification (shorthand mapping or expression string).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AssertionSpec {
    /// Shorthand HTTP status assertion (`- status: 200`).
    Status(StatusAssertion),
    /// Shorthand header assertion (`- header: { content-type: { contains: json } }`).
    Header(HeaderAssertion),
    /// Shorthand JSON body assertion (`- body: { "$.id": { exists: true } }`).
    Body(BodyAssertion),
    /// Expression assertion (`- res.status == 200`).
    Expr(String),
}

/// Shorthand HTTP status assertion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusAssertion {
    /// Expected HTTP status code.
    pub status: u16,
}

/// Shorthand response header assertions keyed by header name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderAssertion {
    /// Header name to matcher mapping (matched case-insensitively at runtime).
    pub header: BTreeMap<String, FieldMatcher>,
}

/// Shorthand response JSON body assertions keyed by JSONPath.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BodyAssertion {
    /// JSONPath (`$.field`) to matcher mapping.
    pub body: BTreeMap<String, FieldMatcher>,
}

/// Matcher applied to a header value or extracted JSON field.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FieldMatcher {
    /// Structured predicate object (`equals`, `notEquals`, `contains`, `exists`).
    Condition(MatcherCondition),
    /// Direct scalar or array equality (`"torr"`, `200`, `true`).
    Exact(serde_json::Value),
}

impl<'de> Deserialize<'de> for FieldMatcher {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.is_object() {
            serde_json::from_value::<MatcherCondition>(value)
                .map(FieldMatcher::Condition)
                .map_err(de::Error::custom)
        } else {
            Ok(FieldMatcher::Exact(value))
        }
    }
}

/// Predicate operators supported by shorthand header/body matchers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MatcherCondition {
    /// Exact value equality.
    #[serde(default)]
    pub equals: Option<serde_json::Value>,
    /// Value inequality.
    #[serde(default)]
    pub not_equals: Option<serde_json::Value>,
    /// Substring containment check.
    #[serde(default)]
    pub contains: Option<String>,
    /// Presence or absence check (`true` = must exist and be non-null; `false` = must be absent).
    #[serde(default)]
    pub exists: Option<bool>,
}

impl MatcherCondition {
    /// Returns `true` when no predicate field was populated.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.equals.is_none()
            && self.not_equals.is_none()
            && self.contains.is_none()
            && self.exists.is_none()
    }
}

/// Declarative load test profile (`*.load.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LoadSpec {
    /// Spec version (`"0.1"`).
    pub torr: String,
    /// Resource kind (`"load"`).
    pub kind: String,
    /// Load profile name.
    pub name: String,
    /// Target environment name.
    #[serde(default)]
    pub environment: Option<String>,
    /// Named scenarios participating in the load run.
    pub scenarios: BTreeMap<String, ScenarioSpec>,
    /// Executor model and schedule parameters.
    pub executor: ExecutorSpec,
    /// Preserved top-level `x-*` extension keys.
    #[serde(skip)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

/// One scenario entry in a [`LoadSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScenarioSpec {
    /// Relative path to a `.req.yaml` file.
    pub run: PathBuf,
    /// Relative selection weight.
    #[serde(default = "default_weight")]
    pub weight: u32,
}

const fn default_weight() -> u32 {
    100
}

/// Supported load generator executors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ExecutorSpec {
    /// Closed-loop fixed virtual users executing back-to-back iterations.
    ConstantVus {
        vus: u32,
        duration: DurationSpec,
        #[serde(rename = "gracefulStop", default)]
        graceful_stop: Option<DurationSpec>,
    },
    /// Open-loop constant arrival rate independent of response latency.
    ConstantArrivalRate {
        rate: f64,
        #[serde(rename = "timeUnit", default)]
        time_unit: Option<DurationSpec>,
        duration: DurationSpec,
        #[serde(rename = "preAllocatedVUs", default)]
        pre_allocated_vus: Option<u32>,
        #[serde(rename = "maxVUs")]
        max_vus: u32,
        #[serde(rename = "gracefulStop", default)]
        graceful_stop: Option<DurationSpec>,
    },
}

/// Declarative multi-step request chain specification (`*.flow.yaml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FlowSpec {
    /// Spec version (`"0.1"`).
    pub torr: String,
    /// Resource kind (`"flow"`).
    pub kind: String,
    /// Flow display name.
    pub name: String,
    /// Optional human-readable description.
    #[serde(default)]
    pub description: Option<String>,
    /// Searchable classification tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Flow-scoped default variables.
    #[serde(default)]
    pub vars: BTreeMap<String, serde_json::Value>,
    /// Ordered sequence of request steps executed in this flow.
    pub steps: Vec<FlowStepSpec>,
    /// Preserved top-level `x-*` extension keys.
    #[serde(skip)]
    pub extensions: BTreeMap<String, serde_json::Value>,
}

/// One execution step inside a [`FlowSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FlowStepSpec {
    /// Optional unique step identifier within the flow.
    #[serde(default)]
    pub id: Option<String>,
    /// Optional display name for this step.
    #[serde(default)]
    pub name: Option<String>,
    /// Path reference to a `*.req.yaml` file (mutually exclusive with `request`).
    #[serde(rename = "ref", default)]
    pub request_ref: Option<PathBuf>,
    /// Inline HTTP request definition (mutually exclusive with `ref`).
    #[serde(default)]
    pub request: Option<InlineRequestSpec>,
    /// Per-step request field overrides applied before variable interpolation.
    #[serde(default)]
    pub with: BTreeMap<String, serde_json::Value>,
    /// Variable extractions evaluated via CEL against the step response.
    #[serde(default)]
    pub extract: BTreeMap<String, String>,
    /// Assertions evaluated for this step.
    #[serde(default)]
    pub assert: Vec<AssertionSpec>,
}

impl FlowStepSpec {
    /// Returns the step `id` when defined, or a deterministic `step-<N>` label.
    #[must_use]
    pub fn display_id(&self, index: usize) -> String {
        self.id
            .clone()
            .unwrap_or_else(|| format!("step-{}", index + 1))
    }
}

/// Inline request payload inside a [`FlowStepSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InlineRequestSpec {
    /// HTTP transport configuration.
    pub http: HttpRequestSpec,
    /// Assertions verified on the inline request response.
    #[serde(default)]
    pub assert: Vec<AssertionSpec>,
    /// Variable extractions evaluated against the inline request response.
    #[serde(default)]
    pub extract: BTreeMap<String, String>,
}
