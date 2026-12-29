#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use vuo_core::api::client::FeedPatch;
use vuo_core::api::{MinifluxClient, Transport, TransportConfig};
use vuo_core::db::outbox::{self, DesiredValue};
use vuo_core::db::Database;
use vuo_core::model::{EntryId, EntryStatus};
use vuo_core::net::Network;
use vuo_core::redact::ApiToken;
use vuo_shim::article::{FETCH_AUTH, FETCH_EMPTY, FETCH_OK, FETCH_UNCHANGED};
use vuo_shim::context::{Notice, SyncFailure, SyncSignal};
use vuo_shim::worker::{self, Command, Event, Worker, WorkerAccount};

const HANG_GUARD: Duration = Duration::from_secs(20);
const SENT_AFTER_START: Duration = worker::FLUSH_AFTER_START.saturating_add(HANG_GUARD);

fn answer(
    stream: TcpStream,
    status_for: &dyn Fn(&str) -> &'static str,
    body_for: &dyn Fn(&str) -> String,
) {
    let mut reader = BufReader::new(stream);
    let mut length = 0usize;
    let mut first = String::new();
    reader.read_line(&mut first).unwrap();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    reader.read_exact(&mut vec![0; length]).unwrap();
    let path = first.split([' ', '?']).nth(1).unwrap_or_default();
    let status = status_for(path);
    let body = body_for(path);
    write!(
        reader.into_inner(),
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn miniflux(body_for: impl Fn(&str) -> String + Send + 'static) -> url::Url {
    server_answering(|_| "200 OK", body_for)
}

fn server_answering(
    status_for: impl Fn(&str) -> &'static str + Send + 'static,
    body_for: impl Fn(&str) -> String + Send + 'static,
) -> url::Url {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), &status_for, &body_for);
        }
    });
    origin.parse().unwrap()
}

struct Rig {
    worker: Worker,
    signal: Arc<SyncSignal>,
    events: mpsc::Receiver<Event>,
    dir: tempfile::TempDir,
}

fn rig(server: url::Url) -> Rig {
    rig_in(tempfile::tempdir().unwrap(), server)
}

fn account_in(dir: &tempfile::TempDir, server: url::Url) -> Command {
    Command::Configure(Box::new(WorkerAccount {
        database: dir.path().join("vuo.sqlite"),
        server,
        token: ApiToken::new("k"),
        transport: TransportConfig::default(),
    }))
}

fn rig_in(dir: tempfile::TempDir, server: url::Url) -> Rig {
    let signal = Arc::new(SyncSignal::default());
    let (tx, events) = mpsc::channel();
    let log = move |event| {
        tx.send(event).ok();
    };
    let worker = Worker::spawn_on(Arc::clone(&signal), log, || Network::Wifi);
    assert!(worker.send(account_in(&dir, server)));
    Rig {
        worker,
        signal,
        events,
        dir,
    }
}

impl Rig {
    fn run(&self, command: Command) -> Event {
        assert!(self.worker.send(command));
        loop {
            match self.events.recv_timeout(HANG_GUARD).expect("an answer") {
                Event::SyncStarted => {}
                done => return done,
            }
        }
    }
}

