//! `sync::sync()` (orchestrator) driven end to end.
//!
//! # Why
//!
//! Pieces covered elsewhere (`replay::flush`, `pull::entries` have own
//! binaries); composition covered here. Mutations this catches, invisible to
//! other binaries:
//!
//!   - dropping `store::set_sync_state(tx, &next)`, so the cursor never
//!     advances (every sync is a full re-pull, on a phone, forever) and
//!     `sync_generation` never increments -- which is what the deletion sweep
//!     keys off;
//!   - `if false && !options.skip_replay`, so the user's queued marks and stars
//!     never leave the device at all.
//!
//! Both silent: no error, no log, only "starring doesn't work" months later.
//! Asserts PERSISTED STATE and SEQUENCE of pass: only place either shows.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod common;

use common::*;
use std::future::Future;
use std::time::Duration;
use tokio::net::TcpListener;
use vuo_core::api::{MinifluxClient, Transport, TransportConfig};
use vuo_core::db::outbox::{self, DesiredValue};
use vuo_core::db::{store, Database};
use vuo_core::error::{Error, TransportKind};
use vuo_core::model::{EntryId, EntryStatus};
use vuo_core::redact::ApiToken;
use vuo_core::sync::{self, SyncOptions};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

async fn server_with_version(version: &str) -> MockServer {
    let server = MockServer::start().await;
    mount_version(&server, version).await;
    mount_pass_endpoints(&server).await;
    server
}

async fn mount_pass_endpoints(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": 1,
            "entry_ids": [1]
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![feed_json(1, "Feed", 1)]))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds/counters"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "reads": {}, "unreads": {}
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                .set_body_json(entries_response(vec![entry_json(1, 1, "unread", false)], 1)),
        )
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(204))
        .mount(server)
        .await;
}

async fn quiet_server() -> MockServer {
    server_with_version("2.2.0").await
}

async fn modern_server() -> MockServer {
    server_with_version("2.3.3").await
}

#[tokio::test]
async fn a_pass_persists_the_cursor_and_bumps_the_generation() {
    let server = quiet_server().await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");

    let before = store::sync_state(db.conn()).expect("state");
    assert_eq!(
        before.cursor_changed_after, None,
        "a fresh mirror has no cursor"
    );

    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("sync");
    assert_eq!(report.pull.upserted, 1);

    let after = store::sync_state(db.conn()).expect("state");
    assert_eq!(
        after.cursor_changed_after,
        Some(1_767_323_045 - sync::pull::CURSOR_SKEW_SECS),
        "the cursor the pass computed must be COMMITTED. Dropping the
         set_sync_state call means every sync re-pulls the whole window, on a
         phone, forever -- and nothing else in the suite noticed."
    );
    assert_eq!(
        after.sync_generation,
        before.sync_generation + 1,
        "the generation must advance; the deletion sweep keys off it"
    );
    assert_eq!(after.server_version.as_deref(), Some("2.2.0"));

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("second sync");
    let third = store::sync_state(db.conn()).expect("state");
    assert_eq!(third.sync_generation, before.sync_generation + 2);
}

#[tokio::test]
async fn a_pass_sends_the_users_queued_actions_before_pulling() {
    let server = modern_server().await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");

    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'Feed')", [])?;
        tx.execute(
            "INSERT INTO entries (id, feed_id, status, starred, title) \
             VALUES (1, 1, 'unread', 0, 'e')",
            [],
        )?;
        outbox::queue(tx, EntryId(1), DesiredValue::Status(EntryStatus::Read), 1)
    })
    .expect("queue");
    assert_eq!(outbox::len(db.conn()).expect("outbox"), 1);

    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("sync");

    assert_eq!(
        report.replay.confirmed, 1,
        "a pass must send the user's queued actions. `if false && !skip_replay`
         -- so marks and stars never leave the device -- left every other test
         binary green."
    );
    assert_eq!(
        outbox::len(db.conn()).expect("outbox"),
        0,
        "and clear them once the server confirmed"
    );

    let requests = server.received_requests().await.expect("requests");
    let put = requests
        .iter()
        .position(|r| r.method == wiremock::http::Method::PUT)
        .expect("the queued mark must have been sent");
    let entries_get = requests
        .iter()
        .position(|r| r.method == wiremock::http::Method::GET && r.url.path() == "/v1/entries")
        .expect("the pass must pull entries");
    assert!(
        put < entries_get,
        "the replay must go out BEFORE the pull, or the pull's snapshot \
         overwrites an intent that had not been sent yet"
    );
}

