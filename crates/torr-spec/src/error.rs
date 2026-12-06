//! Typed error definitions for parsing, validating, and resolving Torr specs.

use std::path::PathBuf;

use thiserror::Error;

/// Errors produced when loading, validating, or resolving Torr YAML specs.
#[derive(Debug, Error)]
pub enum SpecError {
    /// Failed reading a spec file from disk.
    #[error("I/O error reading {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// Failed parsing YAML content.
    #[error("YAML parse error in {path}: {source}")]
    Yaml {
        path: PathBuf,
        #[source]
        source: serde_yaml_ng::Error,
    },

    /// Failed converting YAML extension values to JSON values.
    #[error("JSON conversion error in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    /// Top-level YAML value was not a mapping.
    #[error("invalid top-level YAML structure in {path}: {detail}")]
    InvalidTopLevel { path: PathBuf, detail: String },

    /// Unsupported `torr` schema version field.
    #[error("unsupported spec version in {path}: expected '0.1', found '{found}'")]
    InvalidVersion { path: PathBuf, found: String },

    /// Unexpected `kind` field for the target loader.
    #[error("invalid spec kind in {path}: expected '{expected}', found '{found}'")]
    InvalidKind {
        path: PathBuf,
        expected: &'static str,
        found: String,
    },

    /// Semantic validation failure on a parsed spec.
    #[error("validation error in {path}: {message}")]
    Validation { path: PathBuf, message: String },

    /// Invalid HTTP method token in a request spec.
    #[error("invalid HTTP method '{method}' in {path}")]
    InvalidMethod { path: PathBuf, method: String },

    /// Template placeholder referenced an undefined variable or secret.
    #[error("undefined template variable '{name}'")]
    UndefinedVariable { name: String },

    /// Template placeholder opened with `{{` without a closing `}}`.
    #[error("unclosed template expression in '{input}'")]
    UnclosedTemplate { input: String },

    /// Malformed `secret://` URI.
    #[error("invalid secret URI '{uri}': expected 'secret://<scheme>/<target>'")]
    InvalidSecretUri { uri: String },

    /// Secret URI uses an unsupported scheme in this build.
    #[error("unsupported secret scheme '{scheme}' (supported: env)")]
    UnsupportedSecretScheme { scheme: String },

    /// Referenced environment variable for `secret://env/<VAR>` is not set.
    #[error("missing environment variable '{env_var}' for secret://env/{env_var}")]
    MissingEnvSecret { env_var: String },
}
