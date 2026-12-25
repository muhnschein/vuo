//! Icon fetching, and starvation hinted by §11's "thundering herd".
//!
//! Few icons per sync, not all: §11's answer to first-sync herd. Batching
//! brings own failure: batch ordered, so permanently undecodable icons at front
//! re-fetched every sync, feeds behind never get one. Without failure tracking:
//! 40 requests over five passes, zero icons stored, two good icons never
//! reached.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use base64::Engine as _;
use common::*;
use std::time::Duration;
use vuo_core::api::{MinifluxClient, Transport, TransportConfig};
use vuo_core::db::store;
use vuo_core::db::Database;
use vuo_core::redact::ApiToken;
use vuo_core::sync::{self, SyncOptions};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    v.extend_from_slice(&13u32.to_be_bytes());
    v.extend_from_slice(b"IHDR");
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0]);
    v
}

fn icon_body(id: i64, bytes: &[u8]) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "mime_type": "image/png",
        "data": format!(
            "image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    })
}

#[tokio::test]
async fn undecodable_icons_do_not_starve_the_feeds_behind_them() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(&server)
        .await;

    let feeds: Vec<serde_json::Value> = (1..=10)
        .map(|i| {
            let mut f = feed_json(i, &format!("Feed {i}"), 1);
            f["icon"] = serde_json::json!({ "feed_id": i, "icon_id": i });
            f
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(feeds))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(vec![], 0)))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/version"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "version": "2.2.0"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds/counters"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "reads": {}, "unreads": {}
        })))
        .mount(&server)
        .await;

    for i in 1..=8i64 {
        Mock::given(method("GET"))
            .and(path(format!("/v1/feeds/{i}/icon")))
            .respond_with(ResponseTemplate::new(200).set_body_json(icon_body(i, b"not an image")))
            .mount(&server)
            .await;
    }
    for i in 9..=10i64 {
        Mock::given(method("GET"))
            .and(path(format!("/v1/feeds/{i}/icon")))
            .respond_with(ResponseTemplate::new(200).set_body_json(icon_body(i, &png(32, 32))))
            .mount(&server)
            .await;
    }

    let client = client_for(&server);
    let mut db = memory_db();

    let eight_at_a_time = SyncOptions {
        icons_per_pass: 8,
        ..SyncOptions::default()
    };
    for _ in 0..store::ICON_ATTEMPTS + 2 {
        sync::sync(&mut db, &client, eight_at_a_time).await.unwrap();
    }

    let stored: i64 = db
        .conn()
        .query_row("SELECT COUNT(*) FROM icons", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        stored, 2,
        "the two decodable icons must eventually be fetched; broken ones must not \
         monopolise the batch forever"
    );

    let attempts: i64 = db
        .conn()
        .query_row("SELECT MAX(icon_failures) FROM feeds", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        attempts,
        store::ICON_ATTEMPTS,
        "failures should be recorded so the retry stops, rather than counting up forever"
    );

    let requests = server.received_requests().await.expect("recorded requests");
    let icon_requests: Vec<&str> = requests
        .iter()
        .map(|r| r.url.path())
        .filter(|p| p.starts_with("/v1/feeds/") && p.ends_with("/icon"))
        .collect();

    for feed in [9i64, 10] {
        let asked = icon_requests
            .iter()
            .filter(|p| **p == format!("/v1/feeds/{feed}/icon"))
            .count();
        assert_eq!(
            asked, 1,
            "feed {feed}'s icon decoded on the first try, so it must never be \
             re-fetched; it was requested {asked} times"
        );
    }

    assert!(
        icon_requests.len() <= 8 * usize::try_from(store::ICON_ATTEMPTS).unwrap() + 2,
        "icon fetching is unbounded: {} requests",
        icon_requests.len()
    );
}

async fn icon_server(icon_id: i64, answer: ResponseTemplate) -> MockServer {
    let server = server_with_feeds(&[(1, icon_id)]).await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds/1/icon"))
        .respond_with(answer)
        .mount(&server)
        .await;
    server
}

async fn server_with_icons_for(feeds: i64) -> MockServer {
    let ids: Vec<_> = (1..=feeds).map(|id| (id, id)).collect();
    server_with_feeds(&ids).await
}

async fn icon_requests(server: &MockServer) -> usize {
    let requests = server.received_requests().await.expect("recorded requests");
    requests
        .iter()
        .filter(|r| r.url.path().ends_with("/icon"))
        .count()
}