#[tokio::test]
async fn an_auth_failure_stops_the_pass_rather_than_pulling_anyway() {
    let server = MockServer::start().await;
    mount_version(&server, "2.3.3").await;
    Mock::given(method("PUT"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    mount_pass_endpoints(&server).await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'Feed')", [])?;
        tx.execute(
            "INSERT INTO entries (id, feed_id, status, starred, title) \
             VALUES (1, 1, 'unread', 0, 'e')",
            [],
        )?;
        outbox::queue(tx, EntryId(1), DesiredValue::Status(EntryStatus::Read), 1)
    })
    .expect("queue");

    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("a rejected key is a report, not an error");

    assert!(report.replay.auth_failed);
    assert_eq!(report.pull.upserted, 0, "the pass must not have pulled");
    assert_eq!(
        outbox::len(db.conn()).expect("outbox"),
        1,
        "and must not have dropped the user's action"
    );

    let state = store::sync_state(db.conn()).expect("state");
    assert_eq!(
        state.sync_generation, 0,
        "a stopped pass commits no generation"
    );
}

#[tokio::test]
async fn a_pass_prunes_only_when_a_retention_window_is_set() {
    fn seeded() -> Database {
        let mut db = Database::open_in_memory().expect("mirror");
        db.with_tx(|tx| {
            tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'Feed')", [])?;
            tx.execute(
                "INSERT INTO entries (id, feed_id, status, starred, published_at)
                 VALUES (98, 1, 'read', 0, 1767323045), (99, 1, 'read', 1, 1767323045)",
                [],
            )?;
            Ok(())
        })
        .expect("seed");
        db
    }

    let server = quiet_server().await;
    let client = client_for(&server);

    let mut db = seeded();
    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("sync");
    assert_eq!(report.entries_pruned, 0);
    assert_eq!(
        store::local_entry_ids(db.conn()).expect("ids").len(),
        3,
        "the two seeded articles and the one the pull brought"
    );

    let mut db = seeded();
    let options = SyncOptions {
        retention_secs: Some(30 * 24 * 60 * 60),
        ..SyncOptions::default()
    };
    let report = sync::sync(&mut db, &client, options).await.expect("sync");
    assert_eq!(
        report.entries_pruned, 1,
        "the read article goes and the favourite stays"
    );
    let mut left: Vec<i64> = store::local_entry_ids(db.conn())
        .expect("ids")
        .iter()
        .map(|id| id.get())
        .collect();
    left.sort_unstable();
    assert_eq!(
        left,
        vec![1, 99],
        "entry 1 is unread and entry 99 is a favourite; neither is retention's to take"
    );
}

#[tokio::test]
async fn a_recorded_server_version_is_not_asked_for_again_next_pass() {
    let server = quiet_server().await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("first sync");

    let state = store::sync_state(db.conn()).expect("state");
    assert_eq!(state.server_version.as_deref(), Some("2.2.0"));
    assert!(
        state.server_version_checked_at.is_some(),
        "the pass that asked must record WHEN it asked, or the next one cannot \
         tell a fresh answer from an ancient one"
    );

    let after_first = version_requests(&server).await;
    assert_eq!(after_first, 1, "the first pass has nothing cached to use");

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("second sync");
    assert_eq!(
        version_requests(&server).await,
        after_first,
        "the second pass must reuse the recorded version rather than asking again"
    );

    sync::sync(
        &mut db,
        &client,
        SyncOptions {
            server_version_ttl_secs: 0,
            ..SyncOptions::default()
        },
    )
    .await
    .expect("third sync");
    assert_eq!(
        version_requests(&server).await,
        after_first + 1,
        "an expired cache must be re-asked, or an upgraded server is never noticed"
    );
}

