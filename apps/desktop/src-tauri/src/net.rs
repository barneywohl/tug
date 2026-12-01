//! The journaled network layer. This is the ONLY place the app builds an HTTP
//! request, so the egress journal (`egress.rs`) is a real, complete record of
//! everything the app sent — the privacy receipt is generated, never written.
//!
//! Downloads follow signed redirects, with one same-origin fallback for a
//! blocked storage connection. The caller owns transfer progress and errors.

use crate::egress::{EgressKind, Journal};
use reqwest::{Client, ClientBuilder, RequestBuilder, Response};
use hyper_util::client::proxy::matcher::Matcher;
use std::cell::RefCell;
use std::error::Error as _;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const USER_AGENT: &str = concat!("HuggingBayDesktop/", env!("CARGO_PKG_VERSION"));
/// Applies to metadata only; model downloads remain streamed by their caller.
pub const MAX_METADATA_BYTES: usize = 8 * 1024 * 1024;
// The server admits up to 5,000 plan entries; their run instructions can
// exceed 8 MiB. Catalog, fingerprint and update responses keep the lower cap.
pub const MAX_PLAN_BYTES: usize = 32 * 1024 * 1024;

/// Shared by the catalog and model downloader.
/// Reqwest honors `HTTP_PROXY`, `HTTPS_PROXY`, and `NO_PROXY` for this client.
/// TLS uses WebPKI plus native roots (`SSL_CERT_FILE`, `SSL_CERT_DIR`, and the
/// OS store via `rustls-tls-native-roots`).
pub fn client_builder() -> ClientBuilder {
    Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
}

tokio::task_local! {
    // reqwest attaches the original URL to redirect connection failures. Keep
    // the actual destination per future, never shared across concurrent jobs.
    static REQUEST_URL: RefCell<Option<reqwest::Url>>;
    // The fallback is deliberately one request to the website, never a second
    // redirect to the host the network just refused.
    static ORIGIN_ONLY: bool;
}

fn origin_download_url(url: &str, base: &str) -> Option<reqwest::Url> {
    let mut url = reqwest::Url::parse(url).ok()?;
    let base = reqwest::Url::parse(base).ok()?;
    let path = url.path().strip_prefix("/api/downloads/")?;
    let (artifact, file) = path.split_once('/')?;
    if url.origin() != base.origin() || !url_allowed(url.as_str())
        || !url.username().is_empty() || url.password().is_some()
        || artifact.is_empty() || file.is_empty()
        || file.ends_with("/verified") || file.ends_with("/verify-status")
        || url.query_pairs().any(|(key, _)| key == "via") {
        return None;
    }
    url.query_pairs_mut().append_pair("via", "origin");
    url.set_fragment(None);
    Some(url)
}

/// The website's download route. Only its redirect hop can carry a token.
#[cfg_attr(feature = "headless-core", allow(dead_code))]
fn completion_route(url: &str) -> bool {
    reqwest::Url::parse(url).ok().is_some_and(|u| u.path().strip_prefix("/api/downloads/")
        .and_then(|p| p.split_once('/')).is_some_and(|(a, f)| !a.is_empty() && !f.is_empty()))
}

pub fn request_started(url: &reqwest::Url) {
    let _ = REQUEST_URL.try_with(|current| *current.borrow_mut() = Some(url.clone()));
}

pub async fn track_request<F: std::future::Future>(future: F) -> F::Output {
    REQUEST_URL.scope(RefCell::new(None), future).await
}

/// Classify the source chain, but never print it: nested errors can contain
/// signed URLs, proxy passwords or local certificate paths.
pub fn request_error(error: reqwest::Error, step: &str) -> NetError {
    let url = REQUEST_URL.try_with(|current| current.borrow().clone()).ok().flatten()
        .or_else(|| error.url().cloned());
    let host = url.as_ref().and_then(|url| url.host_str()).unwrap_or("unknown host");
    let route = url.as_ref().and_then(|url| url.as_str().parse().ok())
        .and_then(|uri| Matcher::from_system().intercept(&uri))
        .map(|proxy| format!("proxy {}:{}", proxy.uri().host().unwrap_or("unknown host"),
            proxy.uri().port_u16().unwrap_or(if proxy.uri().scheme_str() == Some("https") { 443 } else { 80 })))
        .unwrap_or_else(|| "direct".into());
    let mut causes = String::new();
    let mut source = error.source();
    while let Some(cause) = source {
        causes.push_str(&cause.to_string().to_lowercase());
        causes.push(' ');
        source = cause.source();
    }
    let reason = net_failure_reason(
        error.is_timeout(),
        error.is_redirect(),
        error.is_body(),
        error.is_decode(),
        error.is_connect(),
        &causes,
    );
    NetError::Unreachable(format!("{step} at {host} ({route}): {reason}"))
}

