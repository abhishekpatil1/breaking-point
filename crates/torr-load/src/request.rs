//! Pre-compiled HTTP request templates and pooled client execution.

use std::str::FromStr;
use std::time::Duration;

use bytes::Bytes;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Url};
use torr_spec::{ResolvedBody, ResolvedRequest};

use crate::error::LoadError;

/// Pre-parsed HTTP request template shared across worker tasks with zero per-iteration parsing.
#[derive(Debug, Clone)]
pub struct PreparedRequest {
    /// HTTP method.
    pub method: Method,
    /// Full URL including query parameters.
    pub url: Url,
    /// Pre-validated HTTP header map.
    pub headers: HeaderMap,
    /// Optional serialized request payload.
    pub body: Option<Bytes>,
    /// Effective per-request timeout.
    pub timeout: Duration,
    /// Whether HTTP redirects should be followed.
    pub follow_redirects: bool,
}

impl PreparedRequest {
    /// Compiles a [`ResolvedRequest`] into a reusable [`PreparedRequest`].
    pub fn from_resolved(resolved: &ResolvedRequest) -> Result<Self, LoadError> {
        let method = Method::from_bytes(resolved.method.as_bytes()).map_err(|err| {
            LoadError::RequestBuild(format!("invalid HTTP method '{}': {err}", resolved.method))
        })?;

        let mut url = Url::parse(&resolved.url).map_err(|err| {
            LoadError::RequestBuild(format!("invalid URL '{}': {err}", resolved.url))
        })?;
        if !resolved.query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in &resolved.query {
                pairs.append_pair(k, v);
            }
        }

        let mut headers = HeaderMap::new();
        for (raw_name, raw_val) in &resolved.headers {
            let name = HeaderName::from_str(raw_name).map_err(|err| {
                LoadError::RequestBuild(format!("invalid header name '{raw_name}': {err}"))
            })?;
            let val = HeaderValue::from_str(raw_val).map_err(|err| {
                LoadError::RequestBuild(format!("invalid header value for '{raw_name}': {err}"))
            })?;
            headers.insert(name, val);
        }

        let body = match &resolved.body {
            Some(ResolvedBody::Json(val)) => {
                let serialized = serde_json::to_vec(val).map_err(|err| {
                    LoadError::RequestBuild(format!("failed serializing JSON body: {err}"))
                })?;
                if !headers.contains_key(CONTENT_TYPE) {
                    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                }
                Some(Bytes::from(serialized))
            }
            Some(ResolvedBody::Text(text)) => Some(Bytes::copy_from_slice(text.as_bytes())),
            Some(ResolvedBody::Form(form)) => {
                let mut serializer = Url::parse("http://form.invalid").map_err(|err| {
                    LoadError::RequestBuild(format!("failed initializing form serializer: {err}"))
                })?;
                {
                    let mut pairs = serializer.query_pairs_mut();
                    for (k, v) in form {
                        pairs.append_pair(k, v);
                    }
                }
                let encoded = serializer.query().unwrap_or_default().to_string();
                if !headers.contains_key(CONTENT_TYPE) {
                    headers.insert(
                        CONTENT_TYPE,
                        HeaderValue::from_static("application/x-www-form-urlencoded"),
                    );
                }
                Some(Bytes::from(encoded))
            }
            None => None,
        };

        Ok(Self {
            method,
            url,
            headers,
            body,
            timeout: resolved.timeout,
            follow_redirects: resolved.follow_redirects,
        })
    }
}

/// Constructs a shared pooled [`reqwest::Client`] for load worker tasks.
pub fn build_http_client(
    timeout: Duration,
    follow_redirects: bool,
    pool_max_idle_per_host: usize,
) -> Result<Client, LoadError> {
    let policy = if follow_redirects {
        Policy::default()
    } else {
        Policy::none()
    };

    Client::builder()
        .timeout(timeout)
        .redirect(policy)
        .pool_max_idle_per_host(pool_max_idle_per_host.max(1))
        .build()
        .map_err(LoadError::from)
}

/// Executes one pre-compiled request and drains its response body without retaining it.
pub async fn execute_prepared(client: &Client, req: &PreparedRequest) -> Result<u16, String> {
    let mut builder = client
        .request(req.method.clone(), req.url.clone())
        .headers(req.headers.clone());

    if let Some(body) = &req.body {
        builder = builder.body(body.clone());
    }

    let response = builder.send().await.map_err(|err| err.to_string())?;
    let status = response.status().as_u16();
    response
        .bytes()
        .await
        .map_err(|err| format!("response body read failed: {err}"))?;

    Ok(status)
}