#[tokio::test]
async fn a_failed_version_check_keeps_the_recorded_version() {
    let server = modern_server().await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("first sync");
    let before = store::sync_state(db.conn()).expect("state");
    assert_eq!(before.server_version.as_deref(), Some("2.3.3"));

    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/v1/version"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    mount_pass_endpoints(&server).await;

    let report = sync::sync(
        &mut db,
        &client,
        SyncOptions {
            server_version_ttl_secs: 0,
            ..SyncOptions::default()
        },
    )
    .await
    .expect("a failed version check does not fail the pass");
    assert_eq!(report.server_version.as_deref(), Some("2.3.3"));

    let after = store::sync_state(db.conn()).expect("state");
    assert_eq!(after.server_version.as_deref(), Some("2.3.3"));
    assert_eq!(after.server_era, before.server_era);
    assert_eq!(
        after.server_version_checked_at, before.server_version_checked_at,
        "a check that failed must not count as a check, or the next pass \
         would not ask again"
    );
}

#[tokio::test]
async fn the_counters_request_is_skipped_when_a_reconcile_is_due_anyway() {
    let server = modern_server().await;
    let client = client_for(&server);
    let mut db = Database::open_in_memory().expect("mirror");

    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("sync");
    assert!(
        report.reconciled,
        "the first pass is due and must reconcile"
    );
    assert_eq!(
        counters_requests(&server).await,
        0,
        "a pass that is going to reconcile regardless has no use for the \
         counters, and asking anyway is a round trip spent on a question \
         whose answer is ignored"
    );

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("second sync");
    assert_eq!(
        counters_requests(&server).await,
        1,
        "a pass with no reconcile due must still ask: the counters are the \
         only sign of a server-side deletion"
    );
}

fn impatient_client(origin: &str, read_timeout: Duration) -> MinifluxClient {
    let config = TransportConfig {
        read_timeout,
        ..TransportConfig::default()
    };
    let transport = Transport::new(
        origin.parse().unwrap(),
        ApiToken::new("test-token"),
        &config,
    );
    MinifluxClient::new(transport.unwrap())
}

fn queue_a_read_and_a_star(db: &mut Database) {
    db.with_tx(|tx| {
        outbox::queue(tx, EntryId(1), DesiredValue::Status(EntryStatus::Read), 1)?;
        outbox::queue(tx, EntryId(2), DesiredValue::Starred(true), 1)
    })
    .expect("queue");
}

async fn connections_made_during<T>(
    listener: &TcpListener,
    hold_open: bool,
    work: impl Future<Output = T>,
) -> (usize, T) {
    tokio::pin!(work);
    let mut connections = 0;
    let mut held = Vec::new();
    loop {
        tokio::select! {
            biased;
            Ok((socket, _)) = listener.accept() => {
                connections += 1;
                if hold_open {
                    held.push(socket);
                }
            }
            done = &mut work => return (connections, done),
        }
    }
}

#[tokio::test]
async fn a_server_that_never_answers_is_asked_once_per_flush() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let client = impatient_client(&origin, Duration::from_millis(200));
    let mut db = memory_db();
    queue_a_read_and_a_star(&mut db);

    let flush = sync::replay::flush(&mut db, &client);
    let (connections, outcome) = connections_made_during(&listener, true, flush).await;

    let outcome = outcome.expect("flush");
    assert_eq!(
        connections, 1,
        "each further connection is one more timeout spent"
    );
    assert_eq!(outcome.unanswered, Some(TransportKind::Timeout));
    assert_eq!(outcome.deferred, 2, "the batch never sent counts too");
    assert_eq!(outbox::len(db.conn()).unwrap(), 2, "both marks stay queued");
}

