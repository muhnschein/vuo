//! The incremental pull: pagination, the cursor, and deletion detection.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod common;

use common::*;
use vuo_core::db::store;
use vuo_core::model::EntryId;
use vuo_core::sync::pull;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn pagination_uses_a_keyset_and_never_an_offset() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .and(query_param("order", "id"))
        .and(query_param("direction", "asc"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(entries_response(
                (1..=250)
                    .map(|i| entry_json(i, 1, "unread", false))
                    .collect(),
                600,
            )),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .and(query_param("after_entry_id", "250"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(entries_response(
                (251..=300)
                    .map(|i| entry_json(i, 1, "unread", false))
                    .collect(),
                350,
            )),
        )
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    let outcome = pull::entries(&mut db, &client, None, 1).await.unwrap();

    assert_eq!(outcome.pages, 2);
    assert_eq!(outcome.upserted, 300);

    for request in server.received_requests().await.unwrap() {
        let query = request.url.query().unwrap_or_default();
        assert!(
            !query.contains("offset="),
            "offset paging is unsafe here: {query}"
        );
    }
}

#[tokio::test]
async fn a_page_of_unusable_entries_does_not_end_the_pass() {
    let server = MockServer::start().await;

    let mut poisoned: Vec<_> = (1..=250)
        .map(|i| entry_json(i, 1, "unread", false))
        .collect();
    for e in &mut poisoned {
        e["status"] = serde_json::Value::from("nonsense");
    }

    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(poisoned, 300)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .and(query_param("after_entry_id", "250"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(
            vec![entry_json(251, 1, "unread", false)],
            1,
        )))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    let outcome = pull::entries(&mut db, &client, None, 1).await.unwrap();

    assert_eq!(outcome.rejected, 250, "every entry on page 1 was unusable");
    assert_eq!(outcome.pages, 2, "but the pass continued past it");
    assert_eq!(outcome.upserted, 1);
}

#[tokio::test]
async fn the_cursor_comes_from_the_servers_clock_minus_a_skew() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                .set_body_json(entries_response(vec![], 0)),
        )
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    let outcome = pull::entries(&mut db, &client, None, 1).await.unwrap();

    assert_eq!(
        outcome.next_cursor,
        Some(1_767_323_045 - pull::CURSOR_SKEW_SECS),
        "the cursor must trail the server's clock by the skew"
    );
}

#[tokio::test]
async fn the_cursor_anchors_to_the_first_pages_clock_not_the_last() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .and(query_param("after_entry_id", "250"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:09:05 GMT")
                .set_body_json(entries_response(vec![], 0)),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                .set_body_json(entries_response(
                    (1..=250)
                        .map(|i| entry_json(i, 1, "unread", false))
                        .collect(),
                    250,
                )),
        )
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        Ok(())
    })
    .unwrap();

    let outcome = pull::entries(&mut db, &client, None, 1).await.unwrap();
    assert_eq!(outcome.pages, 2, "the fixture must actually take two pages");
    assert_eq!(
        outcome.next_cursor,
        Some(1_767_323_045 - pull::CURSOR_SKEW_SECS),
        "the FIRST page's clock (03:04:05), not the second's (03:09:05)"
    );
}

#[tokio::test]
async fn an_unset_cursor_is_omitted_rather_than_sent_as_zero() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(vec![], 0)))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    pull::entries(&mut db, &client, None, 1).await.unwrap();

    for request in server.received_requests().await.unwrap() {
        let query = request.url.query().unwrap_or_default();
        assert!(
            !query.contains("changed_after"),
            "changed_after=0 would mean 'everything since 1970': {query}"
        );
    }
}

#[tokio::test]
async fn unsubscribing_a_feed_removes_its_entries() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![feed_json(1, "Kept", 1)]))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (2, 'Gone')", [])?;
        tx.execute(
            "INSERT INTO entries (id, feed_id, status) VALUES (99, 2, 'unread')",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    pull::taxonomy(&mut db, &client, 1).await.unwrap();

    assert!(
        store::entry(db.conn(), EntryId(99)).unwrap().is_none(),
        "an unsubscribed feed's entries are unreachable and must not accumulate"
    );
    assert_eq!(store::feeds(db.conn()).unwrap().len(), 1);
}

