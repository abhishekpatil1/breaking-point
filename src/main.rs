//! Stage 1: `torr send` — Your first Rust CLI & HTTP client.
//!
//! Goal: Make this command work:
//!   cargo run -- send GET https://httpbin.org/get -H "X-Demo: hello"
//!
//! Run unit tests anytime with:
//!   cargo test
//!
//! Work through TODO 1 -> TODO 4 in order. Every Rust concept used here is
//! explained in the comments right above each step.

use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use reqwest::{Client, Method};

// ---------------------------------------------------------------------------
// CLI definition (already wired up so `cargo run -- --help` works right away!)
// ---------------------------------------------------------------------------

/// `#[derive(Parser)]` is a Rust "derive macro": at compile time, `clap` reads
/// this struct and writes all the command-line flag parsing code for you.
#[derive(Parser, Debug)]
#[command(
    name = "torr",
    version,
    about = "Open-source API testing & load workbench (Stage 1)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

/// Rust enums can hold data inside each variant! Here `Command::Send` holds the
/// method, url, headers, and optional request body.
#[derive(Subcommand, Debug)]
enum Command {
    /// Send a single HTTP request and print status, latency, and response body
    Send {
        /// HTTP method (GET, POST, PUT, DELETE, PATCH, ...)
        method: String,

        /// Full target URL (e.g. https://httpbin.org/get)
        url: String,

        /// Request header in "Key: Value" format (can be passed multiple times)
        #[arg(short = 'H', long = "header")]
        headers: Vec<String>,

        /// Optional raw request body (e.g. '{"hello":"world"}')
        #[arg(short = 'd', long = "data")]
        body: Option<String>,
    },
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// `#[tokio::main]` turns `async fn main()` into a normal `main()` running on
/// Tokio's async runtime. Returning `Result<()>` lets us use `?` everywhere:
/// if anything fails, Rust prints the error nicely and exits with code 1.
#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    // `match` is like a supercharged `switch` that forces you to handle EVERY
    // variant of an enum at compile time.
    match cli.command {
        Command::Send {
            method,
            url,
            headers,
            body,
        } => {
            // `&url` borrows `url` instead of moving ownership.
            // `await` waits for the async HTTP call without blocking the OS thread.
            // `?` returns the `Err(...)` early if `handle_send` fails.
            handle_send(&method, &url, &headers, body.as_deref()).await?;
        }
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// TODO 1: Ownership, Borrowing (`&str`), `Option`, and `Result`
// ---------------------------------------------------------------------------
// Parse a single header string like `"Content-Type: application/json"` into
// `("Content-Type", "application/json")`.
//
// Why `(&str, &str)`? Instead of allocating two new `String`s on the heap, we
// return two "string slices" borrowing directly from `raw`.
//
// Hints:
//   1. `raw.split_once(':')` returns `Option<(&str, &str)>`:
//      - `Some((key, val))` if `:` was found
//      - `None` if there was no `:`
//   2. You can convert `Option` to `Result` with `.with_context(|| format!(...))?`
//      OR match on `Some` / `None` and call `bail!("...")`.
//   3. Call `.trim()` on both `key` and `val`.
//   4. If `key.is_empty()`, call `bail!("header name cannot be empty in '{raw}'")`.
//
// Verify with: `cargo test parse_header`
fn parse_header(raw: &str) -> Result<(&str, &str)> {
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

// ---------------------------------------------------------------------------
// TODO 2: Parsing into a typed Rust value (`Method`)
// ---------------------------------------------------------------------------
// Convert a string like `"get"` or `"POST"` into a `reqwest::Method`.
//
// Hints:
//   1. `Method::from_bytes` expects uppercase ASCII bytes, so first make an
//      uppercase owned `String`: `let upper = raw.trim().to_uppercase();`
//   2. `upper.parse::<Method>()` (or `Method::from_bytes(upper.as_bytes())`)
//      returns a `Result<Method, InvalidMethod>`.
//   3. Attach a friendly error message with `.with_context(|| format!("invalid HTTP method: '{raw}'"))`.
//
// Verify with: `cargo test parse_method`
fn parse_method(raw: &str) -> Result<Method> {
    let upper = raw.trim().to_uppercase();
    upper
        .parse::<Method>()
        .with_context(|| format!("invalid HTTP method: '{raw}'"))
}

// ---------------------------------------------------------------------------
// TODO 3: Async HTTP Request + Timing (`Instant::now()`)
// ---------------------------------------------------------------------------
// Build and send the HTTP request, measure how long it took, and print:
//   - Status code + latency in milliseconds (e.g. `HTTP 200 OK (142.3 ms)`)
//   - Response headers
//   - Response body (via `format_body` from TODO 4)
//
// Hints:
//   1. Create a client: `let client = Client::new();`
//   2. Parse the method using your `parse_method(method)?` helper.
//   3. Start a request builder: `let mut req = client.request(parsed_method, url);`
//      (Notice `mut`! Variables in Rust are immutable by default unless you write `mut`.)
//   4. Loop over `headers`:
//        for raw_header in headers {
//            let (key, val) = parse_header(raw_header)?;
//            req = req.header(key, val);
//        }
//   5. If `body` is `Some(text)`, attach it:
//        if let Some(text) = body {
//            req = req.body(text.to_string());
//        }
//   6. Start the stopwatch right before sending:
//        let started = Instant::now();
//        let response = req.send().await.with_context(|| format!("request to {url} failed"))?;
//   7. Extract `status = response.status()`, print response headers (`for (k, v) in response.headers()`),
//      then read the body (`let text = response.text().await?;`),
//      then capture `let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;`.
//   8. Print the summary line + `format_body(&text)`.
//
// Verify with: `cargo run -- send GET https://httpbin.org/get -H "X-Test: torr"`
async fn handle_send(
    method: &str,
    url: &str,
    headers: &[String],
    body: Option<&str>,
) -> Result<()> {
    let client = Client::new();
    let parsed_method = parse_method(method)?;
    let mut req = client.request(parsed_method, url);

    for raw_header in headers {
        let (key, val) = parse_header(raw_header)?;
        req = req.header(key, val);
    }

    if let Some(text) = body {
        req = req.body(text.to_string());
    }

    let started = Instant::now();
    let response = req
        .send()
        .await
        .with_context(|| format!("request to {url} failed"))?;
    let status = response.status();
    let resp_headers = response.headers().clone();
    let text = response
        .text()
        .await
        .with_context(|| format!("failed reading response body from {url}"))?;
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

// ---------------------------------------------------------------------------
// TODO 4: Pattern matching on `Result` (`serde_json`)
// ---------------------------------------------------------------------------
// If `raw_body` is valid JSON, return it pretty-printed with 2-space indentation.
// Otherwise, return `raw_body.to_string()` unchanged.
//
// Hints:
//   match serde_json::from_str::<serde_json::Value>(raw_body) {
//       Ok(json) => ...,   // `serde_json::to_string_pretty(&json).unwrap_or_else(|_| raw_body.to_string())`
//       Err(_) => ...,     // not JSON (e.g. HTML or plain text)
//   }
//
// Verify with: `cargo test format_body`
fn format_body(raw_body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw_body) {
        Ok(json) => serde_json::to_string_pretty(&json).unwrap_or_else(|_| raw_body.to_string()),
        Err(_) => raw_body.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Unit Tests (`cargo test`)
// ---------------------------------------------------------------------------
// `#[cfg(test)]` means this module is ONLY compiled when running `cargo test`,
// never included in your final production binary!
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_header_valid() {
        let (k, v) = parse_header("Content-Type: application/json").unwrap();
        assert_eq!(k, "Content-Type");
        assert_eq!(v, "application/json");

        // Value itself can contain a colon (like a URL or timestamp)!
        let (k2, v2) = parse_header("  X-Callback : https://example.com:8443/hook ").unwrap();
        assert_eq!(k2, "X-Callback");
        assert_eq!(v2, "https://example.com:8443/hook");
    }

    #[test]
    fn test_parse_header_invalid() {
        assert!(parse_header("MissingColon").is_err());
        assert!(parse_header(": no-key").is_err());
        assert!(parse_header("   : val").is_err());
    }

    #[test]
    fn test_parse_method_case_insensitive() {
        assert_eq!(parse_method("get").unwrap(), Method::GET);
        assert_eq!(parse_method("Post").unwrap(), Method::POST);
        assert_eq!(parse_method("  patch  ").unwrap(), Method::PATCH);
        assert!(parse_method("").is_err());
        assert!(parse_method("BAD METHOD").is_err());
    }

    #[test]
    fn test_format_body_json_and_plain() {
        let pretty = format_body(r#"{"ok":true,"count":3}"#);
        assert!(pretty.contains('\n'));
        assert!(pretty.contains("\"ok\": true"));

        assert_eq!(format_body("plain text response"), "plain text response");
    }
}