#[tokio::test]
async fn a_pass_ends_when_the_flush_finds_no_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("https://{}/", listener.local_addr().unwrap());
    let client = impatient_client(&origin, Duration::from_secs(30));
    let mut db = memory_db();
    queue_a_read_and_a_star(&mut db);

    let pass = sync::sync(&mut db, &client, SyncOptions::default());
    let (connections, outcome) = connections_made_during(&listener, false, pass).await;

    let error = outcome.expect_err("nothing was reached, and the reader must hear of it");
    assert!(
        matches!(
            error,
            Error::Transport {
                kind: TransportKind::Connect | TransportKind::Tls,
                ..
            }
        ),
        "{error}"
    );
    assert_eq!(connections, 1, "the pull would only wait once more");
    assert_eq!(outbox::len(db.conn()).unwrap(), 2, "both marks stay queued");
}

#[tokio::test]
async fn a_write_that_times_out_does_not_cost_the_reader_the_pull() {
    let server = MockServer::start().await;
    mount_version(&server, "2.3.3").await;
    Mock::given(method("PUT"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(600)))
        .mount(&server)
        .await;
    mount_pass_endpoints(&server).await;
    let client = impatient_client(&server.uri(), Duration::from_secs(2));
    let mut db = memory_db();
    queue_a_read_and_a_star(&mut db);

    let report = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("the server answers reads");

    assert_eq!(report.pull.upserted, 1);
    assert_eq!(report.replay.unanswered, Some(TransportKind::Timeout));
}

async fn server_whose_id_listing_answers(status: u16) -> MockServer {
    let server = MockServer::start().await;
    mount_version(&server, "2.3.3").await;
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .respond_with(ResponseTemplate::new(status))
        .mount(&server)
        .await;
    mount_pass_endpoints(&server).await;
    server
}

#[tokio::test]
async fn a_failed_id_listing_does_not_cost_the_pull_its_cursor() {
    let server = server_whose_id_listing_answers(502).await;
    let mut db = memory_db();

    let report = sync::sync(&mut db, &client_for(&server), SyncOptions::default())
        .await
        .expect("every article arrived, so the pass counts");

    assert!(!report.reconciled);
    let state = store::sync_state(db.conn()).expect("state");
    assert_eq!(
        state.cursor_changed_after,
        Some(1_767_323_045 - sync::pull::CURSOR_SKEW_SECS),
        "every article arrived, yet the next pass downloads them all again"
    );
    assert_eq!(
        state.last_full_reconcile_at, None,
        "a reconcile that failed must stay due"
    );
}

#[tokio::test]
async fn a_key_rejected_during_the_id_listing_still_ends_the_pass() {
    let server = server_whose_id_listing_answers(401).await;
    let mut db = memory_db();

    let error = sync::sync(&mut db, &client_for(&server), SyncOptions::default())
        .await
        .expect_err("a rejected key must reach the user");

    assert!(error.is_auth_failure(), "{error}");
}

async fn counters_requests(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.url.path() == "/v1/feeds/counters")
        .count()
}

async fn version_requests(server: &MockServer) -> usize {
    server
        .received_requests()
        .await
        .expect("requests")
        .iter()
        .filter(|r| r.url.path() == "/v1/version")
        .count()
}

