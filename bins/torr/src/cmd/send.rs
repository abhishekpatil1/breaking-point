//! One-shot ad-hoc HTTP request execution (`torr send`).

use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::Args;
use reqwest::{Client, Method};

/// Arguments for the `torr send` subcommand.
#[derive(Debug, Clone, Args)]
pub struct SendArgs {
    /// HTTP method (`GET`, `POST`, `PUT`, `DELETE`, `PATCH`, etc.).
    pub method: String,
    /// Full target URL (e.g. `https://httpbin.org/get`).
    pub url: String,
    /// Request header in `"Key: Value"` format (repeatable).
    #[arg(short = 'H', long = "header")]
    pub headers: Vec<String>,
    /// Optional raw request body.
    #[arg(short = 'd', long = "data")]
    pub body: Option<String>,
}

/// Parses a single `"Key: Value"` header argument into borrowed slices.
pub fn parse_header(raw: &str) -> Result<(&str, &str)> {
    let (raw_key, raw_val) = raw
        .split_once(':')
        .with_context(|| format!("invalid header (missing ':'): '{raw}'"))?;
    let key = raw_key.trim();
    let val = raw_val.trim();

    if key.is_empty() {
        bail!("header name cannot be empty in '{raw}'");
    }

    Ok((key, val))
}

/// Parses an HTTP method string case-insensitively into a [`reqwest::Method`].
pub fn parse_method(raw: &str) -> Result<Method> {
    let upper = raw.trim().to_uppercase();
    upper
        .parse::<Method>()
        .with_context(|| format!("invalid HTTP method: '{raw}'"))
}

/// Pretty-prints valid JSON bodies with 2-space indentation; returns non-JSON unchanged.
#[must_use]
pub fn format_body(raw_body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw_body) {
        Ok(json) => serde_json::to_string_pretty(&json).unwrap_or_else(|_| raw_body.to_string()),
        Err(_) => raw_body.to_string(),
    }
}

/// Executes an ad-hoc HTTP request and prints status, latency, headers, and formatted body.
pub async fn execute(args: &SendArgs) -> Result<()> {
    let client = Client::new();
    let parsed_method = parse_method(&args.method)?;
    let mut req = client.request(parsed_method, &args.url);

    for raw_header in &args.headers {
        let (key, val) = parse_header(raw_header)?;
        req = req.header(key, val);
    }

    if let Some(text) = &args.body {
        req = req.body(text.clone());
    }

    let started = Instant::now();
    let response = req
        .send()
        .await
        .with_context(|| format!("request to {} failed", args.url))?;
    let status = response.status();
    let resp_headers = response.headers().clone();
    let text = response
        .text()
        .await
        .with_context(|| format!("failed reading response body from {}", args.url))?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;

    println!("HTTP {status} ({elapsed_ms:.1} ms)");
    for (name, val) in &resp_headers {
        println!("{name}: {}", val.to_str().unwrap_or("<non-utf8>"));
    }

    if !text.is_empty() {
        println!();
        println!("{}", format_body(&text));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_header_valid() {
        let (k, v) = parse_header("Content-Type: application/json").unwrap();
        assert_eq!(k, "Content-Type");
        assert_eq!(v, "application/json");

        let (k2, v2) = parse_header("  X-Callback : https://example.com:8443/hook ").unwrap();
        assert_eq!(k2, "X-Callback");
        assert_eq!(v2, "https://example.com:8443/hook");
    }

    #[test]
    fn parse_header_invalid() {
        assert!(parse_header("MissingColon").is_err());
        assert!(parse_header(": no-key").is_err());
        assert!(parse_header("   : val").is_err());
    }

    #[test]
    fn parse_method_case_insensitive() {
        assert_eq!(parse_method("get").unwrap(), Method::GET);
        assert_eq!(parse_method("Post").unwrap(), Method::POST);
        assert_eq!(parse_method("  patch  ").unwrap(), Method::PATCH);
        assert!(parse_method("").is_err());
        assert!(parse_method("BAD METHOD").is_err());
    }

    #[test]
    fn format_body_json_and_plain() {
        let pretty = format_body(r#"{"ok":true,"count":3}"#);
        assert!(pretty.contains('\n'));
        assert!(pretty.contains("\"ok\": true"));

        assert_eq!(format_body("plain text response"), "plain text response");
    }
}
