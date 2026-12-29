//! Hardened HTTP layer.
//!
//! Every §9.1 rule here, each commented with the attack it closes (not recoverable from code).
//!
//! # Redirects followed by hand
//!
//! §9.1: don't follow redirects with API token attached; clients stripping credentials cross-origin
//! usually special-case only `Authorization`.
//!
//! So does `reqwest`: strips `Authorization`, `Cookie`, `Proxy-Authorization` on origin change, not
//! `X-Auth-Token` (non-standard). Hostile or compromised instance answering `302` to attacker host
//! would get API key.
//!
//! So client uses [`redirect::Policy::none`](reqwest::redirect::Policy::none); [`Transport::send`]
//! resolves redirects, attaching token per hop after explicit origin check.
//!
//! # Per-host CA without per-host CA API
//!
//! §9.1: explicit, per-host, user-supplied CA; narrow, auditable, no global verification bypass.
//! `reqwest` can't scope a root to one host.
//!
//! Done structurally: extra CA on **API client only**, client built per account, redirect policy
//! keeps it on configured origin. Private CA trusted for exactly one host.
//!
//! Media: [`Transport::media_client`] carries neither token nor extra CA, but article images are
//! fetched by **Qt** (QML `Image`), not this crate. Rust decides *which URLs UI gets*: media policy
//! runs in transform, before URL reaches QML; that's where §9.3 lives. Client here = media Rust
//! fetches itself (none now) and tests.
//!
//! No way to disable verification: no setting, feature flag, env var.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use futures_util::StreamExt as _;
use url::Url;

use crate::error::{Error, Result, TransportKind};
use crate::redact::{ApiToken, SafeUrl};

const AUTH_HEADER: &str = "X-Auth-Token";

/// Limits and settings for a [`Transport`]; defaults suit a phone.
#[derive(Debug, Clone)]
pub struct TransportConfig {
    /// Maximum time to establish a connection to the server.
    pub connect_timeout: Duration,
    /// Max time between bytes. Server that accepts then dribbles must not wedge
    /// sync.
    pub read_timeout: Duration,
    /// Ceiling on whole `send`, INCLUDING every redirect hop.
    ///
    /// Shrinking deadline, not per-hop: per-hop × `max_redirects` lets slow
    /// redirector hold sync 4× longer.
    pub request_timeout: Duration,
    /// How long unused connection may be reused.
    ///
    /// Covers requests of one sync. Longer → next refresh goes out on
    /// connection that network change killed, waits whole read timeout.
    /// Time phone slept counts.
    pub pool_idle_timeout: Duration,
    /// Hard cap on any response body (§9.1: this is a phone).
    pub max_response_bytes: usize,
    /// Most redirect hops [`Transport::send`] follows before refusing.
    pub max_redirects: usize,
    /// PEM for user-supplied CA (self-hosted, private CA). Trusted only by API
    /// client (see module docs).
    pub extra_ca_pem: Option<Vec<u8>>,
    /// The `User-Agent` sent with every request.
    pub user_agent: String,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(30),
            request_timeout: Duration::from_secs(120),
            pool_idle_timeout: Duration::from_secs(10),
            max_response_bytes: 32 * 1024 * 1024,
            max_redirects: 3,
            extra_ca_pem: None,
            user_agent: concat!("Vuo/", env!("CARGO_PKG_VERSION")).to_owned(),
        }
    }
}

/// A response body already read, bounded, into memory.
#[derive(Debug)]
pub struct BoundedResponse {
    /// HTTP status, any non-redirect.
    pub status: u16,
    /// The whole body, no longer than the configured cap.
    pub body: Vec<u8>,
    /// `Date` header, parsed. Sync cursor anchors to server clock: phone clock
    /// untrusted, comparison happens server-side.
    pub server_date: Option<time::UtcDateTime>,
}

/// An HTTP transport bound to one Miniflux origin.
#[derive(Debug, Clone)]
pub struct Transport {
    api: Arc<Mutex<ApiClient>>,
    media: reqwest::Client,
    origin: Url,
    token: ApiToken,
    config: TransportConfig,
}

#[derive(Debug)]
struct ApiClient {
    client: reqwest::Client,
    last_used: Option<LastUsed>,
}

#[derive(Debug, Clone, Copy)]
struct LastUsed {
    awake_clock: Instant,
    wall_clock: SystemTime,
}

impl LastUsed {
    fn now() -> Self {
        Self {
            awake_clock: Instant::now(),
            wall_clock: SystemTime::now(),
        }
    }