async fn account_server(
    feed_id: i64,
    site: &str,
    ids: std::ops::RangeInclusive<i64>,
) -> MockServer {
    let server = MockServer::start().await;
    mount_version(&server, "2.3.3").await;
    let mut feed = feed_json(feed_id, site, 1);
    feed["feed_url"] = format!("https://{site}.example/feed.xml").into();
    let entries: Vec<_> = ids
        .clone()
        .map(|id| entry_json(id, feed_id, "unread", false))
        .collect();
    let total = i64::try_from(entries.len()).unwrap();
    let answers = [
        (
            "/v1/categories",
            serde_json::json!([category_json(1, "News")]),
        ),
        ("/v1/feeds", serde_json::json!([feed])),
        (
            "/v1/entries/ids",
            serde_json::json!({ "total": total, "entry_ids": ids.collect::<Vec<_>>() }),
        ),
        (
            "/v1/feeds/counters",
            serde_json::json!({ "reads": {}, "unreads": {} }),
        ),
    ];
    for (at, body) in answers {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(move |request: &Request| {
            let incremental = request.url.query_pairs().any(|(k, _)| k == "changed_after");
            let page = if incremental { vec![] } else { entries.clone() };
            ResponseTemplate::new(200).set_body_json(entries_response(page, total))
        })
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    server
}

async fn sync_and_queue_a_mark(db: &mut Database, server: &MockServer) {
    sync::sync(db, &client_for(server), SyncOptions::default())
        .await
        .expect("sync with the old server");
    db.with_tx(|tx| {
        store::grant_media_consent(tx, "https://images.example", 1)?;
        outbox::queue(tx, EntryId(2), DesiredValue::Status(EntryStatus::Read), 1)
    })
    .expect("queue");
}

async fn writes(server: &MockServer) -> usize {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .filter(|r| r.method.as_str() == "PUT")
        .count()
}

fn held(db: &Database) -> usize {
    store::local_entry_ids(db.conn()).expect("ids").len()
}

#[tokio::test]
async fn a_mirror_filled_from_another_server_starts_over_on_this_one() {
    let old = account_server(1, "old", 1..=3).await;
    let new = account_server(1, "new", 1..=5).await;
    let mut db = memory_db();
    sync_and_queue_a_mark(&mut db, &old).await;

    sync::sync(&mut db, &client_for(&new), SyncOptions::default())
        .await
        .expect("sync with the new server");

    assert_eq!(writes(&new).await, 0, "marks meant for the old server");
    assert_eq!(outbox::len(db.conn()).expect("outbox"), 0);
    assert_eq!(held(&db), 5, "all of the new server's articles");
    assert_eq!(
        store::media_consent(db.conn()).expect("consent").len(),
        1,
        "the reader's consent is not the account's"
    );
}

#[tokio::test]
async fn nothing_of_the_old_account_is_left_once_the_new_ones_feeds_are_known() {
    let old = account_server(1, "old", 1..=3).await;
    let new = account_server(1, "new", 1..=5).await;
    let mut db = memory_db();
    sync_and_queue_a_mark(&mut db, &old).await;
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO icons (id, format, bytes) VALUES (1, 'png', x'00')",
            [],
        )?;
        tx.execute("INSERT INTO categories (id, title) VALUES (8, 'Old')", [])?;
        Ok(())
    })
    .expect("seed");

    sync::pull::taxonomy(&mut db, &client_for(&new), 2)
        .await
        .expect("feeds");

    let rows = |table: &str| {
        db.conn()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .expect("count")
    };
    assert_eq!(
        ["outbox", "entries", "icons", "feeds", "categories"].map(rows),
        [0, 0, 0, 1, 1],
        "only what the new server listed"
    );
}

#[tokio::test]
async fn the_same_account_at_a_new_address_keeps_its_queued_marks() {
    let home = account_server(1, "same", 1..=3).await;
    let public = account_server(1, "same", 1..=3).await;
    let mut db = memory_db();
    sync_and_queue_a_mark(&mut db, &home).await;

    let report = sync::sync(&mut db, &client_for(&public), SyncOptions::default())
        .await
        .expect("sync away");

    assert_eq!(report.replay.confirmed, 1);
    assert_eq!(held(&db), 3);
}