#[tokio::test]
async fn a_torn_id_listing_aborts_the_reconcile_instead_of_deleting() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": 5,
            "entry_ids": [3, 2, 1]
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        for i in 1..=5 {
            tx.execute(
                "INSERT INTO entries (id, feed_id, status) VALUES (?1, 1, 'unread')",
                [i],
            )?;
        }
        Ok(())
    })
    .unwrap();

    let outcome = pull::reconcile(&mut db, &client).await.unwrap();
    assert_eq!(
        outcome.deleted, 0,
        "a torn listing must never drive deletions"
    );
    assert!(
        !outcome.completed,
        "an aborted reconcile must not count as having run"
    );
    assert_eq!(store::local_entry_ids(db.conn()).unwrap().len(), 5);
}

#[tokio::test]
async fn a_consistent_id_listing_deletes_what_the_server_dropped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": 3,
            "entry_ids": [5, 3, 1]
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        for i in 1..=5 {
            tx.execute(
                "INSERT INTO entries (id, feed_id, status) VALUES (?1, 1, 'unread')",
                [i],
            )?;
        }
        tx.execute(
            "INSERT INTO outbox (entry_id, field, value, queued_at) VALUES (2,'status','read',1)",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    let outcome = pull::reconcile(&mut db, &client).await.unwrap();
    assert!(outcome.completed);
    assert_eq!(outcome.deleted, 2, "entries 2 and 4 are gone server-side");

    let remaining = store::local_entry_ids(db.conn()).unwrap();
    let mut ids: Vec<i64> = remaining.iter().map(|i| i.get()).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![1, 3, 5]);
    assert_eq!(
        vuo_core::db::outbox::len(db.conn()).unwrap(),
        0,
        "an intent for a deleted entry can never be confirmed"
    );
}

#[tokio::test]
async fn the_counters_check_finds_diverging_feeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds/counters"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "reads":   { "1": 2 },
            "unreads": { "1": 1, "2": 4 }
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO feeds (id, title) VALUES (1, 'a'), (2, 'b'), (3, 'c')",
            [],
        )?;
        for (id, feed) in [(1i64, 1i64), (2, 1), (3, 1), (4, 2), (5, 3), (6, 3)] {
            tx.execute(
                "INSERT INTO entries (id, feed_id, status) VALUES (?1, ?2, 'unread')",
                [id, feed],
            )?;
        }
        Ok(())
    })
    .unwrap();

    let diverging = pull::diverging_feeds(&db, &client).await.unwrap();
    assert_eq!(
        diverging,
        vec![3],
        "divergence is the mirror holding MORE than the server, and only that. \
         The check's one consumer is the reconcile, and the reconcile only \
         ever deletes -- so feed 3, where an entry has gone from the server, \
         is the case it is for. Feed 2, where the server has entries the \
         mirror has not pulled yet, is the cursor's job; raising it here \
         bought a full id listing of the whole corpus that could not have \
         fixed it. That mattered the moment a mirror could deliberately hold \
         less than the server: with a retention policy set, EVERY feed is \
         permanently short, so `!=` meant paging the entire corpus on every \
         single pass forever."
    );
}

#[tokio::test]
async fn a_negative_total_aborts_rather_than_disabling_the_guard() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": -1,
            "entry_ids": []
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        for i in 1..=5 {
            tx.execute(
                "INSERT INTO entries (id, feed_id, status) VALUES (?1, 1, 'unread')",
                [i],
            )?;
        }
        tx.execute(
            "INSERT INTO outbox (entry_id, field, value, queued_at) VALUES (2,'starred','true',1)",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    let outcome = pull::reconcile(&mut db, &client).await.unwrap();
    assert!(!outcome.completed);
    assert_eq!(outcome.deleted, 0);
    assert_eq!(
        store::local_entry_ids(db.conn()).unwrap().len(),
        5,
        "the mirror survived"
    );
    assert_eq!(
        vuo_core::db::outbox::len(db.conn()).unwrap(),
        1,
        "pending intent survived"
    );
}

