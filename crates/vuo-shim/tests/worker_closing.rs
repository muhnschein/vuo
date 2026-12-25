//! Closing Vuo while the worker talks to the server.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vuo_core::api::TransportConfig;
use vuo_core::db::outbox::{self, DesiredValue};
use vuo_core::db::{store, Database};
use vuo_core::model::EntryId;
use vuo_core::redact::ApiToken;
use vuo_core::sync::pull::PAGE_SIZE;
use vuo_shim::context::SyncSignal;
use vuo_shim::worker::{apply_local_starred, Command, Event, Worker, WorkerAccount, CLOSING_GRACE};

const HANG_GUARD: Duration = Duration::from_secs(20);

struct Rig {
    worker: Worker,
    events: mpsc::Receiver<Event>,
    server: TcpListener,
    dir: tempfile::TempDir,
}

fn rig() -> Rig {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = mpsc::channel();
    let worker = Worker::spawn(Arc::new(SyncSignal::default()), move |event| {
        tx.send(event).ok();
    });
    let account = WorkerAccount {
        database: dir.path().join("vuo.sqlite"),
        server: format!("http://{}/", server.local_addr().unwrap())
            .parse()
            .unwrap(),
        token: ApiToken::new("k"),
        transport: TransportConfig::default(),
    };
    assert!(worker.send(Command::Configure(Box::new(account))));
    Rig {
        worker,
        events,
        server,
        dir,
    }
}

fn close(worker: Worker) -> mpsc::Receiver<()> {
    let (tx, closed) = mpsc::channel();
    std::thread::spawn(move || {
        drop(worker);
        tx.send(()).ok();
    });
    closed
}

impl Rig {
    fn mirror(&self) -> Database {
        Database::open(&self.dir.path().join("vuo.sqlite")).unwrap()
    }

    fn answer_until(&self, silent_on: &str) -> TcpStream {
        loop {
            let (mut stream, _) = self.server.accept().unwrap();
            let request = read_request(&stream);
            if request.contains(silent_on) {
                return stream;
            }
            let body = miniflux(request.split(['?', ' ']).nth(1).unwrap());
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    }
}

fn miniflux(path: &str) -> String {
    match path {
        "/v1/version" => r#"{"version":"2.3.2"}"#.to_owned(),
        "/v1/categories" => r#"[{"id":1,"title":"News"}]"#.to_owned(),
        "/v1/feeds" => r#"[{"id":1,"title":"Feed","category":{"id":1}}]"#.to_owned(),
        "/v1/entries" => {
            let page: Vec<_> = (1..=PAGE_SIZE)
                .map(|id| format!(r#"{{"id":{id},"feed_id":1,"status":"unread","title":"t"}}"#))
                .collect();
            format!(r#"{{"total":900,"entries":[{}]}}"#, page.join(","))
        }
        other => panic!("not asked for in these tests: {other}"),
    }
}

fn read_request(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut head).unwrap(), 0, "cut off: {head}");
    }
    let body = head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, length)| length.parse().unwrap());
    reader.read_exact(&mut vec![0; body]).unwrap();
    head.lines().next().unwrap().to_owned()
}

fn assert_silent_for_half_a_second(mut held: &TcpStream) {
    held.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let silence = held.read(&mut [0]).map_err(|e| e.kind());
    assert_eq!(silence, Err(ErrorKind::WouldBlock), "Vuo hung up");
}

#[test]
fn closing_vuo_during_a_sync_ends_it_before_it_can_be_opened_again() {
    let rig = rig();
    assert!(rig.worker.send(Command::Sync));
    let (held, _) = rig.server.accept().unwrap();

    let outcome = close(rig.worker).recv_timeout(CLOSING_GRACE);

    drop((held, rig.dir));
    outcome.expect("the process is held open by a request nobody waits for");
}

#[test]
fn feed_changes_queued_behind_a_dead_one_do_not_wait_their_turn_when_closing() {
    let rig = rig();
    for feed_id in 0..5 {
        assert!(rig.worker.send(Command::Unsubscribe { feed_id }));
    }
    let (held, _) = rig.server.accept().unwrap();

    let outcome = close(rig.worker).recv_timeout(CLOSING_GRACE * 4);

    drop((held, rig.dir));
    outcome.expect("each queued request adds to the wait");
}

#[test]
fn a_feed_change_under_way_is_not_cut_off_in_the_half_second_after_closing() {
    let rig = rig();
    assert!(rig.worker.send(Command::Unsubscribe { feed_id: 1 }));
    let (mut held, _) = rig.server.accept().unwrap();
    read_request(&held);

    let closed = close(rig.worker);
    assert_silent_for_half_a_second(&held);
    held.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();

    let heard = rig.events.recv_timeout(HANG_GUARD);
    assert!(
        matches!(heard, Ok(Event::SubscriptionChanged { ok: true, .. })),
        "a tap just before closing is lost: {heard:?}"
    );
    closed.recv_timeout(HANG_GUARD).expect("and then it ends");
}

#[test]
fn a_feed_being_added_is_not_cut_off_in_the_half_second_after_closing() {
    let rig = rig();
    assert!(rig.worker.send(Command::FindFeeds {
        address: "https://feed.example/".to_owned(),
    }));
    let (mut held, _) = rig.server.accept().unwrap();
    read_request(&held);

    let closed = close(rig.worker);
    assert_silent_for_half_a_second(&held);
    let found = r#"[{"url":"https://feed.example/rss","title":"Feed","type":"rss"}]"#;
    write!(
        held,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{found}",
        found.len()
    )
    .unwrap();

    closed.recv_timeout(HANG_GUARD).expect("closing ends");
    rig.server.set_nonblocking(true).unwrap();
    let (added, _) = rig.server.accept().expect("the feed is never added");
    assert_eq!(read_request(&added), "POST /v1/feeds HTTP/1.1");
}

#[test]
fn a_star_on_its_way_when_vuo_closes_is_still_queued_for_the_next_start() {
    let rig = rig();
    apply_local_starred(&mut rig.mirror(), EntryId(7), true).unwrap();
    assert!(rig.worker.send(Command::Sync));
    let held = rig.answer_until("PUT /v1/entries");

    let mirror = rig.mirror();
    let closed = close(rig.worker).recv_timeout(HANG_GUARD);
    drop(held);

    closed.expect("closing ends");
    let queued: Vec<_> = outbox::pending(mirror.conn())
        .unwrap()
        .into_iter()
        .map(|intent| (intent.entry_id, intent.value))
        .collect();
    assert_eq!(queued, [(EntryId(7), DesiredValue::Starred(true))]);
}

#[test]
fn a_download_broken_off_by_closing_keeps_its_articles_and_is_asked_for_again() {
    let rig = rig();
    assert!(rig.worker.send(Command::Sync));
    let held = rig.answer_until("after_entry_id=");

    let mirror = rig.mirror();
    let closed = close(rig.worker).recv_timeout(HANG_GUARD);
    drop(held);

    closed.expect("closing ends");
    let stored = store::local_entry_ids(mirror.conn()).unwrap().len();
    assert_eq!(stored, PAGE_SIZE as usize, "the page that arrived");
    let next_start = store::sync_state(mirror.conn()).unwrap();
    assert_eq!(
        next_start.cursor_changed_after, None,
        "the pages that didn't arrive are skipped for good"
    );
}
