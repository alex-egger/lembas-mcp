//! What a host publishes, in a few lines.
//!
//! This is the one crate in the workspace that leaves the machine, and its tools say so:
//! `open_world_hint` is true where every other lembas tool sets it false.
//!
//! Known gap, stated rather than hidden: a model can point these tools at any URL, so
//! this crate does not yet stop it reaching a loopback or private address. Until that
//! guard exists, treat it as a tool for hosts you would let a person curl.

use std::time::Duration;

use lembas_core::{Budget, fit_rows};
use rmcp::{
    ErrorData, Json, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    tool, tool_handler, tool_router,
};
use serde::Serialize;

/// Most headers an answer may carry.
const MAX_HEADERS: usize = 40;

/// Make `ring` the process-wide rustls provider. reqwest is built without one so that the
/// build needs nothing beyond a C compiler; a client built before this runs fails rather
/// than quietly picking another backend. Idempotent.
///
/// `ring` is deprecated as a default provider because it has no post-quantum support.
/// It is still the one that builds with a C compiler alone: `aws-lc-rs` wants cmake, NASM
/// and libclang. Revisit when the build gains those.
#[allow(deprecated)]
pub fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// The server. It holds no state: every answer comes from one request.
#[derive(Debug, Clone)]
pub struct Net {
    tool_router: ToolRouter<Self>,
}

impl Default for Net {
    fn default() -> Self {
        Self::new()
    }
}

impl Net {
    pub fn new() -> Self {
        Self {
            tool_router: Self::tool_router(),
        }
    }
}

/// One header, as the answer carries it.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HeaderRow {
    pub name: String,
    pub value: String,
}

/// The answer to `http_headers`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HttpHeaders {
    /// The URL that was asked for.
    pub url: String,
    /// The URL the response actually came from, after any redirects.
    pub final_url: String,
    pub status: u16,
    /// Sorted by name.
    pub headers: Vec<HeaderRow>,
    /// How many headers were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `http_headers`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct HttpHeadersArgs {
    #[schemars(description = "An absolute http:// or https:// URL.")]
    pub url: String,
}

#[tool_router]
impl Net {
    #[tool(
        name = "http_headers",
        description = "The status and headers a URL answers with, sorted by name. The body \
is never read. Follows up to five redirects and gives up after ten seconds.",
        annotations(
            title = "HTTP headers for a URL",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    pub async fn http_headers(
        &self,
        Parameters(args): Parameters<HttpHeadersArgs>,
    ) -> Result<Json<HttpHeaders>, ErrorData> {
        let url = reqwest::Url::parse(&args.url)
            .map_err(|e| ErrorData::invalid_params(format!("not a URL: {e}"), None))?;

        match url.scheme() {
            "http" | "https" => {}
            other => {
                return Err(ErrorData::invalid_params(
                    format!("scheme {other} is not allowed; http and https only"),
                    None,
                ));
            }
        }

        install_tls_provider();

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|e| {
                ErrorData::internal_error(format!("could not build a client: {e}"), None)
            })?;

        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| ErrorData::internal_error(format!("request failed: {e}"), None))?;

        let status = response.status().as_u16();
        let final_url = response.url().to_string();

        let mut rows: Vec<HeaderRow> = response
            .headers()
            .iter()
            .map(|(name, value)| HeaderRow {
                name: name.as_str().to_string(),
                value: value.to_str().unwrap_or("<not valid UTF-8>").to_string(),
            })
            .collect();
        rows.sort_by(|a, b| a.name.cmp(&b.name));

        let fitted = fit_rows(rows, Budget::rows(MAX_HEADERS));

        Ok(Json(HttpHeaders {
            url: args.url,
            final_url,
            status,
            headers: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Net {}