#[tokio::test]
async fn a_server_that_lists_no_feeds_costs_no_queued_mark() {
    let home = account_server(1, "same", 1..=3).await;
    let mut db = memory_db();
    sync_and_queue_a_mark(&mut db, &home).await;
    let blank = account_server(1, "same", 1..=3).await;
    for (verb, at, answer) in [
        (
            "GET",
            "/v1/feeds",
            ResponseTemplate::new(200).set_body_json(serde_json::json!([])),
        ),
        ("PUT", "/v1/entries", ResponseTemplate::new(503)),
    ] {
        Mock::given(method(verb))
            .and(path(at))
            .respond_with(answer)
            .with_priority(1)
            .mount(&blank)
            .await;
    }

    sync::sync(&mut db, &client_for(&blank), SyncOptions::default())
        .await
        .expect("sync");

    assert_eq!(outbox::len(db.conn()).expect("outbox"), 1);
}

#[tokio::test]
async fn an_account_without_feeds_does_not_hide_the_next_ones_older_articles() {
    let empty = MockServer::start().await;
    mount_version(&empty, "2.2.0").await;
    for at in ["/v1/categories", "/v1/feeds"] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .mount(&empty)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(vec![], 0)))
        .mount(&empty)
        .await;
    let new = account_server(1, "new", 1..=5).await;
    let mut db = memory_db();

    for server in [&empty, &new] {
        sync::sync(&mut db, &client_for(server), SyncOptions::default())
            .await
            .expect("sync");
    }

    assert_eq!(held(&db), 5);
}

const FIRST_ATTEMPT: i64 = 1_767_323_045;

async fn mount_pass_endpoints_but_entries(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![feed_json(1, "Feed", 1)]))
        .mount(server)
        .await;
}

fn page_after(request: &Request, total: i64) -> ResponseTemplate {
    let after = after_entry_id(request).unwrap_or(0);
    let page = (after + 1..=total)
        .take(250)
        .map(|id| entry_json(id, 1, "unread", false))
        .collect();
    ResponseTemplate::new(200).set_body_json(entries_response(page, total))
}

async fn asked_after(server: &MockServer) -> Vec<Option<i64>> {
    let requests = server.received_requests().await.expect("requests");
    requests
        .iter()
        .filter(|r| r.url.path() == "/v1/entries")
        .map(after_entry_id)
        .collect()
}

async fn corpus_server(total: i64, fail_once_after: Option<i64>) -> MockServer {
    let server = MockServer::start().await;
    mount_version(&server, "2.2.0").await;
    mount_pass_endpoints_but_entries(&server).await;
    let failed = std::sync::atomic::AtomicBool::new(false);
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(move |request: &Request| {
            let after = after_entry_id(request).unwrap_or(0);
            if fail_once_after == Some(after)
                && !failed.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                return ResponseTemplate::new(503);
            }
            page_after(request, total)
        })
        .mount(&server)
        .await;
    server
}

fn after_entry_id(request: &Request) -> Option<i64> {
    let (_, value) = request
        .url
        .query_pairs()
        .find(|(k, _)| k == "after_entry_id")?;
    value.parse().ok()
}

#[tokio::test]
async fn an_interrupted_first_sync_goes_on_where_it_stopped() {
    let server = corpus_server(700, Some(500)).await;
    let client = client_for(&server);
    let mut db = memory_db();

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect_err("page three fails once");
    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("the connection is back");

    assert_eq!(
        asked_after(&server).await,
        [None, Some(250), Some(500), Some(500)]
    );
}

#[tokio::test]
async fn a_change_made_between_two_attempts_is_asked_for_next() {
    let server = MockServer::start().await;
    mount_version(&server, "2.2.0").await;
    mount_pass_endpoints_but_entries(&server).await;
    let calls = std::sync::atomic::AtomicUsize::new(0);
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(move |request: &Request| {
            match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0 => {
                    page_after(request, 300).insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                }
                1 => ResponseTemplate::new(503),
                _ => {
                    page_after(request, 300).insert_header("Date", "Fri, 02 Jan 2026 09:00:00 GMT")
                }
            }
        })
        .mount(&server)
        .await;
    let client = client_for(&server);
    let mut db = memory_db();

    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect_err("page two fails once");
    sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("the connection is back");

    let state = store::sync_state(db.conn()).expect("state");
    assert_eq!(
        state.cursor_changed_after,
        Some(FIRST_ATTEMPT - sync::pull::CURSOR_SKEW_SECS),
        "articles stored by the first attempt can have changed before the second"
    );
}