async fn server_with_feeds(feeds_and_icons: &[(i64, i64)]) -> MockServer {
    let server = MockServer::start().await;
    mount_version(&server, "2.2.0").await;
    let feeds: Vec<_> = feeds_and_icons
        .iter()
        .map(|(id, icon_id)| {
            let mut feed = feed_json(*id, "Feed", 1);
            feed["icon"] = serde_json::json!({ "feed_id": id, "icon_id": icon_id });
            feed
        })
        .collect();
    for (at, body) in [
        (
            "/v1/categories",
            serde_json::json!([category_json(1, "News")]),
        ),
        ("/v1/feeds", serde_json::json!(feeds)),
        ("/v1/entries", entries_response(vec![], 0)),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    server
}

async fn sync_with(db: &mut Database, server: &MockServer) -> usize {
    sync::sync(db, &client_for(server), SyncOptions::default())
        .await
        .unwrap()
        .icons_fetched
}

fn good_icon(id: i64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(icon_body(id, &png(32, 32)))
}

#[tokio::test]
async fn a_server_in_trouble_for_many_syncs_does_not_cost_a_feed_its_icon() {
    for status in [500, 503, 429, 302] {
        let down = icon_server(7, ResponseTemplate::new(status)).await;
        let up = icon_server(7, good_icon(7)).await;
        let mut db = memory_db();
        for _ in 0..store::ICON_ATTEMPTS {
            assert_eq!(sync_with(&mut db, &down).await, 0);
        }

        assert_eq!(sync_with(&mut db, &up).await, 1, "HTTP {status}");
    }
}

fn client_with(server: &MockServer, config: &TransportConfig) -> MinifluxClient {
    let origin = server.uri().parse().unwrap();
    MinifluxClient::new(Transport::new(origin, ApiToken::new("test-token"), config).unwrap())
}

#[tokio::test]
async fn an_icon_that_is_missing_garbled_or_too_big_is_given_up() {
    let small_answers_only = TransportConfig {
        max_response_bytes: 4096,
        ..TransportConfig::default()
    };
    for (fault, answer) in [
        ("missing", ResponseTemplate::new(404)),
        (
            "garbled",
            ResponseTemplate::new(200).set_body_string("not JSON"),
        ),
        (
            "too big",
            ResponseTemplate::new(200).set_body_bytes(vec![b' '; 8192]),
        ),
    ] {
        let server = icon_server(7, answer).await;
        let client = client_with(&server, &small_answers_only);
        let mut db = memory_db();
        for _ in 0..store::ICON_ATTEMPTS + 2 {
            sync::sync(&mut db, &client, SyncOptions::default())
                .await
                .unwrap();
        }

        assert_eq!(
            i64::try_from(icon_requests(&server).await).unwrap(),
            store::ICON_ATTEMPTS,
            "{fault}"
        );
    }
}

#[tokio::test]
async fn a_feed_with_a_new_icon_is_asked_for_it_again() {
    let bad = ResponseTemplate::new(200).set_body_json(icon_body(7, b"not an image"));
    let old = icon_server(7, bad).await;
    let new = icon_server(8, good_icon(8)).await;
    let mut db = memory_db();
    for _ in 0..store::ICON_ATTEMPTS {
        sync_with(&mut db, &old).await;
    }

    assert_eq!(sync_with(&mut db, &new).await, 1);
}

#[tokio::test]
async fn thirty_two_feeds_get_their_icons_in_one_sync() {
    let server = server_with_icons_for(32).await;
    Mock::given(method("GET"))
        .and(path_regex("^/v1/feeds/[0-9]+/icon$"))
        .respond_with(|request: &Request| {
            let id = request.url.path().split('/').nth(3).unwrap();
            good_icon(id.parse().unwrap())
        })
        .mount(&server)
        .await;

    assert_eq!(sync_with(&mut memory_db(), &server).await, 32);
}

#[tokio::test]
async fn a_key_rejected_for_one_icon_is_not_tried_on_the_rest() {
    let server = server_with_icons_for(32).await;
    Mock::given(method("GET"))
        .and(path_regex("^/v1/feeds/[0-9]+/icon$"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;

    sync_with(&mut memory_db(), &server).await;

    assert_eq!(icon_requests(&server).await, 1);
}

#[tokio::test]
async fn icons_wait_for_the_next_sync_once_the_server_stops_answering() {
    let server = server_with_icons_for(32).await;
    Mock::given(method("GET"))
        .and(path_regex("^/v1/feeds/[0-9]+/icon$"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(600)))
        .mount(&server)
        .await;
    let config = TransportConfig {
        read_timeout: Duration::from_secs(2),
        ..TransportConfig::default()
    };
    let mut db = memory_db();

    sync::sync(
        &mut db,
        &client_with(&server, &config),
        SyncOptions::default(),
    )
    .await
    .expect("the articles arrived");

    assert_eq!(
        icon_requests(&server).await,
        1,
        "each further icon is one more timeout spent"
    );
    let failures: i64 = db
        .conn()
        .query_row("SELECT SUM(icon_failures) FROM feeds", [], |r| r.get(0))
        .unwrap();
    assert_eq!(failures, 0, "silence says nothing about the icon");
}