/// Classify a failed request from flags and the lowercased cause chain (unit-tested).
pub(crate) fn net_failure_reason(
    is_timeout: bool,
    is_redirect: bool,
    is_body: bool,
    is_decode: bool,
    is_connect: bool,
    causes: &str,
) -> &'static str {
    if is_timeout {
        "timeout"
    } else if is_redirect {
        "redirect refused or limit exceeded"
    } else if is_body || is_decode {
        "response body interrupted"
    } else if causes.contains("certificate") || causes.contains("unknownissuer") {
        "TLS certificate verification failed; check SSL_CERT_FILE or SSL_CERT_DIR"
    } else if causes.contains("tls") || causes.contains("ssl") {
        "TLS handshake failed"
    } else if causes.contains("407")
        || causes.contains("authentication required")
        || causes.contains("proxy authorization required")
    {
        "proxy authentication required"
    } else if causes.contains("tunnel") {
        "proxy CONNECT tunnel failed"
    } else if causes.contains("dns") || causes.contains("resolve") || causes.contains("name or service") {
        "DNS lookup failed"
    } else if causes.contains("refused") {
        "connection refused"
    } else if is_connect {
        "connection failed"
    } else {
        "request failed"
    }
}

/// The only URLs the app will fetch or hand to the browser: https anywhere,
/// or plain http to this Mac itself (the loopback fixture origin the review
/// and egress tests use). Everything else is refused.
pub fn url_allowed(url: &str) -> bool {
    match reqwest::Url::parse(url) {
        Ok(u) => match u.scheme() {
            "https" => u.host_str().is_some(),
            "http" => matches!(u.host_str(), Some("127.0.0.1") | Some("localhost") | Some("[::1]")),
            _ => false,
        },
        Err(_) => false,
    }
}

#[derive(Clone)]
pub struct Net {
    client: Arc<OnceLock<Result<Client, String>>>,
    journal: Journal,
    #[cfg(feature = "headless-core")]
    retry: std::sync::Arc<crate::retry::Budget>,
}

#[derive(Debug)]
pub enum NetError {
    /// DNS/connect/TLS failure — the plain "offline or host down" bucket.
    Unreachable(String),
    Timeout,
    /// The server answered with a non-success status.
    Status(u16),
    Other(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::Unreachable(s) => write!(f, "unreachable: {s}"),
            NetError::Timeout => write!(f, "timeout"),
            NetError::Status(c) => write!(f, "status {c}"),
            NetError::Other(s) => write!(f, "{s}"),
        }
    }
}

impl From<reqwest::Error> for NetError {
    fn from(e: reqwest::Error) -> Self {

        if let Some(s) = e.status() {
            NetError::Status(s.as_u16())
        } else {
            request_error(e, "HTTP request")
        }
    }
}

/// A setup estimate requests at most this many source bytes.
pub const MAX_DOWNLOAD_SAMPLE_BYTES:u64=8*1024*1024;

impl Net {
    pub fn new(journal: Journal) -> Self {
        let net = Self::uninitialized(journal);
        let _ = net.client();
        net
    }

    /// Prepare the same shared client without holding desktop window setup.
    /// If a worker cannot start, the first request initializes it instead.
    pub fn background(journal: Journal) -> Self {
        let net = Self::uninitialized(journal);
        let worker = net.clone();
        let _ = std::thread::Builder::new().name("hb-http-client".into()).spawn(move || { let _ = worker.client(); });
        net
    }

    fn uninitialized(journal: Journal) -> Self {
        Self { client: Arc::new(OnceLock::new()), journal,
            #[cfg(feature = "headless-core")]
            retry: std::sync::Arc::new(crate::retry::Budget::default()),
        }
    }

