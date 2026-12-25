//! §9.1 transport hardening against raw TCP servers.
//!
//! `wiremock` well-behaved: wrong tool; cases that matter come from *hostile or
//! broken* server. Each test hand-writes wire bytes.
//!
//! Protects:
//!
//! - `Content-Length` lying either direction: header foreign, can't be only
//!   bound; declared length past cap refused before body read;
//! - rendered error after real transport failure: URL and query not in message;
//! - chunked response with no length (how unbounded body really arrives);
//! - gzip bomb: cap applies to DECOMPRESSED size;
//! - redirect loop, and protocol-relative `//host` Location (likeliest to slip
//!   past string-comparison origin check);
//! - same-origin relative redirect: token IS still sent where it should be
//!   (test only proving refusals passes on client refusing everything);
//! - absolute redirect to SECOND raw server: that server hears nothing. §9.1's
//!   headline rule.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    unreachable_pub,
    dead_code
)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::Duration;

use url::Url;
use vuo_core::api::{Transport, TransportConfig};
use vuo_core::error::TransportKind;
use vuo_core::redact::ApiToken;
use vuo_core::Error;

fn cfg() -> TransportConfig {
    TransportConfig {
        max_response_bytes: 4096,
        ..TransportConfig::default()
    }
}

fn one_shot(resp: &[u8]) -> Vec<u8> {
    const CLOSE: &[u8] = b"Connection: close\r\n";
    let after_status_line = resp
        .windows(2)
        .position(|w| w == b"\r\n")
        .expect("a canned response begins with a status line")
        + 2;
    let mut out = Vec::with_capacity(resp.len() + CLOSE.len());
    out.extend_from_slice(&resp[..after_status_line]);
    out.extend_from_slice(CLOSE);
    out.extend_from_slice(&resp[after_status_line..]);
    out
}

fn raw_server(
    responses: Vec<Vec<u8>>,
) -> (String, mpsc::Receiver<String>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    let h = std::thread::spawn(move || {
        for resp in responses {
            let Ok((mut sock, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 8192];
            let n = sock.read(&mut buf).unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = sock.write_all(&one_shot(&resp));
            let _ = sock.flush();
        }
    });
    (format!("http://{addr}"), rx, h)
}

fn other_origin() -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr.to_string())
}

fn assert_never_contacted(listener: &TcpListener) {
    match listener.accept() {
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
        Err(e) => panic!("could not inspect the other origin: {e}"),
        Ok((mut sock, _)) => {
            let mut head = [0u8; 4096];
            let _ = sock.set_read_timeout(Some(Duration::from_secs(1)));
            let n = sock.read(&mut head).unwrap_or(0);
            panic!(
                "the redirect was followed to another origin. It received:\n{}\n\
                 (a connection at all is a failure; one carrying the token is a key leak)",
                String::from_utf8_lossy(&head[..n])
            );
        }
    }
}

fn transport(origin: &str, config: &TransportConfig) -> Transport {
    Transport::new(
        Url::parse(origin).unwrap(),
        ApiToken::new("SECRET-TOKEN"),
        config,
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn relative_redirect_is_followed_with_token() {
    let r1 = b"HTTP/1.1 302 Found\r\nLocation: /v1/other\r\nContent-Length: 0\r\n\r\n".to_vec();
    let r2 = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec();
    let (base, rx, _h) = raw_server(vec![r1, r2]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let body = res.expect("a same-origin redirect must be followed").body;
    assert_eq!(
        body, b"ok",
        "the answer must come from the redirect's target"
    );
    let req1 = rx.try_recv().expect("the first request reached the server");
    let req2 = rx.try_recv().expect("the redirect was followed");
    assert!(req1.contains("GET /v1/me "), "{req1}");
    assert!(req2.contains("GET /v1/other "), "{req2}");
    assert!(
        req2.contains("SECRET-TOKEN"),
        "token should be re-attached same-origin"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_absolute_cross_origin_redirect_never_reaches_the_other_host() {
    let (attacker, attacker_addr) = other_origin();
    let redirect = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://{attacker_addr}/collect\r\nContent-Length: 0\r\n\r\n"
    );
    let (base, rx, _h) = raw_server(vec![redirect.into_bytes()]);

    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/entries")).unwrap(),
            None,
        )
        .await;

    let first = rx.recv().unwrap();
    assert!(
        first.contains("SECRET-TOKEN"),
        "the token belongs on the CONFIGURED origin; without this the test could \
         pass on a client that never authenticates at all"
    );

    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::RedirectRefused,
                ..
            })
        ),
        "a redirect off the configured origin must be refused: {res:?}"
    );

    assert_never_contacted(&attacker);
}

