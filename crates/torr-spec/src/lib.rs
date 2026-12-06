//! Declarative YAML spec AST, loader, validation, and template resolution for Torr.

#![forbid(unsafe_code)]

pub mod duration;
pub mod error;
pub mod loader;
pub mod types;
pub mod vars;

pub use duration::DurationSpec;
pub use error::SpecError;
pub use loader::{
    find_workspace_root, load_env, load_flow, load_load_spec, load_request, load_workspace,
    parse_env_str, parse_flow_str, parse_load_spec_str, parse_request_str, parse_workspace_str,
};
pub use types::{
    ApiKeyLocation, AssertionSpec, AuthSpec, BodyAssertion, BodySpec, EnvSpec, ExecutorSpec,
    FieldMatcher, FlowSpec, FlowStepSpec, HeaderAssertion, HttpRequestSpec, InlineRequestSpec,
    LoadSpec, MatcherCondition, RequestOptions, RequestSpec, ScenarioSpec, StatusAssertion,
    WorkspaceDefaults, WorkspaceSpec,
};
pub use vars::{ResolvedBody, ResolvedRequest, VarResolver, resolve_secret_uri};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    #[test]
    fn rejects_unknown_fields_top_level_and_nested() {
        let bad_ws = r#"
torr: "0.1"
kind: workspace
name: demo
unknownTopField: true
"#;
        let err = parse_workspace_str(bad_ws, Path::new("torr.yaml")).unwrap_err();
        assert!(matches!(err, SpecError::Yaml { .. }));

        let bad_req = r#"
torr: "0.1"
kind: request
name: test
http:
  method: GET
  url: https://example.com
  typoField: 123
"#;
        let err = parse_request_str(bad_req, Path::new("req.yaml")).unwrap_err();
        assert!(matches!(err, SpecError::Yaml { .. }));

        let bad_matcher = r#"
torr: "0.1"
kind: request
name: test
http:
  method: GET
  url: https://example.com
assert:
  - body:
      "$.ok":
        equlas: true
"#;
        let err = parse_request_str(bad_matcher, Path::new("req.yaml")).unwrap_err();
        assert!(matches!(err, SpecError::Yaml { .. }));
    }

    #[test]
    fn preserves_x_extensions_alongside_strict_schema() {
        let raw = r#"
torr: "0.1"
kind: request
name: demo
x-owner: platform-qa
x-meta:
  priority: 1
http:
  method: GET
  url: https://example.com
"#;
        let spec = parse_request_str(raw, Path::new("req.yaml")).unwrap();
        assert_eq!(spec.extensions.get("x-owner"), Some(&json!("platform-qa")));
        assert_eq!(
            spec.extensions.get("x-meta"),
            Some(&json!({ "priority": 1 }))
        );
    }

    #[test]
    fn enforces_variable_precedence_and_secret_resolution() {
        let ws = parse_workspace_str(
            r#"
torr: "0.1"
kind: workspace
name: demo
vars:
  host: from-workspace
  onlyWs: ws-val
"#,
            Path::new("torr.yaml"),
        )
        .unwrap();

        let path_secret_env = parse_env_str(
            r#"
torr: "0.1"
kind: environment
name: local
vars:
  host: from-env
  onlyEnv: env-val
secrets:
  pathVal: secret://env/PATH
"#,
            Path::new("local.env.yaml"),
        )
        .unwrap();

        let overrides = BTreeMap::from([("host".to_string(), "from-cli".to_string())]);
        let resolver =
            VarResolver::from_layers(Some(&ws), Some(&path_secret_env), &overrides).unwrap();

        assert_eq!(resolver.interpolate_str("{{ host }}").unwrap(), "from-cli");
        assert_eq!(
            resolver.interpolate_str("{{ onlyEnv }}").unwrap(),
            "env-val"
        );
        assert_eq!(resolver.interpolate_str("{{ onlyWs }}").unwrap(), "ws-val");
        assert!(
            !resolver
                .interpolate_str("{{ secrets.pathVal }}")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn reports_secret_and_template_errors() {
        let missing = resolve_secret_uri("secret://env/TORR_DEFINITELY_MISSING_VAR_9999");
        assert!(matches!(missing, Err(SpecError::MissingEnvSecret { .. })));

        let unsupported = resolve_secret_uri("secret://vault/kv/orders");
        assert!(matches!(
            unsupported,
            Err(SpecError::UnsupportedSecretScheme { .. })
        ));

        let invalid = resolve_secret_uri("not-a-secret-uri");
        assert!(matches!(invalid, Err(SpecError::InvalidSecretUri { .. })));

        let resolver = VarResolver::default();
        assert!(matches!(
            resolver.interpolate_str("https://{{ missing }}/get"),
            Err(SpecError::UndefinedVariable { .. })
        ));
        assert!(matches!(
            resolver.interpolate_str("https://{{ unclosed"),
            Err(SpecError::UnclosedTemplate { .. })
        ));
    }

    #[test]
    fn resolves_request_defaults_auth_and_json_body() {
        let ws = parse_workspace_str(
            r#"
torr: "0.1"
kind: workspace
name: demo
defaults:
  timeout: 12s
  followRedirects: false
  headers:
    User-Agent: "torr/{{ ver }}"
    X-Shared: from-workspace
vars:
  ver: "0.1.0"
  baseUrl: https://example.com
  user: alice
  pass: s3cr3t
"#,
            Path::new("torr.yaml"),
        )
        .unwrap();

        let req = parse_request_str(
            r#"
torr: "0.1"
kind: request
name: Create item
http:
  method: post
  url: "{{ baseUrl }}/items"
  query:
    dryRun: "{{ flag }}"
  headers:
    x-shared: from-request
  auth:
    type: basic
    username: "{{ user }}"
    password: "{{ pass }}"
  body:
    json:
      actor: "{{ user }}"
      count: 2
"#,
            Path::new("req.yaml"),
        )
        .unwrap();

        let overrides = BTreeMap::from([("flag".to_string(), "true".to_string())]);
        let resolver = VarResolver::from_layers(Some(&ws), None, &overrides).unwrap();
        let resolved = req.resolve(&resolver, ws.defaults.as_ref()).unwrap();

        assert_eq!(resolved.method, "POST");
        assert_eq!(resolved.url, "https://example.com/items");
        assert_eq!(
            resolved.query.get("dryRun").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            resolved.headers.get("User-Agent").map(String::as_str),
            Some("torr/0.1.0")
        );
        assert_eq!(
            resolved.headers.get("x-shared").map(String::as_str),
            Some("from-request")
        );
        assert!(!resolved.headers.contains_key("X-Shared"));
        assert_eq!(
            resolved.headers.get("Authorization").map(String::as_str),
            Some("Basic YWxpY2U6czNjcjN0")
        );
        assert_eq!(resolved.timeout, Duration::from_secs(12));
        assert!(!resolved.follow_redirects);
        assert_eq!(
            resolved.body,
            Some(ResolvedBody::Json(json!({ "actor": "alice", "count": 2 })))
        );
    }

    #[test]
    fn parses_load_specs_for_closed_and_open_executors() {
        let closed_yaml = r#"
torr: "0.1"
kind: load
name: Smoke closed
environment: local
scenarios:
  smoke:
    run: requests/get.req.yaml
    weight: 100
executor:
  type: constant-vus
  vus: 10
  duration: 15s
  gracefulStop: 2s
"#;
        let closed = parse_load_spec_str(closed_yaml, Path::new("smoke.load.yaml")).unwrap();
        assert!(matches!(
            closed.executor,
            ExecutorSpec::ConstantVus { vus: 10, .. }
        ));

        let open_yaml = r#"
torr: "0.1"
kind: load
name: Open arrival
scenarios:
  api:
    run: requests/get.req.yaml
executor:
  type: constant-arrival-rate
  rate: 250
  timeUnit: 1s
  duration: 30s
  preAllocatedVUs: 25
  maxVUs: 200
"#;
        let open = parse_load_spec_str(open_yaml, Path::new("open.load.yaml")).unwrap();
        assert!(matches!(
            open.executor,
            ExecutorSpec::ConstantArrivalRate {
                max_vus: 200,
                pre_allocated_vus: Some(25),
                ..
            }
        ));
    }

    #[test]
    fn parses_and_validates_flow_specs() {
        let yaml = r#"
torr: "0.1"
kind: flow
name: Signup and order
description: Two-step flow
tags: [e2e]
x-owner: platform
vars:
  qty: 2
steps:
  - id: step_one
    ref: ../requests/one.req.yaml
    with:
      body.json.user.email: "{{ email }}"
      headers.x-custom: "abc"
    extract:
      token: res.body.token
    assert:
      - res.status == 200
  - id: step_two
    request:
      http:
        method: POST
        url: "{{ baseUrl }}/orders"
        body:
          json:
            qty: "{{ qty }}"
    assert:
      - status: 201
"#;
        let flow = parse_flow_str(yaml, Path::new("chain.flow.yaml")).unwrap();
        assert_eq!(flow.name, "Signup and order");
        assert_eq!(flow.extensions.get("x-owner"), Some(&json!("platform")));
        assert_eq!(flow.vars.get("qty"), Some(&json!(2)));
        assert_eq!(flow.steps.len(), 2);
        assert_eq!(flow.steps[0].display_id(0), "step_one");
        assert!(flow.steps[0].request_ref.is_some());
        assert!(flow.steps[1].request.is_some());

        let empty_steps = r#"
torr: "0.1"
kind: flow
name: Empty
steps: []
"#;
        assert!(matches!(
            parse_flow_str(empty_steps, Path::new("f.flow.yaml")),
            Err(SpecError::Validation { .. })
        ));

        let both_ref_and_inline = r#"
torr: "0.1"
kind: flow
name: Dual
steps:
  - id: bad
    ref: a.req.yaml
    request:
      http:
        method: GET
        url: https://example.com
"#;
        assert!(matches!(
            parse_flow_str(both_ref_and_inline, Path::new("f.flow.yaml")),
            Err(SpecError::Validation { .. })
        ));

        let dup_ids = r#"
torr: "0.1"
kind: flow
name: Dup IDs
steps:
  - id: same
    ref: a.req.yaml
  - id: same
    ref: b.req.yaml
"#;
        assert!(matches!(
            parse_flow_str(dup_ids, Path::new("f.flow.yaml")),
            Err(SpecError::Validation { .. })
        ));

        let unknown_field = r#"
torr: "0.1"
kind: flow
name: Unknown
steps:
  - id: one
    ref: a.req.yaml
    bogus: true
"#;
        assert!(matches!(
            parse_flow_str(unknown_field, Path::new("f.flow.yaml")),
            Err(SpecError::Yaml { .. })
        ));
    }

    #[test]
    fn applies_with_overrides_and_tracks_typed_vars() {
        let mut req = parse_request_str(
            r#"
torr: "0.1"
kind: request
name: Post
http:
  method: POST
  url: "{{ baseUrl }}/items"
  headers:
    X-Shared: old
  body:
    json:
      service: torr
      stage: 2
"#,
            Path::new("req.yaml"),
        )
        .unwrap();

        let overrides = BTreeMap::from([
            ("http.url".to_string(), json!("{{ baseUrl }}/echo")),
            ("headers.x-shared".to_string(), json!("new")),
            ("query.verbose".to_string(), json!(true)),
            ("body.json.nested.token".to_string(), json!("{{ tok }}")),
        ]);
        req.apply_with_overrides(&overrides).unwrap();

        let mut resolver = VarResolver::default();
        resolver.set_var("baseUrl", json!("http://127.0.0.1:9000"));
        resolver.set_var("tok", json!("abc-123"));
        resolver.set_var("count", json!(42));

        let json_vars = resolver.vars_as_json();
        assert_eq!(json_vars.get("count"), Some(&json!(42)));

        let resolved = req.resolve(&resolver, None).unwrap();
        assert_eq!(resolved.url, "http://127.0.0.1:9000/echo");
        assert_eq!(
            resolved.headers.get("x-shared").map(String::as_str),
            Some("new")
        );
        assert!(!resolved.headers.contains_key("X-Shared"));
        assert_eq!(
            resolved.query.get("verbose").map(String::as_str),
            Some("true")
        );
        assert_eq!(
            resolved.body,
            Some(ResolvedBody::Json(json!({
                "service": "torr",
                "stage": 2,
                "nested": { "token": "abc-123" }
            })))
        );

        let bad_path = BTreeMap::from([("unknown.field".to_string(), json!("x"))]);
        assert!(matches!(
            req.apply_with_overrides(&bad_path),
            Err(SpecError::Validation { .. })
        ));

        let bad_intermediate = BTreeMap::from([("body.json.stage.sub".to_string(), json!("x"))]);
        assert!(matches!(
            req.apply_with_overrides(&bad_intermediate),
            Err(SpecError::Validation { .. })
        ));
    }
}
