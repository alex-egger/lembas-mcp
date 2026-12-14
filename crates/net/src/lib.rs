//! What a host publishes, in a few lines.
//!
//! This is the one crate in the workspace that leaves the machine, and its tools say so:
//! `open_world_hint` is true where every other lembas tool sets it false.
//!
//! Known gap, stated rather than hidden: a model can point these tools at any URL, so
//! this crate does not yet stop it reaching a loopback or private address. Until that
//! guard exists, treat it as a tool for hosts you would let a person curl.
//!
//! Leaving the machine is not the same as changing it: this crate forbids `unsafe`, and
//! `tests/read_only.rs` fails if a line appears that would spawn a process or write.

#![forbid(unsafe_code)]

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
/// Most bytes the rows of one answer may serialize to. A header value can be long, so a
/// row ceiling alone would not bound the answer.
const MAX_BYTES: usize = 2_000;

/// What one header row costs in bytes once serialized, which is what the byte ceiling
/// counts. A row that cannot be measured is treated as one that cannot fit.
fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
}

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

/// The arguments to `dns`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct DnsArgs {
    #[schemars(description = "The name to resolve.")]
    pub name: String,
    #[schemars(description = "Record type, such as A, AAAA, MX or TXT. Defaults to A.")]
    pub record_type: Option<String>,
}

/// One record.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DnsRecord {
    pub name: String,
    pub record_type: String,
    pub value: String,
    pub ttl_seconds: Option<u32>,
}

/// The answer to `dns`.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Dns {
    pub records: Vec<DnsRecord>,
    /// How many records were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `tls`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TlsArgs {
    #[schemars(description = "Host to connect to.")]
    pub host: String,
    #[schemars(description = "Port. Defaults to 443.")]
    pub port: Option<u16>,
}

/// The answer to `tls`: what a certificate says, never the certificate itself.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Tls {
    pub subject: Option<String>,
    pub issuer: Option<String>,
    /// When the certificate stops being valid, as the certificate states it.
    pub not_after: Option<String>,
    /// Days until that date, negative once it has passed.
    pub days_left: Option<i64>,
    /// The chain, leaf first.
    pub chain: Vec<String>,
    /// How many certificates were left out to keep the answer small.
    pub omitted: usize,
}

/// The arguments to `rdap`.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct RdapArgs {
    #[schemars(description = "A domain name or an IP address.")]
    pub query: String,
}

/// One dated event in a registration record.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct RdapEvent {
    /// What happened, such as `registration` or `last changed`.
    pub action: String,
    pub date: String,
}

/// The answer to `rdap`. Registration data is large; this is the part that is usually
/// the point.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Rdap {
    /// The handle the registry knows this object by.
    pub handle: Option<String>,
    pub status: Vec<String>,
    pub nameservers: Vec<String>,
    pub events: Vec<RdapEvent>,
    /// How many entries were left out to keep the answer small.
    pub omitted: usize,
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

        let fitted = fit_rows(rows, Budget::new(MAX_BYTES, MAX_HEADERS), json_len);

        Ok(Json(HttpHeaders {
            url: args.url,
            final_url,
            status,
            headers: fitted.kept,
            omitted: fitted.dropped,
        }))
    }
}

/// Planned tools. The argument and answer types are settled, but none of these is
/// registered: a host must never be offered a tool that cannot answer.
impl Net {
    /// What a name resolves to.
    ///
    /// Not implemented yet. The open question is whether this crate resolves the name
    /// itself or asks the system resolver, which decides whether the answer can be tested
    /// without a network.
    pub async fn dns(&self, Parameters(args): Parameters<DnsArgs>) -> Result<Json<Dns>, ErrorData> {
        let _ = args;
        Err(not_implemented("dns"))
    }

    /// What a host's certificate says: subject, issuer, when it expires, how long is
    /// left, and the chain.
    ///
    /// Not implemented yet.
    pub async fn tls(&self, Parameters(args): Parameters<TlsArgs>) -> Result<Json<Tls>, ErrorData> {
        let _ = args;
        Err(not_implemented("tls"))
    }

    /// Registration data for a domain or an address, trimmed to the part that is usually
    /// the point.
    ///
    /// Not implemented yet.
    pub async fn rdap(
        &self,
        Parameters(args): Parameters<RdapArgs>,
    ) -> Result<Json<Rdap>, ErrorData> {
        let _ = args;
        Err(not_implemented("rdap"))
    }
}

/// The error a planned tool returns. Nothing can call one yet; the error is here so that
/// an implemented tool cannot quietly return an empty answer instead.
fn not_implemented(name: &str) -> ErrorData {
    ErrorData::internal_error(format!("{name} is planned but not implemented"), None)
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Net {}
