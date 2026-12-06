//! Compile-once / evaluate-many CEL expression wrapper.

use std::sync::Arc;

use cel::{Program, Value as CelValue};

use crate::context::EvalContext;
use crate::error::ExprError;

/// Compiled CEL expression ready for repeated evaluation across requests or iterations.
#[derive(Debug, Clone)]
pub struct CompiledExpr {
    source: String,
    program: Arc<Program>,
}

impl CompiledExpr {
    /// Parses and compiles a CEL expression string.
    pub fn compile(expr: &str) -> Result<Self, ExprError> {
        let trimmed = expr.trim();
        if trimmed.is_empty() {
            return Err(ExprError::Compile {
                expr: expr.to_string(),
                message: "expression must not be empty".to_string(),
            });
        }

        let program = Program::compile(trimmed).map_err(|err| ExprError::Compile {
            expr: expr.to_string(),
            message: err.to_string(),
        })?;

        Ok(Self {
            source: expr.to_string(),
            program: Arc::new(program),
        })
    }

    /// Returns the original expression source text passed to [`Self::compile`].
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluates the expression against `ctx` and returns the result as a JSON value.
    pub fn eval(&self, ctx: &EvalContext) -> Result<serde_json::Value, ExprError> {
        let value = self.execute_raw(ctx)?;
        value.json().map_err(|err| ExprError::Conversion {
            expr: self.source.clone(),
            message: err.to_string(),
        })
    }

    /// Evaluates the expression against `ctx` and requires a boolean outcome.
    pub fn eval_bool(&self, ctx: &EvalContext) -> Result<bool, ExprError> {
        let value = self.execute_raw(ctx)?;
        match value {
            CelValue::Bool(b) => Ok(b),
            other => Err(ExprError::NotBoolean {
                expr: self.source.clone(),
                actual: cel_type_name(&other).to_string(),
            }),
        }
    }

    /// Evaluates the expression against `ctx` and formats the result as a string suitable for
    /// `{{ var }}` template interpolation.
    pub fn eval_string(&self, ctx: &EvalContext) -> Result<String, ExprError> {
        let json_val = self.eval(ctx)?;
        Ok(match json_val {
            serde_json::Value::String(s) => s,
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Null => String::new(),
            other @ (serde_json::Value::Array(_) | serde_json::Value::Object(_)) => {
                other.to_string()
            }
        })
    }

    fn execute_raw(&self, ctx: &EvalContext) -> Result<CelValue, ExprError> {
        let cel_ctx = ctx.to_cel_context();
        self.program
            .execute(&cel_ctx)
            .map_err(|err| ExprError::Eval {
                expr: self.source.clone(),
                message: err.to_string(),
            })
    }
}

fn cel_type_name(val: &CelValue) -> &'static str {
    match val {
        CelValue::List(_) => "list",
        CelValue::Map(_) => "map",
        CelValue::Function(_, _) => "function",
        CelValue::Int(_) => "int",
        CelValue::UInt(_) => "uint",
        CelValue::Float(_) => "float",
        CelValue::String(_) => "string",
        CelValue::Bytes(_) => "bytes",
        CelValue::Bool(_) => "bool",
        CelValue::Duration(_) => "duration",
        CelValue::Timestamp(_) => "timestamp",
        CelValue::Opaque(_) => "opaque",
        CelValue::Null => "null",
    }
}