    fn outlived_only_by_sleep(self, limit: Duration, now: Self) -> bool {
        let awake = now.awake_clock.saturating_duration_since(self.awake_clock);
        let slept_too_long = now
            .wall_clock
            .duration_since(self.wall_clock)
            .map_or(true, |passed| passed > limit);
        awake <= limit && slept_too_long
    }
}

fn client_builder(config: &TransportConfig) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(config.user_agent.clone())
        .connect_timeout(config.connect_timeout)
        .read_timeout(config.read_timeout)
        .timeout(config.request_timeout)
        .pool_idle_timeout(config.pool_idle_timeout)
        .redirect(reqwest::redirect::Policy::none())
}

fn build_api_client(config: &TransportConfig) -> Result<reqwest::Client> {
    let mut builder = client_builder(config);
    if let Some(pem) = &config.extra_ca_pem {
        let certs = reqwest::Certificate::from_pem_bundle(pem).map_err(|e| {
            Error::CustomCa(format!("the supplied CA certificate is not valid PEM: {e}"))
        })?;
        if certs.is_empty() {
            return Err(Error::CustomCa(
                "the supplied CA file contains no certificates".to_owned(),
            ));
        }
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder
        .build()
        .map_err(|e| Error::Config(format!("could not build the HTTP client: {e}")))
}

impl Transport {
    /// Build transport for one account.
    ///
    /// No cookie jar: `reqwest` cookies need `cookies` feature, not enabled.
    /// Absent by construction, so no later edit here can undo it. Vuo
    /// authenticates by header; cookie could only be server-set state replayed
    /// where unintended.
    ///
    /// # Errors
    ///
    /// - [`Error::Address`] when `origin` not `http`/`https` or has no host.
    /// - [`Error::CustomCa`] when `extra_ca_pem` invalid PEM or holds no
    ///   certificates.
    /// - [`Error::Config`] when either HTTP client can't be built.
    pub fn new(origin: Url, token: ApiToken, config: &TransportConfig) -> Result<Self> {
        if !matches!(origin.scheme(), "http" | "https") {
            return Err(Error::Address(format!(
                "server URL must be http or https, got {:?}",
                origin.scheme()
            )));
        }
        if origin.cannot_be_a_base() || origin.host_str().is_none() {
            return Err(Error::Address("server URL has no host".to_owned()));
        }

        let api = build_api_client(config)?;

        let media = client_builder(config)
            .build()
            .map_err(|e| Error::Config(format!("could not build the media HTTP client: {e}")))?;

        Ok(Self {
            api: Arc::new(Mutex::new(ApiClient {
                client: api,
                last_used: None,
            })),
            media,
            origin,
            token,
            config: config.clone(),
        })
    }

    fn api_client(&self) -> Result<reqwest::Client> {
        let mut api = self.api.lock().unwrap_or_else(PoisonError::into_inner);
        let limit = self.config.pool_idle_timeout;
        if api
            .last_used
            .is_some_and(|used| used.outlived_only_by_sleep(limit, LastUsed::now()))
        {
            api.client = build_api_client(&self.config)?;
        }
        Ok(api.client.clone())
    }

    fn mark_used(&self) {
        self.api
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last_used = Some(LastUsed::now());
    }

    /// Configured server origin; only one token goes to.
    #[must_use]
    pub fn origin(&self) -> &Url {
        &self.origin
    }

    /// Client for media: no token, no cookies, no private CA.
    ///
    /// Not used by article view (Qt fetches images). See module docs on where
    /// §9.3 lives.
    #[must_use]
    pub fn media_client(&self) -> &reqwest::Client {
        &self.media
    }

    fn is_configured_origin(&self, url: &Url) -> bool {
        url.scheme() == self.origin.scheme()
            && url.host_str() == self.origin.host_str()
            && url.port_or_known_default() == self.origin.port_or_known_default()
    }

    fn new_address(&self, requested: &Url, target: &Url) -> Option<SafeUrl> {
        if self.is_configured_origin(target) {
            return None;
        }
        let base = self.origin.path().trim_end_matches('/');
        let endpoint = requested.path().strip_prefix(base)?;
        let mut address = target.clone();
        if let Some(moved_base) = target.path().strip_suffix(endpoint) {
            address.set_path(&format!("{moved_base}/"));
        } else if self.origin.scheme() == "http"
            && target.scheme() == "https"
            && target.host_str() == self.origin.host_str()
        {
            address.set_path(self.origin.path());
        } else {
            return None;
        }
        Some(SafeUrl::from(address))
    }

    /// Request, following redirects under explicit policy.
    ///
    /// Any non-redirect status (4xx, 5xx too) returns `Ok` for caller; except
    /// 304-306.
    ///
    /// # Errors
    ///
    /// [`Error::Transport`] when server unreachable, TLS fails, timeout
    /// (deadline covers every hop), redirect refused (too many hops,
    /// missing/invalid `Location`, https downgrade, off configured origin;
    /// [`TransportKind::Moved`] when server moved to another address), or
    /// body over [`TransportConfig::max_response_bytes`] (declared or read).
    /// [`Error::Http`] for 304, 305, 306. [`Error::Config`] when HTTP client
    /// can't be rebuilt after sleep.
    pub async fn send(
        &self,
        method: reqwest::Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<BoundedResponse> {
        let api = self.api_client()?;
        let answer = self.send_with(&api, method, url, body).await;
        self.mark_used();
        answer
    }

    async fn send_with(
        &self,
        api: &reqwest::Client,
        method: reqwest::Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<BoundedResponse> {
        let requested = url.clone();
        let mut current = url;
        let mut hops = 0usize;
        let started = Instant::now();

        loop {
            let safe = SafeUrl::from(&current);

            let remaining = self.config.request_timeout.checked_sub(started.elapsed());
            let Some(remaining) = remaining.filter(|r| !r.is_zero()) else {
                return Err(Error::Transport {
                    endpoint: safe,
                    kind: TransportKind::Timeout,
                    detail: "the request deadline elapsed while following redirects".to_owned(),
                });
            };

            let mut req = api
                .request(method.clone(), current.clone())
                .timeout(remaining);
            if self.is_configured_origin(&current) {
                req = req.header(AUTH_HEADER, self.token.expose());
            }
            if let Some(bytes) = &body {
                req = req
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(bytes.clone());
            }

            let response = req.send().await.map_err(|e| classify(&e, &safe))?;
            let status = response.status();

            if matches!(status.as_u16(), 304..=306) {
                return Err(Error::Http {
                    status: status.as_u16(),
                    endpoint: safe,
                    message: Some("unexpected conditional or proxy response".to_owned()),
                });
            }

            if status.is_redirection() {
                if hops >= self.config.max_redirects {
                    return Err(Error::Transport {
                        endpoint: safe,
                        kind: TransportKind::RedirectRefused,
                        detail: format!("more than {} redirects", self.config.max_redirects),
                    });
                }
                current = self.redirect_target(&response, &requested, &current, &safe)?;
                hops = hops.saturating_add(1);
                continue;
            }

            let server_date = response
                .headers()
                .get(reqwest::header::DATE)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| {
                    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc2822)
                        .ok()
                })
                .and_then(time::OffsetDateTime::checked_to_utc);

            if let Some(len) = response.content_length() {
                if len > self.config.max_response_bytes as u64 {
                    return Err(Error::Transport {
                        endpoint: safe,
                        kind: TransportKind::BodyTooLarge,
                        detail: format!("declared {len} bytes"),
                    });
                }
            }

            let body = self.read_bounded(response, &safe).await?;
            return Ok(BoundedResponse {
                status: status.as_u16(),
                body,
                server_date,
            });
        }
    }

    fn redirect_target(
        &self,
        response: &reqwest::Response,
        requested: &Url,
        current: &Url,
        safe: &SafeUrl,
    ) -> Result<Url> {
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| Error::Transport {
                endpoint: safe.clone(),
                kind: TransportKind::RedirectRefused,
                detail: "redirect without a Location header".to_owned(),
            })?;

        let next = current.join(location).map_err(|e| Error::Transport {
            endpoint: safe.clone(),
            kind: TransportKind::RedirectRefused,
            detail: format!("redirect Location is not a valid URL: {e}"),
        })?;

        if current.scheme() == "https" && next.scheme() != "https" {
            return Err(Error::Transport {
                endpoint: safe.clone(),
                kind: TransportKind::RedirectRefused,
                detail: "refused a redirect from https to plaintext".to_owned(),
            });
        }

        if let Some(address) = self.new_address(requested, &next) {
            return Err(Error::Transport {
                endpoint: safe.clone(),
                kind: TransportKind::Moved,
                detail: address.to_string(),
            });
        }

        if !self.is_configured_origin(&next) {
            return Err(Error::Transport {
                endpoint: safe.clone(),
                kind: TransportKind::RedirectRefused,
                detail: "refused a redirect away from the configured server".to_owned(),
            });
        }

        Ok(next)
    }

    async fn read_bounded(&self, response: reqwest::Response, safe: &SafeUrl) -> Result<Vec<u8>> {
        let mut out: Vec<u8> = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| classify(&e, safe))?;
            if out.len().saturating_add(chunk.len()) > self.config.max_response_bytes {
                return Err(Error::Transport {
                    endpoint: safe.clone(),
                    kind: TransportKind::BodyTooLarge,
                    detail: format!("exceeded {} bytes", self.config.max_response_bytes),
                });
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }
}