#[tokio::test]
async fn a_finished_pull_leaves_nothing_to_go_on_from() {
    let server = corpus_server(700, None).await;
    let client = client_for(&server);
    let mut db = memory_db();

    for _ in 0..2 {
        sync::sync(&mut db, &client, SyncOptions::default())
            .await
            .expect("sync");
    }

    assert_eq!(
        asked_after(&server).await,
        [None, Some(250), Some(500), None, Some(250), Some(500)]
    );
    let state = store::sync_state(db.conn()).expect("state");
    assert_eq!(state.unfinished_pull, None);
}

#[tokio::test]
async fn a_pull_stopped_at_the_page_cap_goes_on_in_the_next_pass() {
    let server = corpus_server(700, None).await;
    let client = client_for(&server);
    let mut db = memory_db();

    let first = sync::pull::entries_with_page_cap(&mut db, &client, None, 1, 2)
        .await
        .expect("first");
    let second = sync::pull::entries_with_page_cap(&mut db, &client, None, 2, 2)
        .await
        .expect("second");

    assert_eq!(first.next_cursor, None);
    assert!(second.next_cursor.is_some());
    assert_eq!(asked_after(&server).await, [None, Some(250), Some(500)]);
}

#[tokio::test]
async fn a_pass_that_ends_with_its_pull_unfinished_keeps_the_place() {
    let server = MockServer::start().await;
    mount_version(&server, "2.2.0").await;
    mount_pass_endpoints_but_entries(&server).await;
    let calls = std::sync::atomic::AtomicUsize::new(0);
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(move |request: &Request| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                let page = (1..=250)
                    .map(|id| entry_json(id, 1, "unread", false))
                    .collect();
                return ResponseTemplate::new(200).set_body_json(entries_response(page, 300));
            }
            page_after(request, 300)
        })
        .mount(&server)
        .await;
    let client = client_for(&server);
    let mut db = memory_db();

    let first = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("a repeated page ends the pull, not the pass");
    let second = sync::sync(&mut db, &client, SyncOptions::default())
        .await
        .expect("second");

    assert_eq!(first.pull.next_cursor, None);
    assert!(second.pull.next_cursor.is_some());
    assert_eq!(asked_after(&server).await, [None, Some(250), Some(250)]);
}

#[tokio::test]
async fn an_account_left_during_its_first_sync_does_not_hide_the_next_ones_older_articles() {
    let old = corpus_server(700, Some(500)).await;
    let new = account_server(2, "new", 1..=5).await;
    let mut db = memory_db();
    sync::sync(&mut db, &client_for(&old), SyncOptions::default())
        .await
        .expect_err("the old account's third page fails");
    assert_eq!(held(&db), 500);

    sync::sync(&mut db, &client_for(&new), SyncOptions::default())
        .await
        .expect("sync with the new account");

    assert_eq!(asked_after(&new).await, [None]);
    assert_eq!(held(&db), 5);
}

#[tokio::test]
async fn a_place_left_in_a_mirror_without_feeds_is_not_gone_on_from() {
    let server = corpus_server(3, None).await;
    let mut db = memory_db();
    db.with_tx(|tx| {
        let state = store::SyncState {
            unfinished_pull: Some(store::UnfinishedPull {
                reached: EntryId(2),
                started_at: FIRST_ATTEMPT,
            }),
            ..store::sync_state(tx)?
        };
        store::set_sync_state(tx, &state)
    })
    .expect("state");

    sync::sync(&mut db, &client_for(&server), SyncOptions::default())
        .await
        .expect("sync");

    assert_eq!(asked_after(&server).await, [None]);
    assert_eq!(held(&db), 3);
}
