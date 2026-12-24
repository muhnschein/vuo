//! Closing Vuo while the worker talks to the server.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vuo_core::api::TransportConfig;
use vuo_core::redact::ApiToken;
use vuo_shim::context::SyncSignal;
use vuo_shim::worker::{Command, Event, Worker, WorkerAccount, CLOSING_GRACE};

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

fn read_request(stream: &TcpStream) {
    let mut lines = BufReader::new(stream).lines();
    while lines.next().unwrap().unwrap() != "" {}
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
    held.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let silence = held.read(&mut [0]).map_err(|e| e.kind());
    assert_eq!(silence, Err(ErrorKind::WouldBlock), "Vuo hung up");
    held.write_all(b"HTTP/1.1 204 No Content\r\n\r\n").unwrap();

    let heard = rig.events.recv_timeout(HANG_GUARD);
    assert!(
        matches!(heard, Ok(Event::SubscriptionChanged { ok: true, .. })),
        "a tap just before closing is lost: {heard:?}"
    );
    closed.recv_timeout(HANG_GUARD).expect("and then it ends");
}