#[tokio::test]
async fn the_reconcile_pages_beyond_the_servers_limit_cap() {
    let server = MockServer::start().await;
    let first: Vec<i64> = (1..=1000).rev().collect();
    let second: Vec<i64> = (1001..=1500).rev().collect();

    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .and(query_param("offset", "0"))
        .and(query_param("limit", "1000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": 1500, "entry_ids": first
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries/ids"))
        .and(query_param("offset", "1000"))
        .and(query_param("limit", "1000"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "total": 1500, "entry_ids": second
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        for i in 1..=1501i64 {
            tx.execute(
                "INSERT INTO entries (id, feed_id, status) VALUES (?1, 1, 'unread')",
                [i],
            )?;
        }
        Ok(())
    })
    .unwrap();

    let outcome = pull::reconcile(&mut db, &client).await.unwrap();
    assert!(
        outcome.completed,
        "the reconcile must page rather than abort on a large corpus"
    );
    assert_eq!(outcome.deleted, 1, "only entry 1501 is gone server-side");
    assert_eq!(store::local_entry_ids(db.conn()).unwrap().len(), 1500);
}

#[tokio::test]
async fn stopping_at_the_page_cap_does_not_advance_the_cursor() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(|req: &Request| {
            let after: i64 = req
                .url
                .query_pairs()
                .find(
                    |(k, _): &(std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>)| {
                        k == "after_entry_id"
                    },
                )
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(0);
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                .set_body_json(entries_response(
                    (after + 1..=after + 250)
                        .map(|i| entry_json(i, 1, "unread", false))
                        .collect(),
                    1_000_000,
                ))
        })
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'f')", [])?;
        Ok(())
    })
    .unwrap();

    let outcome = pull::entries_with_page_cap(&mut db, &client, Some(1000), 1, 3)
        .await
        .unwrap();

    assert_eq!(outcome.pages, 3, "the pass must stop AT the cap");
    assert_eq!(
        outcome.next_cursor, None,
        "a pass that stopped at the page cap must leave the cursor alone; \
         advancing it marks as seen a window it never finished reading"
    );
}

#[tokio::test]
async fn a_server_whose_keyset_never_advances_does_not_advance_the_cursor() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Date", "Fri, 02 Jan 2026 03:04:05 GMT")
                .set_body_json(entries_response(
                    (1..=250)
                        .map(|i| entry_json(i, 1, "unread", false))
                        .collect(),
                    10_000,
                )),
        )
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    let outcome = pull::entries(&mut db, &client, Some(1000), 1)
        .await
        .unwrap();
    assert_eq!(
        outcome.pages, 2,
        "the second page repeats the first: the pass must stop there, not run \
         on to the page cap (which also leaves the cursor alone, so the cursor \
         alone cannot tell the two exits apart)"
    );
    assert_eq!(
        outcome.next_cursor, None,
        "an incomplete pass must leave the cursor alone; advancing it loses entries"
    );
}

#[tokio::test]
async fn hostile_feed_counters_do_not_panic() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds/counters"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "reads":   { "1": i64::MAX },
            "unreads": { "1": i64::MAX }
        })))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO feeds (id, title) VALUES (1, 'f'), (2, 'g')",
            [],
        )?;
        tx.execute(
            "INSERT INTO entries (id, feed_id, status) VALUES (1, 1, 'unread'), (2, 2, 'unread')",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    let diverging = pull::diverging_feeds(&db, &client).await.unwrap();
    assert_eq!(
        diverging,
        vec![2],
        "the absurd count saturates instead of panicking, and the feed that \
         really is ahead of the server is still found"
    );
}

#[tokio::test]
async fn an_empty_feed_listing_is_not_treated_as_a_mass_unsubscribe() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(Vec::<serde_json::Value>::new()))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO feeds (id, title) VALUES (1, 'kept'), (2, 'kept too')",
            [],
        )?;
        tx.execute(
            "INSERT INTO entries (id, feed_id, status) VALUES (1, 1, 'unread')",
            [],
        )?;
        Ok(())
    })
    .unwrap();

    pull::taxonomy(&mut db, &client, 1).await.unwrap();

    assert_eq!(
        store::feeds(db.conn()).unwrap().len(),
        2,
        "the mirror survived an empty listing"
    );
    assert!(store::entry(db.conn(), EntryId(1)).unwrap().is_some());
}

#[tokio::test]
async fn unsubscribing_a_feed_takes_its_queued_intents_with_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/categories"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![category_json(1, "News")]))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/feeds"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vec![feed_json(1, "Kept", 1)]))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'kept'), (7, 'going')", [])?;
        for i in 1..=3i64 {
            tx.execute("INSERT INTO entries (id, feed_id, status) VALUES (?1, 7, 'unread')", [i])?;
            tx.execute(
                "INSERT INTO outbox (entry_id, field, value, queued_at) VALUES (?1,'status','read',1)",
                [i],
            )?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(vuo_core::db::outbox::len(db.conn()).unwrap(), 3);

    pull::taxonomy(&mut db, &client, 1).await.unwrap();

    assert_eq!(
        vuo_core::db::outbox::len(db.conn()).unwrap(),
        0,
        "intents for a removed feed's entries can never be confirmed"
    );
}

