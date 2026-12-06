//! CEL assertion and variable-extraction engine for Torr.
//!
//! Provides a compile-once / evaluate-many [`CompiledExpr`] abstraction without exposing
//! third-party CEL runtime types in the crate's public API.

#![forbid(unsafe_code)]

pub mod context;
pub mod error;
pub mod program;

pub use context::{EnvContext, EvalContext, ResponseContext};
pub use error::ExprError;
pub use program::CompiledExpr;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;

    fn sample_context() -> EvalContext {
        let headers = vec![
            (
                "Content-Type".to_string(),
                "application/json; charset=utf-8".to_string(),
            ),
            ("X-Trace-Id".to_string(), "trace-abc-123".to_string()),
        ];
        let body = serde_json::to_string(&json!({
            "ok": true,
            "token": "tok_987654",
            "stage": 2,
            "tags": ["smoke", "flow"],
            "items": [
                { "id": 10, "name": "alpha" },
                { "id": 42, "name": "widget" }
            ],
            "user": { "email": "alice@example.com" }
        }))
        .unwrap();

        let env = EnvContext {
            name: Some("staging".to_string()),
            protected: true,
            vars: BTreeMap::from([("region".to_string(), json!("ap-south-1"))]),
        };

        EvalContext::new()
            .with_response(ResponseContext::from_raw(200, headers, body, 123.5))
            .with_vars(BTreeMap::from([
                ("expectedService".to_string(), json!("orders")),
                ("expectedId".to_string(), json!(42)),
            ]))
            .with_env(env)
    }

    #[test]
    fn compile_once_and_evaluate_across_multiple_contexts() {
        let compiled = CompiledExpr::compile("res.status == 200 && res.durationMs < 250").unwrap();
        assert_eq!(
            compiled.source(),
            "res.status == 200 && res.durationMs < 250"
        );

        let fast_ctx = sample_context();
        assert!(compiled.eval_bool(&fast_ctx).unwrap());

        let slow_ctx = EvalContext::new().with_response(ResponseContext::from_raw(
            200,
            Vec::<(String, String)>::new(),
            "{}",
            310.0,
        ));
        assert!(!compiled.eval_bool(&slow_ctx).unwrap());

        let bad_status_ctx = EvalContext::new().with_response(ResponseContext::from_raw(
            503,
            Vec::<(String, String)>::new(),
            "{}",
            25.0,
        ));
        assert!(!compiled.eval_bool(&bad_status_ctx).unwrap());
    }

    #[test]
    fn evaluates_json_fields_headers_vars_and_env() {
        let ctx = sample_context();

        let nested = CompiledExpr::compile("res.body.items[1].id == vars.expectedId").unwrap();
        assert!(nested.eval_bool(&ctx).unwrap());

        let stage = CompiledExpr::compile("res.body.stage == 2").unwrap();
        assert!(stage.eval_bool(&ctx).unwrap());

        let header =
            CompiledExpr::compile("res.headers[\"content-type\"].contains(\"application/json\")")
                .unwrap();
        assert!(header.eval_bool(&ctx).unwrap());

        let env_check = CompiledExpr::compile(
            "env.name == \"staging\" && env.protected && env.region == \"ap-south-1\"",
        )
        .unwrap();
        assert!(env_check.eval_bool(&ctx).unwrap());

        let var_expr = CompiledExpr::compile("vars.expectedService == \"orders\"").unwrap();
        assert!(var_expr.eval_bool(&ctx).unwrap());
    }

    #[test]
    fn supports_regex_size_and_contains_helpers() {
        let ctx = sample_context();

        let fn_regex = CompiledExpr::compile("regex(res.body.token, \"^tok_[0-9]+$\")").unwrap();
        assert!(fn_regex.eval_bool(&ctx).unwrap());

        let method_regex = CompiledExpr::compile("res.body.token.regex(\"^tok_[0-9]+$\")").unwrap();
        assert!(method_regex.eval_bool(&ctx).unwrap());

        let method_matches =
            CompiledExpr::compile("res.body.token.matches(\"^tok_[0-9]+$\")").unwrap();
        assert!(method_matches.eval_bool(&ctx).unwrap());

        let size_expr = CompiledExpr::compile("size(res.body.items) == 2").unwrap();
        assert!(size_expr.eval_bool(&ctx).unwrap());

        let list_contains = CompiledExpr::compile("res.body.tags.contains(\"smoke\")").unwrap();
        assert!(list_contains.eval_bool(&ctx).unwrap());

        let bad_regex = CompiledExpr::compile("regex(res.body.token, \"[unclosed\")").unwrap();
        assert!(matches!(
            bad_regex.eval_bool(&ctx),
            Err(ExprError::Eval { .. })
        ));
    }

    #[test]
    fn handles_non_json_body_and_extraction_formats() {
        let ctx = EvalContext::new().with_response(ResponseContext::from_raw(
            200,
            vec![("Content-Type".to_string(), "text/plain".to_string())],
            "plain text response",
            12.4,
        ));

        let body_expr = CompiledExpr::compile("res.body == \"plain text response\"").unwrap();
        assert!(body_expr.eval_bool(&ctx).unwrap());

        let text_expr = CompiledExpr::compile("res.text.contains(\"response\")").unwrap();
        assert!(text_expr.eval_bool(&ctx).unwrap());

        let json_ctx = sample_context();
        let token_expr = CompiledExpr::compile("res.body.token").unwrap();
        assert_eq!(token_expr.eval(&json_ctx).unwrap(), json!("tok_987654"));
        assert_eq!(token_expr.eval_string(&json_ctx).unwrap(), "tok_987654");

        let id_expr = CompiledExpr::compile("res.body.items[1].id").unwrap();
        assert_eq!(id_expr.eval(&json_ctx).unwrap(), json!(42));
        assert_eq!(id_expr.eval_string(&json_ctx).unwrap(), "42");
    }

    #[test]
    fn reports_typed_compile_eval_and_type_errors() {
        assert!(matches!(
            CompiledExpr::compile("   "),
            Err(ExprError::Compile { .. })
        ));
        assert!(matches!(
            CompiledExpr::compile("res.status == "),
            Err(ExprError::Compile { .. })
        ));

        let ctx = sample_context();
        let missing_var = CompiledExpr::compile("unknownRoot.field == 1").unwrap();
        assert!(matches!(
            missing_var.eval_bool(&ctx),
            Err(ExprError::Eval { .. })
        ));

        let missing_key = CompiledExpr::compile("res.body.doesNotExist").unwrap();
        assert!(matches!(
            missing_key.eval(&ctx),
            Err(ExprError::Eval { .. })
        ));

        let not_bool = CompiledExpr::compile("res.status + 1").unwrap();
        assert!(matches!(
            not_bool.eval_bool(&ctx),
            Err(ExprError::NotBoolean { actual, .. }) if actual == "int"
        ));
    }
}
