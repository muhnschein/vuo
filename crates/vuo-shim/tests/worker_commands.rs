//! Worker commands end to end, against a socket that plays Miniflux.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use vuo_core::api::TransportConfig;
use vuo_core::redact::ApiToken;
use vuo_shim::context::{Notice, SyncSignal};
use vuo_shim::worker::{Command, Event, Worker, WorkerAccount};

const HANG_GUARD: Duration = Duration::from_secs(20);

fn answer(stream: TcpStream, body_for: &dyn Fn(&str) -> String) {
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
    let path = first.split(' ').nth(1).unwrap_or_default();
    let body = body_for(path.split('?').next().unwrap_or_default());
    write!(
        reader.into_inner(),
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn miniflux(body_for: impl Fn(&str) -> String + Send + 'static) -> url::Url {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), &body_for);
        }
    });
    origin.parse().unwrap()
}

struct Rig {
    worker: Worker,
    signal: Arc<SyncSignal>,
    events: mpsc::Receiver<Event>,
    _dir: tempfile::TempDir,
}

fn rig(server: url::Url) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let signal = Arc::new(SyncSignal::default());
    let (tx, events) = mpsc::channel();
    let worker = Worker::spawn(Arc::clone(&signal), move |event| {
        tx.send(event).ok();
    });
    assert!(worker.send(Command::Configure(Box::new(WorkerAccount {
        database: dir.path().join("vuo.sqlite"),
        server,
        token: ApiToken::new("k"),
        transport: TransportConfig::default(),
    }))));
    Rig {
        worker,
        signal,
        events,
        _dir: dir,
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