#[tokio::test(flavor = "multi_thread")]
async fn protocol_relative_redirect() {
    let (attacker, attacker_addr) = other_origin();
    let r1 = format!(
        "HTTP/1.1 302 Found\r\nLocation: //{attacker_addr}/steal\r\nContent-Length: 0\r\n\r\n"
    )
    .into_bytes();
    let (base, rx, _h) = raw_server(vec![r1]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::RedirectRefused,
                ..
            })
        ),
        "a protocol-relative redirect to another host must be refused: {res:?}"
    );
    assert_never_contacted(&attacker);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_304_is_reported_as_a_protocol_error_not_a_redirect() {
    let r1 = b"HTTP/1.1 304 Not Modified\r\n\r\n".to_vec();
    let (base, rx, _h) = raw_server(vec![r1]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    assert!(
        matches!(res, Err(Error::Http { status: 304, .. })),
        "a 304 must be reported as an HTTP status, not as a refused redirect: {res:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn redirect_loop_hop_cap() {
    let r = b"HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n".to_vec();
    let (base, rx, _h) = raw_server(vec![r; 32]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/loop")).unwrap(),
            None,
        )
        .await;
    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::RedirectRefused,
                ..
            })
        ),
        "the hop cap must be what refuses, not the network: {res:?}"
    );

    let expected = cfg().max_redirects + 1;
    for i in 0..expected {
        rx.recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|e| panic!("request {i} of {expected} never arrived: {e}"));
    }
    assert!(
        rx.try_recv().is_err(),
        "a request past the cap reached the server: the walk was not stopped"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn chunked_no_content_length_over_cap() {
    let mut r = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
    for _ in 0..8 {
        r.extend_from_slice(b"400\r\n");
        r.extend(std::iter::repeat_n(b'A', 1024));
        r.extend_from_slice(b"\r\n");
    }
    r.extend_from_slice(b"0\r\n\r\n");
    let (base, rx, _h) = raw_server(vec![r]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::BodyTooLarge,
                ..
            })
        ),
        "chunked body over cap must be refused for its size: {res:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn gzip_bomb() {
    let bomb = include_bytes!("fixtures/gzip_bomb.gz");
    let mut r = format!(
        "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
        bomb.len()
    )
    .into_bytes();
    r.extend_from_slice(bomb);
    let (base, rx, _h) = raw_server(vec![r]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::BodyTooLarge,
                ..
            })
        ),
        "8MB decompressed from 8KB must trip the 4096-byte cap: {res:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lying_content_length_small_body_big() {
    let mut r = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n".to_vec();
    r.extend(std::iter::repeat_n(b'B', 100_000));
    let (base, rx, _h) = raw_server(vec![r]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    let body = res.expect("a short body is not an error").body;
    assert_eq!(
        body.len(),
        10,
        "a lying Content-Length must not be exceeded"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn content_length_above_the_cap_is_refused_before_the_body() {
    let mut r = b"HTTP/1.1 200 OK\r\nContent-Length: 4294967296\r\n\r\n".to_vec();
    r.extend(std::iter::repeat_n(b'C', 64));
    let (base, rx, _h) = raw_server(vec![r]);
    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/me")).unwrap(),
            None,
        )
        .await;
    let _ = rx.recv().unwrap();
    assert!(
        matches!(
            res,
            Err(Error::Transport {
                kind: TransportKind::BodyTooLarge,
                ..
            })
        ),
        "a declared length of 4 GiB must be refused on the header: {res:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_request_renders_without_the_url_or_its_query() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let base = format!("http://{addr}");

    let t = transport(&base, &cfg());
    let res = t
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}/v1/entries?marker=CANARY-IN-THE-QUERY")).unwrap(),
            None,
        )
        .await;
    let err = res.expect_err("a closed port must fail");
    for rendering in [err.to_string(), format!("{err:?}")] {
        assert!(
            !rendering.contains("CANARY-IN-THE-QUERY"),
            "the query reached a rendered error: {rendering}"
        );
        assert!(
            !rendering.contains("SECRET-TOKEN"),
            "the token reached a rendered error: {rendering}"
        );
    }
}

async fn redirected(base_path: &str, location: &str) -> (Error, Vec<String>) {
    let response = format!("HTTP/1.1 301 X\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
    let (server, rx, _h) = raw_server(vec![response.into_bytes()]);
    let base = format!("{server}{base_path}");
    let error = transport(&base, &cfg())
        .send(
            reqwest::Method::GET,
            Url::parse(&format!("{base}v1/me?limit=1")).unwrap(),
            None,
        )
        .await
        .unwrap_err();
    (error, rx.try_iter().collect())
}

fn moved_to(error: &Error) -> Option<&str> {
    match error {
        Error::Transport {
            kind: TransportKind::Moved,
            detail,
            ..
        } => Some(detail),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_moved_is_named_by_the_address_to_enter() {
    for (base_path, location, address) in [
        (
            "/",
            "https://miniflux.example.com/v1/me?limit=1",
            "https://miniflux.example.com/",
        ),
        (
            "/reader/",
            "https://example.com:8443/miniflux/v1/me",
            "https://example.com:8443/miniflux/",
        ),
        (
            "/",
            "https://user:secret@miniflux.example.com/v1/me",
            "https://miniflux.example.com/",
        ),
        (
            "/reader/",
            "https://127.0.0.1/",
            "https://127.0.0.1/reader/",
        ),
    ] {
        let (error, requests) = redirected(base_path, location).await;
        assert_eq!(moved_to(&error), Some(address), "{location}: {error}");
        assert!(
            error.to_string().contains(address),
            "the reader is not told which address to use: {error}"
        );
        assert_eq!(requests.len(), 1, "the redirect was followed: {requests:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redirect_to_some_other_page_is_not_offered_as_the_new_address() {
    let (error, _) = redirected("/", "https://login.example.com/?next=/v1/me").await;
    assert!(
        matches!(
            error,
            Error::Transport {
                kind: TransportKind::RedirectRefused,
                ..
            }
        ),
        "a login page is not the server's new address: {error}"
    );
}