fn empty_account(path: &str, version: &str, feeds: &str) -> String {
    match path {
        "/v1/version" => format!(r#"{{"version":"{version}"}}"#),
        "/v1/me" => r#"{"id":1,"username":"alice"}"#.to_owned(),
        "/v1/categories" => r#"[{"id":1,"title":"News"}]"#.to_owned(),
        "/v1/feeds" => feeds.to_owned(),
        "/v1/entries/ids" => r#"{"total":0,"entry_ids":[]}"#.to_owned(),
        "/v1/entries" => r#"{"total":0,"entries":[]}"#.to_owned(),
        _ => r#"{"reads":{},"unreads":{}}"#.to_owned(),
    }
}
#[test]
fn a_connection_test_names_a_server_too_old_to_take_favourites() {
    let rig = rig(miniflux(|path| empty_account(path, "2.2.14", "[]")));

    let tested = rig.run(Command::TestConnection { test: 1 });

    assert!(
        matches!(
            &tested,
            Event::ConnectionTested { ok: true, old_version: Some(version), .. }
                if version == "2.2.14"
        ),
        "favourites will never reach this server, and the test says: {tested:?}"
    );
    assert!(
        matches!(
            rig.signal.take_notice(|_| true),
            Some(Notice::ConnectionTested { ok: true, old_version: Some(version), .. })
                if version == "2.2.14"
        ),
        "the page must hear it too"
    );
}

#[test]
fn a_connection_test_has_nothing_to_say_about_a_current_server() {
    let rig = rig(miniflux(|path| empty_account(path, "2.3.2", "[]")));

    let tested = rig.run(Command::TestConnection { test: 1 });

    assert!(
        matches!(
            &tested,
            Event::ConnectionTested {
                ok: true,
                old_version: None,
                ..
            }
        ),
        "{tested:?}"
    );
}

#[test]
fn a_feed_renamed_on_the_web_reaches_the_open_lists() {
    let title = Arc::new(Mutex::new("Old name"));
    let served = Arc::clone(&title);
    let rig = rig(miniflux(move |path| {
        let feeds = format!(r#"[{{"id":1,"title":"{}"}}]"#, served.lock().unwrap());
        empty_account(path, "2.3.3", &feeds)
    }));
    rig.run(Command::Sync);
    let quiet = rig.run(Command::Sync);
    assert!(
        matches!(quiet, Event::SyncFinished { changed: false, .. }),
        "nothing changed since: {quiet:?}"
    );
    *title.lock().unwrap() = "New name";

    let done = rig.run(Command::Sync);

    assert!(
        matches!(done, Event::SyncFinished { changed: true, .. }),
        "no list re-reads the mirror: {done:?}"
    );
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn client_of(server: url::Url) -> MinifluxClient {
    let transport = Transport::new(server, ApiToken::new("k"), &TransportConfig::default());
    MinifluxClient::new(transport.unwrap())
}

fn mirror_with_a_queued_mark() -> Database {
    let mut db = Database::open_in_memory().unwrap();
    queue_a_mark(&mut db);
    db
}

fn queue_a_mark(db: &mut Database) {
    db.with_tx(|tx| {
        tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'Mine')", [])?;
        outbox::queue(tx, EntryId(1), DesiredValue::Status(EntryStatus::Read), 1)
    })
    .unwrap();
}

fn counting_server(title: &'static str) -> (url::Url, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let server = miniflux(move |path| {
        log.lock().unwrap().push(path.to_owned());
        empty_account(path, "2.3.3", &format!(r#"[{{"id":1,"title":"{title}"}}]"#))
    });
    (server, asked)
}

#[test]
fn a_flush_sends_nothing_to_another_account() {
    let (server, asked) = counting_server("Theirs");
    let client = client_of(server);
    let mut db = mirror_with_a_queued_mark();
    let mut confirmed = false;

    let flush = worker::flush_to_own_account(&mut db, &client, &mut confirmed);
    runtime().block_on(flush).unwrap();

    assert!(!confirmed);
    assert_eq!(*asked.lock().unwrap(), ["/v1/feeds"]);
    assert_eq!(outbox::len(db.conn()).unwrap(), 1, "the next sync decides");
}

#[test]
fn a_flush_asks_whose_account_it_is_only_once() {
    let (server, asked) = counting_server("Mine");
    let client = client_of(server);
    let mut db = mirror_with_a_queued_mark();
    let mut confirmed = false;

    for _ in 0..2 {
        let flush = worker::flush_to_own_account(&mut db, &client, &mut confirmed);
        runtime().block_on(flush).unwrap();
    }

    assert_eq!(outbox::len(db.conn()).unwrap(), 0);
    assert_eq!(*asked.lock().unwrap(), ["/v1/feeds", "/v1/entries"]);
}

#[test]
fn only_a_changed_account_forgets_the_last_sync_time() {
    let server = miniflux(|path| empty_account(path, "2.3.3", "[]"));
    let rig = rig(server.clone());
    let stamp = rig.dir.path().join("last-sync");
    rig.run(Command::Sync);
    assert!(stamp.exists());

    let restarted = rig_in(rig.dir, server.clone());
    restarted.run(Command::TestConnection { test: 1 });
    assert!(stamp.exists(), "a restart is no change");

    assert!(restarted.worker.send(account_in(&restarted.dir, server)));
    restarted.run(Command::TestConnection { test: 1 });
    assert!(
        !stamp.exists(),
        "the next automatic sync would wait a whole interval"
    );
}

fn commands_naming_a_mirrored_id() -> [Command; 3] {
    [
        Command::Unsubscribe { feed_id: 1 },
        Command::UpdateFeed {
            feed_id: 1,
            update: FeedPatch {
                disabled: Some(true),
                ..FeedPatch::default()
            },
        },
        Command::FetchOriginal { entry_id: 1 },
    ]
}

#[test]
fn old_lists_change_nothing_on_the_account_switched_to() {
    let (mine, _) = counting_server("Mine");
    let (theirs, asked) = counting_server("Theirs");
    let rig = rig(mine);
    rig.run(Command::Sync);
    assert!(rig.worker.send(account_in(&rig.dir, theirs)));

    for command in commands_naming_a_mirrored_id() {
        let done = rig.run(command);
        assert!(
            matches!(
                done,
                Event::SubscriptionChanged { ok: false, .. }
                    | Event::FeedUpdated { ok: false, .. }
                    | Event::OriginalContentFetched { ok: false, .. }
            ),
            "{done:?}"
        );
    }

    rig.signal.set_open_entry(1);
    assert!(rig.worker.send(Command::RefreshEntry { entry_id: 1 }));
    rig.run(Command::Unsubscribe { feed_id: 1 });
    assert_eq!(rig.signal.take_entry_refreshed(1), Some(false));

    assert_eq!(
        *asked.lock().unwrap(),
        ["/v1/feeds"; 5],
        "feed 1 and article 1 are something else there"
    );
}

#[test]
fn a_restarted_vuo_still_changes_its_own_account() {
    let (server, asked) = counting_server("Mine");
    let synced = rig(server.clone());
    synced.run(Command::Sync);
    asked.lock().unwrap().clear();
    let restarted = rig_in(synced.dir, server);

    for command in commands_naming_a_mirrored_id() {
        restarted.run(command);
    }

    assert_eq!(
        *asked.lock().unwrap(),
        [
            "/v1/feeds",
            "/v1/feeds/1",
            "/v1/feeds/1",
            "/v1/entries/1/fetch-content"
        ],
        "whose account it is, asked once"
    );
}

#[test]
fn the_old_accounts_lists_go_before_the_new_ones_articles_are_pulled() {
    let watched: Arc<Mutex<Option<Arc<SyncSignal>>>> = Arc::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let server = |title: &'static str| {
        let (watched, seen) = (Arc::clone(&watched), Arc::clone(&seen));
        miniflux(move |path| {
            if path == "/v1/entries" {
                let generation = watched.lock().unwrap().as_ref().map(|s| s.generation());
                seen.lock().unwrap().push(generation);
            }
            empty_account(path, "2.3.3", &format!(r#"[{{"id":1,"title":"{title}"}}]"#))
        })
    };
    let rig = rig(server("Mine"));
    *watched.lock().unwrap() = Some(Arc::clone(&rig.signal));

    rig.run(Command::Sync);
    rig.run(Command::TestConnection { test: 1 });
    assert_eq!(rig.signal.generation(), 1);
    assert!(rig.worker.send(account_in(&rig.dir, server("Theirs"))));
    rig.run(Command::Sync);

    assert_eq!(*seen.lock().unwrap(), [Some(0), Some(2)]);
}

#[test]
fn a_fetched_article_says_what_came_of_it() {
    let scraped = Arc::new(Mutex::new(""));
    let served = Arc::clone(&scraped);
    let rig = rig(miniflux(move |path| {
        if path == "/v1/entries/1/fetch-content" {
            return format!(r#"{{"content":"{}"}}"#, served.lock().unwrap());
        }
        empty_account(path, "2.3.3", r#"[{"id":1,"title":"Mine"}]"#)
    }));
    rig.run(Command::Sync);
    let mut db = Database::open(&rig.dir.path().join("vuo.sqlite")).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO entries (id, feed_id, status, content) VALUES (1, 1, 'unread', 'short')",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    let stored = || -> String {
        db.conn()
            .query_row("SELECT content FROM entries WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap()
    };

    for (sent, status, kept) in [
        ("the whole story", FETCH_OK, "the whole story"),
        ("the whole story", FETCH_UNCHANGED, "the whole story"),
        (" ", FETCH_EMPTY, "the whole story"),
    ] {
        *scraped.lock().unwrap() = sent;
        let done = rig.run(Command::FetchOriginal { entry_id: 1 });
        assert!(
            matches!(done, Event::OriginalContentFetched { ok, .. } if ok == (status == FETCH_OK)),
            "{sent:?}: {done:?}"
        );
        let told = rig.signal.take_fetch_outcome(1).expect("the page is told");
        assert_eq!(told.status, status, "{sent:?}");
        assert_eq!(stored(), kept, "{sent:?}");
    }
}

#[test]
fn a_fetch_with_a_rejected_key_says_so() {
    let rig = rig(server_answering(
        |_| "401 Unauthorized",
        |_| "{}".to_owned(),
    ));

    rig.run(Command::FetchOriginal { entry_id: 1 });

    let told = rig.signal.take_fetch_outcome(1).expect("the page is told");
    assert_eq!(told.status, FETCH_AUTH);
}

fn rig_with_a_mark_left_over(refused: &'static str, status: &'static str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(&dir.path().join("vuo.sqlite")).unwrap();
    queue_a_mark(&mut db);
    let server = server_answering(
        move |path| if path == refused { status } else { "200 OK" },
        |path| empty_account(path, "2.3.3", r#"[{"id":1,"title":"Mine"}]"#),
    );
    rig_in(dir, server)
}

fn failure_shown(rig: &Rig) -> Option<SyncFailure> {
    rig.signal.last_sync_after(0).and_then(|last| last.failure)
}

fn marks_waiting(rig: &Rig) -> i64 {
    let db = Database::open(&rig.dir.path().join("vuo.sqlite")).unwrap();
    outbox::len(db.conn()).unwrap()
}

#[test]
fn a_mark_left_over_reaches_the_server_without_a_sync() {
    let rig = rig_with_a_mark_left_over("nothing", "");

    let sent = rig.events.recv_timeout(SENT_AFTER_START).unwrap();

    assert!(
        matches!(sent, Event::SyncFinished { changed: true, .. }),
        "{sent:?}"
    );
    assert_eq!(marks_waiting(&rig), 0);
    assert_eq!(failure_shown(&rig), None);
}

#[test]
fn a_mark_refused_for_its_key_waits_and_the_page_hears_of_the_key() {
    for sync_first in [false, true] {
        let rig = rig_with_a_mark_left_over("/v1/entries", "401 Unauthorized");

        let refused = if sync_first {
            rig.run(Command::Sync)
        } else {
            rig.events.recv_timeout(SENT_AFTER_START).unwrap()
        };

        assert!(matches!(refused, Event::AuthFailed), "{refused:?}");
        assert_eq!(marks_waiting(&rig), 1, "sync first: {sync_first}");
        assert!(
            failure_shown(&rig).is_some_and(|failure| failure.auth),
            "sync first: {sync_first}"
        );
    }
}

#[test]
fn a_sync_with_a_rejected_key_names_the_key() {
    let rig = rig(server_answering(
        |_| "401 Unauthorized",
        |_| "{}".to_owned(),
    ));

    let refused = rig.run(Command::Sync);

    assert!(matches!(refused, Event::AuthFailed), "{refused:?}");
    assert!(failure_shown(&rig).is_some_and(|failure| failure.auth));
}

#[test]
fn a_mark_that_cannot_be_sent_bothers_the_reader_only_if_waiting_is_no_help() {
    for (status, told) in [("503 Down", false), ("404 Not Found", true)] {
        let rig = rig_with_a_mark_left_over("/v1/feeds", status);

        let failed = rig.events.recv_timeout(SENT_AFTER_START).unwrap();

        assert!(matches!(failed, Event::SyncFailed { .. }), "{failed:?}");
        assert_eq!(marks_waiting(&rig), 1, "{status}");
        let shown = failure_shown(&rig).map(|failure| failure.auth);
        assert_eq!(shown, told.then_some(false), "{status}");
    }
}

#[test]
fn an_account_known_from_a_sync_is_not_asked_for_again_though_its_key_is_refused_for_marks() {
    let asked = Arc::new(Mutex::new(0));
    let count = Arc::clone(&asked);
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(&dir.path().join("vuo.sqlite")).unwrap();
    queue_a_mark(&mut db);
    let status_for = |path: &str| match path {
        "/v1/entries" => "401 Unauthorized",
        _ => "200 OK",
    };
    let rig = rig_in(
        dir,
        server_answering(status_for, move |path| {
            if path == "/v1/feeds" {
                *count.lock().unwrap() += 1;
            }
            empty_account(path, "2.3.3", r#"[{"id":1,"title":"Mine"}]"#)
        }),
    );
    let refused = rig.run(Command::Sync);
    assert!(matches!(refused, Event::AuthFailed), "{refused:?}");
    let before = *asked.lock().unwrap();

    let gone = rig.run(Command::Unsubscribe { feed_id: 1 });

    assert!(
        matches!(gone, Event::SubscriptionChanged { ok: true, .. }),
        "{gone:?}"
    );
    assert_eq!(*asked.lock().unwrap(), before);
}

#[test]
fn a_choice_of_feeds_is_offered_without_reloading_the_lists() {
    let rig = rig(miniflux(|path| match path {
        "/v1/discover" => r#"[{"title":"A","url":"https://h.example/a","type":"rss"},
                              {"title":"B","url":"https://h.example/b","type":"rss"}]"#
            .to_owned(),
        _ => empty_account(path, "2.3.3", "[]"),
    }));
    let before = rig.signal.generation();

    assert!(rig.worker.send(Command::FindFeeds {
        address: "https://h.example/".to_owned()
    }));
    rig.run(Command::TestConnection { test: 1 });

    let offered = rig
        .signal
        .take_notice(|notice| matches!(notice, Notice::FeedsFound { .. }));
    assert!(
        matches!(&offered, Some(Notice::FeedsFound { feeds, .. }) if feeds.len() == 2),
        "{offered:?}"
    );
    assert_eq!(rig.signal.generation(), before);
}

#[test]
fn a_feeds_picture_that_arrives_late_reaches_the_open_lists() {
    const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAA=";
    let down = Arc::new(AtomicBool::new(true));
    let still_down = Arc::clone(&down);
    let rig = rig(server_answering(
        move |path| {
            if path == "/v1/feeds/1/icon" && still_down.load(Ordering::SeqCst) {
                "503 Down"
            } else {
                "200 OK"
            }
        },
        |path| match path {
            "/v1/feeds/1/icon" => {
                format!(r#"{{"id":7,"mime_type":"image/png","data":"image/png;base64,{PICTURE}"}}"#)
            }
            _ => empty_account(
                path,
                "2.3.3",
                r#"[{"id":1,"title":"Mine","icon":{"feed_id":1,"icon_id":7}}]"#,
            ),
        },
    ));
    rig.run(Command::Sync);
    let nothing_new = rig.run(Command::Sync);
    assert!(
        matches!(nothing_new, Event::SyncFinished { changed: false, .. }),
        "{nothing_new:?}"
    );

    down.store(false, Ordering::SeqCst);
    let pictured = rig.run(Command::Sync);

    assert!(
        matches!(pictured, Event::SyncFinished { changed: true, .. }),
        "{pictured:?}"
    );
}

#[test]
fn closing_vuo_ends_the_spinner_of_a_sync_that_never_ran() {
    let rig = rig(miniflux(|path| empty_account(path, "2.3.3", "[]")));
    rig.signal.set_running(true);

    drop(rig.worker);

    assert!(!rig.signal.is_running());
}
