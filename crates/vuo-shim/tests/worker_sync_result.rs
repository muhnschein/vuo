//! Worker keeps how the last sync ended, for every list to show.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vuo_core::api::TransportConfig;
use vuo_core::redact::ApiToken;
use vuo_shim::context::SyncSignal;
use vuo_shim::worker::{Command, Event, Worker, WorkerAccount};

const HANG_GUARD: Duration = Duration::from_secs(30);

fn answer(mut stream: TcpStream, down: bool) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let request = lines.next().unwrap().unwrap();
    while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
    let path = request.split([' ', '?']).nth(1).unwrap();
    let body = match path {
        "/v1/version" => r#"{"version":"2.3.3"}"#,
        "/v1/entries" => r#"{"total":0,"entries":[]}"#,
        "/v1/entries/ids" => r#"{"total":0,"entry_ids":[]}"#,
        "/v1/feeds/counters" => r#"{"reads":{},"unreads":{}}"#,
        "/v1/categories" | "/v1/feeds" => "[]",
        other => panic!("not part of a sync: {other}"),
    };
    let status = if down { "503 Down" } else { "200 OK" };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
         Date: Fri, 02 Jan 2026 03:04:05 GMT\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
}

fn miniflux(down: Arc<AtomicBool>) -> url::Url {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), down.load(Ordering::SeqCst));
        }
    });
    format!("http://127.0.0.1:{port}/").parse().unwrap()
}

#[test]
fn a_sync_that_works_ends_the_failure_of_the_one_before() {
    let dir = tempfile::tempdir().unwrap();
    let down = Arc::new(AtomicBool::new(true));
    let signal = Arc::new(SyncSignal::default());
    let (tx, events) = mpsc::channel();
    let worker = Worker::spawn(Arc::clone(&signal), move |event| {
        tx.send(event).ok();
    });
    assert!(worker.send(Command::Configure(Box::new(WorkerAccount {
        database: dir.path().join("vuo.sqlite"),
        server: miniflux(Arc::clone(&down)),
        token: ApiToken::new("k"),
        transport: TransportConfig::default(),
    }))));
    let sync = || {
        assert!(worker.send(Command::Sync));
        assert!(matches!(
            events.recv_timeout(HANG_GUARD),
            Ok(Event::SyncStarted)
        ));
        events.recv_timeout(HANG_GUARD).unwrap()
    };

    let ended = sync();
    assert!(matches!(ended, Event::SyncFailed { .. }), "{ended:?}");
    let failed = signal.last_sync_after(0).unwrap();
    assert!(failed.failure.is_some());

    down.store(false, Ordering::SeqCst);
    let ended = sync();
    assert!(matches!(ended, Event::SyncFinished { .. }), "{ended:?}");
    let recovered = signal.last_sync_after(failed.serial).unwrap();
    assert_eq!(recovered.failure, None);

    sync();
    assert_eq!(
        signal.last_sync_after(recovered.serial),
        None,
        "nothing new to tell"
    );
}