async fn taxonomy_reports_change(
    db: &mut vuo_core::db::Database,
    category: &str,
    feeds: Vec<serde_json::Value>,
) -> bool {
    let server = MockServer::start().await;
    for (at, body) in [
        (
            "/v1/categories",
            vec![category_json(1, category), category_json(2, "Tech")],
        ),
        ("/v1/feeds", feeds),
    ] {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    pull::taxonomy(db, &client_for(&server), 1)
        .await
        .unwrap()
        .changed
}

#[tokio::test]
async fn whatever_the_reader_sees_of_a_feed_counts_as_a_change() {
    let feed = || feed_json(1, "Feed", 1);
    let mut renamed = feed();
    renamed["title"] = "Renamed".into();
    let mut moved = feed();
    moved["category"] = category_json(2, "Tech");
    let mut failing = feed();
    failing["parsing_error_message"] = "gone".into();
    let removed = vec![feed()];
    let added = vec![feed(), feed_json(2, "Second", 1), feed_json(3, "Third", 1)];
    let both = || vec![feed(), feed_json(2, "Second", 1)];
    let second = || feed_json(2, "Second", 1);

    for (what, category, feeds) in [
        ("renamed", "News", vec![renamed, second()]),
        ("moved", "News", vec![moved, second()]),
        ("failing", "News", vec![failing, second()]),
        ("removed", "News", removed),
        ("added", "News", added),
        ("category renamed", "Papers", both()),
    ] {
        let mut db = memory_db();
        assert!(taxonomy_reports_change(&mut db, "News", both()).await);
        assert!(
            taxonomy_reports_change(&mut db, category, feeds).await,
            "{what}"
        );
    }
}

#[tokio::test]
async fn a_server_that_only_checked_its_feeds_again_changes_nothing() {
    let mut db = memory_db();
    let mut feed = feed_json(1, "Feed", 1);
    assert!(taxonomy_reports_change(&mut db, "News", vec![feed.clone()]).await);

    feed["checked_at"] = "2026-06-07T08:09:10Z".into();
    feed["parsing_error_count"] = 4.into();

    assert!(
        !taxonomy_reports_change(&mut db, "News", vec![feed]).await,
        "every list would reload on every sync"
    );
    assert_eq!(
        store::feeds(db.conn()).unwrap()[0].parsing_error_count,
        4,
        "the mirror still takes it"
    );
}

const FIXTURE_CREATED_AT: i64 = 1_767_323_045;

async fn serve_entries(server: &MockServer, entries: Vec<serde_json::Value>) {
    server.reset().await;
    let total = i64::try_from(entries.len()).unwrap();
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entries_response(entries, total)))
        .mount(server)
        .await;
}

fn arrived(db: &vuo_core::db::Database) -> Vec<i64> {
    let mut ids: Vec<i64> = store::arrivals(db.conn())
        .unwrap()
        .iter()
        .map(|id| id.get())
        .collect();
    ids.sort_unstable();
    ids
}

#[tokio::test]
async fn only_an_unread_entry_new_to_the_mirror_and_to_the_window_is_an_arrival() {
    let server = MockServer::start().await;
    let client = client_for(&server);
    let mut db = memory_db();

    serve_entries(
        &server,
        vec![
            entry_json(1, 1, "unread", false),
            entry_json(2, 1, "read", false),
        ],
    )
    .await;
    pull::entries(&mut db, &client, None, 1).await.unwrap();
    assert_eq!(
        arrived(&db),
        Vec::<i64>::new(),
        "a first sync announces the whole account as new"
    );

    let mut returning = entry_json(5, 1, "unread", false);
    returning["created_at"] = serde_json::Value::from("2025-06-01T00:00:00Z");
    serve_entries(
        &server,
        vec![
            entry_json(1, 1, "unread", false),
            entry_json(3, 1, "unread", false),
            entry_json(4, 1, "read", false),
            returning,
        ],
    )
    .await;
    pull::entries(&mut db, &client, Some(FIXTURE_CREATED_AT - 3600), 2)
        .await
        .unwrap();

    assert_eq!(arrived(&db), vec![3]);
    assert_eq!(
        store::local_entry_ids(db.conn()).unwrap().len(),
        5,
        "every entry was still written; only the flag is selective"
    );
}

#[tokio::test]
async fn re_reading_an_entry_neither_raises_nor_clears_its_arrival() {
    let server = MockServer::start().await;
    let client = client_for(&server);
    let mut db = memory_db();
    let window = Some(FIXTURE_CREATED_AT - 3600);

    serve_entries(
        &server,
        vec![
            entry_json(7, 1, "unread", false),
            entry_json(8, 1, "unread", false),
        ],
    )
    .await;
    pull::entries(&mut db, &client, window, 1).await.unwrap();
    assert_eq!(arrived(&db), vec![7, 8]);

    db.with_tx(|tx| store::acknowledge_arrivals(tx, &[EntryId(8)]))
        .unwrap();

    pull::entries(&mut db, &client, window, 2).await.unwrap();
    assert_eq!(
        arrived(&db),
        vec![7],
        "7 is still unannounced news, and 8 is not news any more"
    );
}