fn cause<'a>(
    e: &'a (dyn std::error::Error + 'static),
) -> Option<&'a (dyn std::error::Error + 'static)> {
    match e
        .downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::get_ref)
    {
        Some(wrapped) => Some(wrapped),
        None => e.source(),
    }
}

fn is_tls_failure(e: &reqwest::Error) -> bool {
    std::iter::successors(std::error::Error::source(e), |e| cause(*e))
        .filter_map(|e| e.downcast_ref::<std::io::Error>())
        .any(|e| e.kind() == std::io::ErrorKind::InvalidData)
}

fn classify(e: &reqwest::Error, endpoint: &SafeUrl) -> Error {
    let kind = if e.is_connect() {
        if is_tls_failure(e) {
            TransportKind::Tls
        } else {
            TransportKind::Connect
        }
    } else if e.is_timeout() {
        TransportKind::Timeout
    } else {
        TransportKind::Other
    };

    Error::Transport {
        endpoint: endpoint.clone(),
        kind,
        detail: match kind {
            TransportKind::Timeout => "the server did not respond in time",
            TransportKind::Tls => "no secure connection could be set up",
            TransportKind::Connect => "the server could not be reached",
            _ => "the request failed",
        }
        .to_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn transport(origin: &str) -> Transport {
        Transport::new(
            Url::parse(origin).unwrap(),
            ApiToken::new("secret-token"),
            &TransportConfig::default(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn an_unreachable_server_says_so_rather_than_just_timing_out() {
        let config = TransportConfig {
            connect_timeout: Duration::from_millis(250),
            request_timeout: Duration::from_secs(5),
            ..TransportConfig::default()
        };
        let t = Transport::new(
            Url::parse("http://203.0.113.1:8083/").unwrap(),
            ApiToken::new("t"),
            &config,
        )
        .unwrap();

        let err = t
            .send(
                reqwest::Method::GET,
                Url::parse("http://203.0.113.1:8083/v1/me").unwrap(),
                None,
            )
            .await
            .expect_err("nothing answers there");
        match err {
            Error::Transport { kind, .. } => assert_eq!(
                kind,
                TransportKind::Connect,
                "an unreachable address is a reachability failure, not a stalled server"
            ),
            other => panic!("expected a transport error, got {other:?}"),
        }
    }

    const SLEEP: Duration = Duration::from_secs(8 * 3600);

    fn sleep_phone(t: &Transport) {
        let mut api = t.api.lock().unwrap();
        api.last_used.as_mut().unwrap().wall_clock -= SLEEP;
    }

    fn server_answering(per_connection: usize) -> (Transport, Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let accepted = Arc::clone(&connections);
        std::thread::spawn(move || {
            for mut socket in listener.incoming().flatten() {
                accepted.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || -> std::io::Result<()> {
                    let mut request = [0; 4096];
                    let mut answered = 0;
                    while matches!(socket.read(&mut request), Ok(read) if read > 0) {
                        if answered < per_connection {
                            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")?;
                        }
                        answered += 1;
                    }
                    Ok(())
                });
            }
        });
        let config = TransportConfig {
            pool_idle_timeout: SLEEP / 2,
            read_timeout: Duration::from_secs(5),
            ..TransportConfig::default()
        };
        let transport = Transport::new(url.clone(), ApiToken::new("t"), &config).unwrap();
        (transport, url, connections)
    }

    async fn get(t: &Transport, url: &Url) -> Result<BoundedResponse> {
        let answer = t.send(reqwest::Method::GET, url.clone(), None).await;
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        answer
    }

    #[tokio::test]
    async fn the_first_request_after_sleep_does_not_wait_on_a_dead_connection() {
        let (t, url, _) = server_answering(1);
        get(&t, &url).await.expect("a fresh connection answers");
        sleep_phone(&t);
        get(&t, &url).await.expect("answered on a new connection");
    }

    #[tokio::test]
    async fn requests_share_a_connection_until_the_phone_sleeps() {
        let (t, url, connections) = server_answering(usize::MAX);
        let mut seen = Vec::new();
        for asleep_before in [false, false, true, false] {
            if asleep_before {
                sleep_phone(&t);
            }
            get(&t, &url).await.expect("the server answers");
            seen.push(connections.load(Ordering::SeqCst));
        }
        assert_eq!(seen, [1, 1, 2, 2], "connections opened by each request");
    }

    #[test]
    fn only_sleep_past_the_limit_or_a_clock_set_back_drops_connections() {
        let limit = Duration::from_secs(10);
        let used = LastUsed::now();
        let after = |awake: u64, wall: u64| LastUsed {
            awake_clock: used.awake_clock + Duration::from_secs(awake),
            wall_clock: used.wall_clock + Duration::from_secs(wall),
        };
        assert!(!used.outlived_only_by_sleep(limit, after(3, 3)));
        assert!(!used.outlived_only_by_sleep(limit, after(3, 10)));
        assert!(used.outlived_only_by_sleep(limit, after(3, 11)));
        assert!(used.outlived_only_by_sleep(limit, after(10, 600)));
        assert!(!used.outlived_only_by_sleep(limit, after(11, 600)));
        let set_back = LastUsed {
            wall_clock: used.wall_clock - Duration::from_secs(3600),
            ..after(3, 0)
        };
        assert!(used.outlived_only_by_sleep(limit, set_back));
    }

    #[test]
    fn non_http_schemes_are_refused_at_construction() {
        for bad in ["ftp://host/", "file:///tmp/x"] {
            let t = Transport::new(
                Url::parse(bad).unwrap(),
                ApiToken::new("t"),
                &TransportConfig::default(),
            );
            assert!(t.is_err(), "{bad} should not be usable as a server URL");
        }
    }

    #[test]
    fn origin_comparison_is_scheme_host_and_port() {
        let t = transport("https://miniflux.example/");
        assert!(t.is_configured_origin(&Url::parse("https://miniflux.example/v1/me").unwrap()));
        assert!(t.is_configured_origin(&Url::parse("https://miniflux.example:443/v1").unwrap()));
        assert!(!t.is_configured_origin(&Url::parse("https://miniflux.example.evil/v1").unwrap()));
        assert!(!t.is_configured_origin(&Url::parse("http://miniflux.example/v1").unwrap()));
        assert!(!t.is_configured_origin(&Url::parse("https://miniflux.example:8443/v1").unwrap()));
    }

    #[test]
    fn a_malformed_ca_is_a_configuration_error_not_a_silent_fallback() {
        let config = TransportConfig {
            extra_ca_pem: Some(b"not a certificate".to_vec()),
            ..TransportConfig::default()
        };
        let t = Transport::new(
            Url::parse("https://host.example/").unwrap(),
            ApiToken::new("t"),
            &config,
        );
        assert!(
            t.is_err(),
            "a bad CA must fail loudly, never fall back to no CA"
        );
    }

    #[test]
    fn the_token_is_withheld_from_any_origin_but_the_configured_one() {
        let t = Transport::new(
            Url::parse("https://miniflux.example:8080/").unwrap(),
            ApiToken::new("t"),
            &TransportConfig::default(),
        )
        .unwrap();

        assert!(t.is_configured_origin(
            &Url::parse("https://miniflux.example:8080/v1/entries?x=1").unwrap()
        ));

        for foreign in [
            "https://miniflux.example:8443/v1/entries",
            "https://miniflux.example/v1/entries",
            "http://miniflux.example:8080/v1/entries",
            "https://evil.invalid:8080/v1/entries",
            "https://evil.miniflux.example:8080/v1/entries",
            "https://notminiflux.example:8080/v1/entries",
            "https://miniflux.example.evil.invalid:8080/v1/entries",
            "https://miniflux.example.co:8080/v1/entries",
        ] {
            assert!(
                !t.is_configured_origin(&Url::parse(foreign).unwrap()),
                "{foreign} is not the configured origin; the token must not be attached"
            );
        }
    }

    #[test]
    fn there_is_no_way_to_disable_verification() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&root, &mut files);
        assert!(
            files.len() > 5,
            "found too few sources to be scanning the crate"
        );

        let needles = [
            ["danger_accept", "_invalid_certs"].concat(),
            ["danger_accept", "_invalid_hostnames"].concat(),
            ["tls_built_in", "_root_certs"].concat(),
            ["use_preconfigured", "_tls"].concat(),
            ["dangerous", "()"].concat(),
            ["cookie", "_store"].concat(),
        ];

        for file in files {
            let source = std::fs::read_to_string(&file).unwrap_or_default();
            let source = source.split("#[cfg(test)]").next().unwrap_or("").to_owned();
            for needle in &needles {
                assert!(
                    !source.contains(needle.as_str()),
                    "TLS verification must not be defeatable: found {needle} in {}",
                    file.display()
                );
            }
        }
    }

    fn collect_rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
}