    fn client(&self) -> Result<&Client, NetError> {
        self.client.get_or_init(|| Self::build_client(self.journal.clone()))
            .as_ref().map_err(|e| NetError::Other(e.clone()))
    }

    fn build_client(journal: Journal) -> Result<Client, String> {

        // Redirects are journaled too: a download link that redirects to a
        // storage host must show THAT host in the privacy journal, not only the
        // first one. A redirect that drops https (to plain http on a real host)
        // is refused.
        let j = journal;
        let policy = reqwest::redirect::Policy::custom(move |attempt| {

            if ORIGIN_ONLY.try_with(|value| *value).unwrap_or(false) {
                return attempt.stop();
            }
            request_started(attempt.url());
            if attempt.previous().len() >= 10 {
                return attempt.error("too many redirects");
            }
            let prev_https = attempt.previous().last().map(|u| u.scheme() == "https").unwrap_or(false);
            let next = attempt.url();
            if prev_https && !url_allowed(next.as_str()) {
                return attempt.error("redirect away from https refused");
            }
            let prev_host = attempt.previous().last().and_then(|u| u.host_str().map(|h| h.to_string()));
            let next_host = next.host_str().unwrap_or("unknown host").to_string();
            if prev_host.as_deref() != Some(next_host.as_str()) {
                if j.append(&next_host, EgressKind::Download, "redirect").is_err() {
                    return attempt.error("could not record the network request");
                }
            }
            attempt.follow()
        });
        let client = client_builder()
            .redirect(policy)
            .build()
            .map_err(|_| "HTTP client setup failed; check proxy and CA configuration".to_string());

        client
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    fn host_of(url: &str) -> String {
        reqwest::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_string()))
            .unwrap_or_else(|| "unknown host".to_string())
    }

    /// Build a GET, journaling it first. `detail` is the plain-words slot for
    /// the receipt (a version, a file name) — never a secret, never a query string.
    pub fn get(&self, url: &str, kind: EgressKind, detail: &str) -> Result<RequestBuilder, NetError> {

        self.journal.append(&Self::host_of(url), kind, detail)
            .map_err(|_| NetError::Other("Could not record the network request. Check app storage and try again.".into()))?;
        Ok(self.client()?.get(url))
    }

    /// GET with a total request timeout, returning the response or a NetError.
    pub async fn get_json_text(&self, url: &str, kind: EgressKind, detail: &str, timeout: Duration) -> Result<String, NetError> {
        let mut resp = match self.get_stream(self.get(url, kind, detail)?.timeout(timeout), "metadata request/redirect").await {
            Ok(resp) => resp,
            Err(e) => {
                #[cfg(feature="headless-core")]
                return Err(NetError::Other(format!("Cannot reach {}: {e}. Try again or use --offline catalog for saved results.", Self::host_of(url))));
                #[cfg(not(feature="headless-core"))]
                return Err(e);
            }
        };
        let status = resp.status();
        if !status.is_success() {
            #[cfg(feature="headless-core")]
            return Err(NetError::Other(format!("Server {} returned HTTP {}. Try again or check the model ID with hbay catalog.", Self::host_of(url), status.as_u16())));
            #[cfg(not(feature="headless-core"))]
            return Err(NetError::Status(status.as_u16()));
        }
        let limit = if kind == EgressKind::ServeCheck { MAX_PLAN_BYTES } else { MAX_METADATA_BYTES };
        let too_large = || NetError::Other(format!("The metadata response exceeds {} MiB. Try again or choose a smaller catalog page.", limit / (1024 * 1024)));
        if resp.content_length().is_some_and(|n| n > limit as u64) {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        let final_url = resp.url().clone();
        while let Some(chunk) = resp.chunk().await.map_err(|e| request_error(e.with_url(final_url.clone()), "metadata body"))? {
            if chunk.len() > limit - bytes.len() {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        // reqwest's previous text() path also replaced malformed UTF-8 and
        // stripped the UTF-8 BOM; preserve that behavior for desktop callers.
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Streaming GET for downloads: the caller reads the body itself.
    pub async fn get_stream(&self, req: RequestBuilder, step: &str) -> Result<Response, NetError> {
        let client = self.client()?;
        let result = track_request(async {
            #[cfg(feature = "headless-core")]
            { crate::retry::send(client, req, &self.retry).await.map_err(|e| request_error(e, step)) }
            #[cfg(not(feature = "headless-core"))]
            {
                let request = req.build()?;
                request_started(request.url());
                client.execute(request).await.map_err(|e| request_error(e, step))
            }
        }).await;

        result
    }

    /// Follow the normal capability first. Only a transport failure after a
    /// cross-origin redirect permits one same-origin retry. HTTP denials,
    /// invalid redirects and arbitrary --url downloads never gain a bypass.
    pub async fn get_download(&self,url:&str,detail:&str,start:u64,etag:Option<&str>)->Result<Response,NetError>{
        self.get_download_range(url,detail,start,etag,None).await
    }

    /// An explicit bounded source probe, using exactly the ordinary redirect
    /// and one-origin transport recovery policy. Initial/resumed downloads
    /// keep their original Range behavior through the wrapper above.
    pub async fn get_download_sample(&self,url:&str,detail:&str,bytes:u64)->Result<Response,NetError>{
        if bytes==0||bytes>MAX_DOWNLOAD_SAMPLE_BYTES{return Err(NetError::Other("Invalid model speed sample size.".into()));}
        self.get_download_range(url,detail,0,None,Some(bytes)).await
    }

    async fn get_download_range(&self,url:&str,detail:&str,start:u64,etag:Option<&str>,sample_bytes:Option<u64>)->Result<Response,NetError>{
        let client = self.client()?;
        let request = |target: &str| -> Result<RequestBuilder, NetError> {
            let mut req = self.get(target, EgressKind::Download, detail)?;
            if let Some(bytes)=sample_bytes{
                req=req.header("Range",format!("bytes=0-{}",bytes-1));
            }else if start > 0 {
                req = req.header("Range", format!("bytes={start}-"));
                if let Some(etag) = etag { req = req.header("If-Range", etag); }
            }
            Ok(req)
        };
        track_request(async {
            let fallback = origin_download_url(url, &crate::catalog::base_url());
            let should_fallback = |error: &reqwest::Error| {
                !error.is_redirect() && (error.is_connect() || error.is_timeout())
                    && REQUEST_URL.with(|value| value.borrow().as_ref().zip(fallback.as_ref())
                        .is_some_and(|(last, origin)| last.scheme() == "https" && last.origin() != origin.origin()))
            };
            let req = request(url)?;
            #[cfg(feature = "headless-core")]
            let result = crate::retry::send_with_transport_retry(client, req, &self.retry, |error| !should_fallback(error)).await;
            #[cfg(not(feature = "headless-core"))]
            let result = {
                let req = req.build()?;
                request_started(req.url());
                if !completion_route(url) { client.execute(req).await } else {
                    // Stop at the website's redirect to read its completion token,
                    // then follow Location with the same checks and journal.
                    match ORIGIN_ONLY.scope(true, client.execute(req)).await {
                        Ok(first) if first.status().is_redirection() => {
                            let Some(next) = first.headers().get(reqwest::header::LOCATION).and_then(|v| v.to_str().ok())
                                .and_then(|location| first.url().join(location).ok()) else { return Ok(first) };

                            if first.url().scheme() == "https" && !url_allowed(next.as_str()) {
                                return Err(NetError::Other("download request/redirect: redirect away from https refused".into()));
                            }
                            drop(first);
                            let req = request(next.as_str())?.build()?;
                            request_started(req.url());
                            client.execute(req).await.map(|mut response| {
                                response
                            })
                        }
                        other => other,
                    }
                }
            };
            let error = match result { Ok(response) => return Ok(response), Err(error) => error };
            let destination = REQUEST_URL.with(|value| value.borrow().clone());
            let can_fallback = should_fallback(&error);
            let primary = request_error(error, "download request/redirect");
            if !can_fallback { return Err(primary); }
            let blocked_host = destination.as_ref().and_then(|url| url.host_str()).unwrap_or("storage host");
            let fallback = fallback.unwrap();
            let host = fallback.host_str().unwrap_or("huggingbay.xyz");
            let req = request(fallback.as_str())?.build()?;
            request_started(req.url());
            let result = ORIGIN_ONLY.scope(true, client.execute(req)).await;
            match result {
                Ok(response) if matches!(response.status().as_u16(), 200 | 206 | 416) => Ok(response),
                Ok(response) => Err(NetError::Other(format!(
                    "Could not reach {blocked_host}. The fallback at {host} returned HTTP {}. Check your proxy or allow {blocked_host}.",
                    response.status().as_u16()))),
                Err(error) => Err(NetError::Other(format!(
                    "Could not reach {blocked_host}. The fallback also failed: {}. Check your proxy and trusted certificates.",
                    request_error(error, "website download")))),
            }
        }).await
    }

    #[cfg(feature = "headless-core")]
    pub async fn retry_body(&self, attempt: usize) -> bool {
        self.retry.wait(None, attempt).await
    }

    /// A quick reachability probe of a host's origin — used by the F12 "check
    /// what's wrong" diagnosis and to tell "offline" from "the server dropped us".
    /// It is journaled like everything else.
    pub async fn origin_reachable(&self, url: &str) -> bool {
        self.origin_reachable_as(url, EgressKind::ServeCheck, "reachability").await
    }

    /// The same probe, journaled under the kind of the request it belongs to
    /// (an update check's "offline or server down?" probe is part of the
    /// update check, so it is journaled as one — never as a download check).
    /// POST JSON to an https endpoint. Journaled like every other outbound call.
    pub async fn post_json(
        &self,
        url: &str,
        kind: EgressKind,
        detail: &str,
        body: &serde_json::Value,
        timeout: Duration,
    ) -> Result<String, NetError> {
        self.post_json_headers(url, kind, detail, body, timeout, &[]).await
    }

    /// `post_json` plus fixed request headers (e.g. Tug's anonymous install token).
    pub async fn post_json_headers(
        &self,
        url: &str,
        kind: EgressKind,
        detail: &str,
        body: &serde_json::Value,
        timeout: Duration,
        headers: &[(&str, &str)],
    ) -> Result<String, NetError> {

        if !url_allowed(url) {
            return Err(NetError::Other("url not allowed".into()));
        }
        self.journal.append(&Self::host_of(url), kind, detail)
            .map_err(|_| NetError::Other("Could not record the network request. Check app storage and try again.".into()))?;
        let client = self.client()?;
        let bytes = serde_json::to_vec(body).map_err(|e| NetError::Other(e.to_string()))?;
        if bytes.len() > MAX_METADATA_BYTES {
            return Err(NetError::Other("request body too large".into()));
        }
        track_request(async {
            let mut builder = client.post(url).header(reqwest::header::CONTENT_TYPE, "application/json");
            for (k, v) in headers { builder = builder.header(*k, *v); }
            let request = builder
                .body(bytes)
                .timeout(timeout)
                .build()
                .map_err(NetError::from)?;
            request_started(request.url());
            let resp = client.execute(request).await.map_err(|e| request_error(e, "crash report POST"))?;
            let status = resp.status();
            let text = resp.text().await.map_err(NetError::from)?;
            if !status.is_success() {
                return Err(NetError::Status(status.as_u16()));
            }
            Ok(text)
        })
        .await
    }

    /// One bounded JSON (or bytes) call with fixed headers, journaled first. Returns the
    /// status and body so a caller can read a plain error the server sent with a 4xx.
    /// Used by the Labs always-on box bridge; `detail` never carries a token or query.


    pub async fn origin_reachable_as(&self, url: &str, kind: EgressKind, detail: &str) -> bool {
        let origin = match reqwest::Url::parse(url) {
            // Keep the port: an origin is scheme + host + port.
            Ok(u) => format!("{}/", u.origin().ascii_serialization()),
            Err(_) => return false,
        };
        let Ok(request) = self.get(&origin, kind, detail) else { return false };
        request
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_ok()
    }
}

#[cfg(test)]
mod failure_reason_tests {
    use super::net_failure_reason;

    #[test]
    fn proxy_and_tls_failures_are_named_without_leaking_urls() {
        assert_eq!(
            net_failure_reason(false, false, false, false, true, "proxy authorization required"),
            "proxy authentication required"
        );
        assert_eq!(
            net_failure_reason(false, false, false, false, true, "connect tunnel failed badly"),
            "proxy CONNECT tunnel failed"
        );
        assert_eq!(
            net_failure_reason(false, false, false, false, true, "certificate verify failed"),
            "TLS certificate verification failed; check SSL_CERT_FILE or SSL_CERT_DIR"
        );
        assert_eq!(net_failure_reason(true, false, false, false, false, ""), "timeout");
    }
}

#[cfg(test)]
mod url_tests {
    use super::url_allowed;

    #[test]
    fn only_https_or_loopback_http() {
        assert!(url_allowed("https://huggingbay.xyz/desktop"));
        assert!(url_allowed("https://huggingbay.xyz/api/v1/search?format=gguf"));
        assert!(url_allowed("https://huggingbay.xyz/api/v1/artifacts/a/download-plan"));
        assert!(url_allowed("https://huggingbay.xyz/api/safety?sha256=abcdef"));
        assert!(url_allowed("https://storage.googleapis.com/x/y.gguf"));
        assert!(url_allowed("http://127.0.0.1:18620/files/a.gguf"));
        assert!(url_allowed("http://localhost:1620/"));
        assert!(!url_allowed("http://huggingbay.xyz/"));
        assert!(!url_allowed("file:///etc/passwd"));
        assert!(!url_allowed("javascript:alert(1)"));
        assert!(!url_allowed("smb://host/share"));
        assert!(!url_allowed("not a url"));
        assert!(!url_allowed(""));
    }

    #[test]
    fn fallback_is_only_for_owned_download_routes() {
        use super::origin_download_url;
        let base = "https://huggingbay.xyz";
        assert_eq!(origin_download_url("https://huggingbay.xyz/api/downloads/a/f.gguf?license=accepted", base).unwrap().as_str(),
            "https://huggingbay.xyz/api/downloads/a/f.gguf?license=accepted&via=origin");
        for url in ["https://storage.googleapis.com/b/file.gguf", "https://other.test/api/downloads/a/f",
            "https://huggingbay.xyz:444/api/downloads/a/f", "https://huggingbay.xyz/api/downloads/a",
            "https://huggingbay.xyz/api/downloads/a/", "https://huggingbay.xyz/api/downloads//f",
            "https://huggingbay.xyz/api/downloads/a/f?via=origin", "https://huggingbay.xyz/api/downloads/a/f?via=other",
            "https://huggingbay.xyz/api/downloads/a/f/verified", "https://huggingbay.xyz/api/downloads/a/f/verify-status",
            "http://huggingbay.xyz/api/downloads/a/f", "https://user:password@huggingbay.xyz/api/downloads/a/f"] {
            assert!(origin_download_url(url, base).is_none(), "unexpected fallback for {url}");
        }
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[tokio::test]
    async fn journal_failure_prevents_outbound_requests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/metadata", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be opened as the journal file.
        for constructor in [Net::new, Net::background] {
            let net = constructor(Journal::new(dir.path().to_path_buf()));
            assert!(net.get_json_text(&url, EgressKind::Catalog, "", Duration::from_secs(1)).await.unwrap_err().to_string().contains("Could not record"));
            assert!(net.post_json(&url, EgressKind::CrashReport, "", &serde_json::json!({}), Duration::from_secs(1)).await.unwrap_err().to_string().contains("Could not record"));
        }
        assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }

    #[tokio::test]
    async fn background_client_keeps_redirects_and_journal_instance() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for redirect in [true, false] {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") { stream.read_exact(&mut byte).unwrap(); request.push(byte[0]); }
                if redirect {
                    write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else { stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").unwrap(); }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let first = Net::background(Journal::new(dir.path().join("first.jsonl")));
        let second = Net::background(Journal::new(dir.path().join("second.jsonl")));
        let text = first.clone().get_json_text(&format!("http://127.0.0.1:{port}/start"), EgressKind::Catalog, "", Duration::from_secs(5)).await.unwrap();
        assert_eq!(text, "ok");
        server.join().unwrap();
        let entries = first.journal().read_all();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].destination, "127.0.0.1");
        assert_eq!(entries[1].destination, "localhost");
        assert_eq!(entries[1].kind, EgressKind::Download);
        assert!(second.journal().read_all().is_empty());
    }

    async fn response(kind: EgressKind, header: String, body: Vec<u8>, hold_open: bool) -> (Result<String, NetError>, Duration) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/metadata", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream.write_all(header.as_bytes()).unwrap();
            let _ = stream.write_all(&body); // The capped reader may close early.
            if hold_open { std::thread::sleep(Duration::from_secs(1)); }
        });
        let tmp = tempfile::tempdir().unwrap();
        let net = Net::new(Journal::new(tmp.path().join("egress.jsonl")));
        let start = std::time::Instant::now();
        let result = net.get_json_text(&url, kind, "", Duration::from_secs(3)).await;
        let elapsed = start.elapsed();
        server.join().unwrap();
        (result, elapsed)
    }

    #[tokio::test]
    async fn download_sample_is_bounded_without_changing_initial_or_resume_range(){
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();let url=format!("http://{}/file",listener.local_addr().unwrap());
        let server=std::thread::spawn(move||{let mut requests=Vec::new();for attempt in 0..3{let(mut socket,_)=listener.accept().unwrap();socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();let mut request=Vec::new();let mut byte=[0u8];while !request.ends_with(b"\r\n\r\n"){socket.read_exact(&mut byte).unwrap();request.push(byte[0]);assert!(request.len()<=8192);}requests.push(String::from_utf8(request).unwrap().to_ascii_lowercase());let(status,extra,body)=match attempt{0=>("206 Partial Content","Content-Range: bytes 0-3/8\r\n","abcd"),1=>("200 OK","","abcdefgh"),_=>("206 Partial Content","Content-Range: bytes 3-7/8\r\n","defgh")};socket.write_all(format!("HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).unwrap();}requests});
        let dir=tempfile::tempdir().unwrap();let net=Net::new(Journal::new(dir.path().join("egress.jsonl")));
        assert_eq!(net.get_download_sample(&url,"sample",4).await.unwrap().bytes().await.unwrap().as_ref(),b"abcd");
        assert_eq!(net.get_download(&url,"initial",0,None).await.unwrap().bytes().await.unwrap().as_ref(),b"abcdefgh");
        assert_eq!(net.get_download(&url,"resume",3,Some("\"v1\"")).await.unwrap().bytes().await.unwrap().as_ref(),b"defgh");
        let requests=server.join().unwrap();assert!(requests[0].contains("\r\nrange: bytes=0-3\r\n"));assert!(!requests[0].contains("if-range:"));assert!(!requests[1].contains("\r\nrange:"));assert!(requests[2].contains("\r\nrange: bytes=3-\r\n"));assert!(requests[2].contains("\r\nif-range: \"v1\"\r\n"));
        assert!(net.get_download_sample(&url,"invalid",0).await.is_err());assert_eq!(net.journal().read_all().len(),3);
    }

    #[tokio::test]
    async fn oversized_declared_length_is_rejected_before_reading_body() {
        for (kind, limit) in [(EgressKind::Catalog, MAX_METADATA_BYTES), (EgressKind::ServeCheck, MAX_PLAN_BYTES)] {
            let (result, elapsed) = response(kind, format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", limit + 1), vec![], true).await;
            assert!(result.unwrap_err().to_string().contains(&format!("exceeds {} MiB", limit / (1024 * 1024))));
            assert!(elapsed < Duration::from_millis(800), "reader waited for the missing body");
        }
    }

    #[tokio::test]
    async fn chunked_metadata_is_capped_while_reading() {
        for (kind, limit) in [(EgressKind::Catalog, MAX_METADATA_BYTES), (EgressKind::ServeCheck, MAX_PLAN_BYTES)] {
            let mut body = format!("{:x}\r\n", limit + 1).into_bytes();
            body.extend(vec![b' '; limit + 1]);
            body.extend_from_slice(b"\r\n0\r\n\r\n");
            let (result, _) = response(kind, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".into(), body, false).await;
            assert!(result.unwrap_err().to_string().contains(&format!("exceeds {} MiB", limit / (1024 * 1024))));
        }
    }

    #[tokio::test]
    async fn metadata_at_the_limit_and_text_decoding_still_work() {
        for (kind, limit) in [(EgressKind::Catalog, MAX_METADATA_BYTES), (EgressKind::ServeCheck, MAX_PLAN_BYTES)] {
            let body = vec![b' '; limit];
            let (result, _) = response(kind, format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()), body, false).await;
            assert_eq!(result.unwrap().len(), limit);
        }
        let (result, _) = response(EgressKind::Catalog, "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n".into(), vec![0xef, 0xbb, 0xbf, b'{', 0xff, b'}'], false).await;
        assert_eq!(result.unwrap(), "{\u{fffd}}");
    }
}
