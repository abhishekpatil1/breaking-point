//! Typed error definitions for CEL compilation, evaluation, and result conversion.

use thiserror::Error;

/// Errors raised while compiling or evaluating a CEL assertion or extraction expression.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExprError {
    /// Failed compiling a CEL expression string.
    #[error("failed compiling expression '{expr}': {message}")]
    Compile { expr: String, message: String },

    /// Failed evaluating a compiled CEL expression against a runtime context.
    #[error("failed evaluating expression '{expr}': {message}")]
    Eval { expr: String, message: String },

    /// Expression succeeded but yielded a non-boolean value when a boolean assertion was expected.
    #[error("expression '{expr}' returned {actual}, expected boolean")]
    NotBoolean { expr: String, actual: String },

    /// Evaluated CEL value could not be converted into a JSON value.
    #[error("failed converting expression '{expr}' result to JSON: {message}")]
    Conversion { expr: String, message: String },
}