#[tokio::test]
async fn a_pass_that_fails_after_its_first_page_keeps_that_pages_arrivals() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(entries_response(
                (1..=250)
                    .map(|i| entry_json(i, 1, "unread", false))
                    .collect(),
                300,
            )),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/entries"))
        .and(query_param("after_entry_id", "250"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let client = client_for(&server);
    let mut db = memory_db();
    let result = pull::entries(&mut db, &client, Some(FIXTURE_CREATED_AT - 3600), 1).await;

    assert!(result.is_err(), "the second page failed");
    assert_eq!(
        store::arrivals(db.conn()).unwrap().len(),
        250,
        "the first page's arrivals were committed with its rows"
    );
}

async fn serve_entry(server: &MockServer, entry: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path("/v1/entries/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(entry))
        .mount(server)
        .await;
}

async fn held_entry(server: &MockServer) -> vuo_core::db::Database {
    serve_entries(server, vec![entry_json(1, 1, "unread", false)]).await;
    let mut db = memory_db();
    pull::entries(&mut db, &client_for(server), None, 1)
        .await
        .unwrap();
    db
}

#[tokio::test]
async fn an_opened_entry_takes_the_servers_corrected_text_once() {
    let server = MockServer::start().await;
    let mut db = held_entry(&server).await;
    let mut corrected = entry_json(1, 1, "unread", false);
    corrected["title"] = "Corrected title".into();
    corrected["content"] = "<p>Corrected body</p>".into();
    serve_entry(&server, corrected).await;
    let client = client_for(&server);

    assert!(pull::entry(&mut db, &client, EntryId(1)).await.unwrap());
    let held = store::entry(db.conn(), EntryId(1)).unwrap().unwrap();
    assert_eq!(held.title, "Corrected title");
    assert_eq!(held.content, "<p>Corrected body</p>");
    assert!(
        !pull::entry(&mut db, &client, EntryId(1)).await.unwrap(),
        "the same text again is no change"
    );
}

#[tokio::test]
async fn an_opened_entry_takes_an_attachment_added_later_as_a_change() {
    let server = MockServer::start().await;
    let mut db = held_entry(&server).await;
    let mut episode = entry_json(1, 1, "unread", false);
    episode["enclosures"] = serde_json::json!([{
        "id": 5, "user_id": 1, "entry_id": 1, "url": "https://s.example/1.mp3",
        "mime_type": "audio/mpeg", "size": 7, "media_progression": 0
    }]);
    serve_entry(&server, episode).await;
    let client = client_for(&server);

    assert!(pull::entry(&mut db, &client, EntryId(1)).await.unwrap());
    let held = store::entry(db.conn(), EntryId(1)).unwrap().unwrap();
    assert_eq!(held.enclosures.len(), 1);
    assert!(!pull::entry(&mut db, &client, EntryId(1)).await.unwrap());
}

#[tokio::test]
async fn an_opened_entry_keeps_a_scraped_body_and_a_mark_not_yet_sent() {
    let server = MockServer::start().await;
    let mut db = held_entry(&server).await;
    db.with_tx(|tx| {
        tx.execute_batch("UPDATE entries SET content = 'scraped', content_scraped = 1")?;
        let read = vuo_core::db::outbox::DesiredValue::Status(vuo_core::model::EntryStatus::Read);
        vuo_core::db::outbox::queue(tx, EntryId(1), read, 1)
    })
    .unwrap();
    serve_entry(&server, entry_json(1, 1, "unread", false)).await;

    pull::entry(&mut db, &client_for(&server), EntryId(1))
        .await
        .unwrap();
    let held = store::entry(db.conn(), EntryId(1)).unwrap().unwrap();
    assert_eq!(held.content, "scraped");
    assert_eq!(held.status, vuo_core::model::EntryStatus::Read);
}

#[tokio::test]
async fn an_opened_entry_the_mirror_dropped_meanwhile_stays_gone() {
    let server = MockServer::start().await;
    let mut db = held_entry(&server).await;
    db.with_tx(|tx| store::delete_entry(tx, EntryId(1)))
        .unwrap();
    serve_entry(&server, entry_json(1, 1, "unread", false)).await;

    let changed = pull::entry(&mut db, &client_for(&server), EntryId(1))
        .await
        .unwrap();
    assert!(!changed);
    assert_eq!(store::entry(db.conn(), EntryId(1)).unwrap(), None);
}
