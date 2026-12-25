//! Finding the feeds of a site: `POST /v1/discover`, against a mock server.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::*;
use vuo_core::Error;
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const SITE: &str = "https://blog.example/";

async fn server_answering(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/discover"))
        .and(body_json(serde_json::json!({ "url": SITE })))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn every_feed_with_a_web_address_is_offered() {
    let server = server_answering(ResponseTemplate::new(200).set_body_json(serde_json::json!([
        { "title": "Articles", "url": "https://blog.example/feed.xml", "type": "rss" },
        { "title": "Script", "url": "javascript:alert(1)", "type": "rss" },
        { "type": "atom" },
        { "url": "http://blog.example/comments.atom", "new": { "field": 1 } }
    ])))
    .await;
    let found: Vec<(String, String)> = client_for(&server)
        .discover_feeds(SITE)
        .await
        .expect("feeds")
        .into_iter()
        .map(|feed| (feed.title, feed.url.as_str().to_owned()))
        .collect();
    assert_eq!(
        found,
        [
            (
                "Articles".to_owned(),
                "https://blog.example/feed.xml".to_owned()
            ),
            (
                String::new(),
                "http://blog.example/comments.atom".to_owned()
            ),
        ]
    );
}

#[tokio::test]
async fn a_site_without_feeds_is_no_error() {
    let server = server_answering(
        ResponseTemplate::new(404)
            .set_body_json(serde_json::json!({ "error_message": "Resource Not Found" })),
    )
    .await;
    let found = client_for(&server).discover_feeds(SITE).await;
    assert_eq!(found.expect("an answer"), []);
}

#[tokio::test]
async fn a_site_the_server_cannot_reach_is_an_error_with_its_reason() {
    let server = server_answering(
        ResponseTemplate::new(500)
            .set_body_json(serde_json::json!({ "error_message": "no such host" })),
    )
    .await;
    match client_for(&server).discover_feeds(SITE).await {
        Err(Error::Http {
            status, message, ..
        }) => {
            assert_eq!(status, 500);
            assert_eq!(message.as_deref(), Some("no such host"));
        }
        other => panic!("{other:?}"),
    }
}
