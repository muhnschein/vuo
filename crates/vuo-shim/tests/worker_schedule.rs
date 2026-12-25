//! When the worker syncs by itself.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vuo_core::api::TransportConfig;
use vuo_core::redact::ApiToken;
use vuo_shim::context::SyncSignal;
use vuo_shim::worker::{Command, Event, Worker, WorkerAccount};

const HANG_GUARD: Duration = Duration::from_secs(20);
const SOON: Duration = Duration::from_secs(10);
const HOUR: Duration = Duration::from_secs(3600);

struct Rig {
    worker: Worker,
    events: mpsc::Receiver<Event>,
    stamp: PathBuf,
    _dir: tempfile::TempDir,
}

fn hourly_account_just_synced() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let stamp = dir.path().join("last-sync");
    std::fs::write(&stamp, seconds_now().to_string()).unwrap();
    let (tx, events) = mpsc::channel();
    let worker = Worker::spawn(Arc::new(SyncSignal::default()), move |event| {
        tx.send(event).ok();
    });
    assert!(worker.send(Command::SetSyncInterval { minutes: Some(60) }));
    let rig = Rig {
        worker,
        events,
        stamp,
        _dir: dir,
    };
    let account = WorkerAccount {
        database: rig.stamp.with_file_name("vuo.sqlite"),
        server: "http://127.0.0.1:9/".parse().unwrap(),
        token: ApiToken::new("k"),
        transport: TransportConfig::default(),
    };
    assert!(rig.worker.send(Command::Configure(Box::new(account))));
    rig
}

fn seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

impl Rig {
    fn last_synced_yesterday(&self) {
        std::fs::write(&self.stamp, (seconds_now() - 86_400).to_string()).unwrap();
    }

    fn last_synced_now(&self) {
        std::fs::write(&self.stamp, seconds_now().to_string()).unwrap();
    }

    fn next_sync_after_coming_to_the_front(&self) -> Option<Duration> {
        assert!(self.worker.send(Command::CameToFront));
        match self.events.recv_timeout(HANG_GUARD) {
            Ok(Event::CameToFront { next_sync_in }) => next_sync_in,
            other => panic!("no schedule: {other:?}"),
        }
    }

    fn sync_fails(&self) {
        assert!(self.worker.send(Command::Sync));
        for wanted in ["SyncStarted", "SyncFailed"] {
            let event = self.events.recv_timeout(HANG_GUARD).unwrap();
            assert!(format!("{event:?}").starts_with(wanted), "{event:?}");
        }
    }
}

#[test]
fn a_sync_that_fell_due_while_the_phone_slept_starts_soon_after_opening() {
    let rig = hourly_account_just_synced();
    let fresh = rig.next_sync_after_coming_to_the_front().unwrap();
    assert!(fresh > HOUR / 2, "not due yet, still {fresh:?}");

    rig.last_synced_yesterday();

    let overdue = rig.next_sync_after_coming_to_the_front().unwrap();
    assert!(overdue <= SOON, "a day late, and still {overdue:?} to go");
}

#[test]
fn opening_the_app_does_not_repeat_a_sync_that_just_failed() {
    let rig = hourly_account_just_synced();
    rig.last_synced_yesterday();
    rig.sync_fails();

    let next = rig.next_sync_after_coming_to_the_front().unwrap();
    assert!(next > HOUR / 2, "tried just now, and again in {next:?}");
}

#[test]
fn coming_to_the_front_never_puts_a_waiting_sync_off() {
    let rig = hourly_account_just_synced();
    rig.last_synced_yesterday();
    let waiting = rig.next_sync_after_coming_to_the_front().unwrap();
    rig.last_synced_now();

    let next = rig.next_sync_after_coming_to_the_front().unwrap();
    assert!(next <= waiting, "{waiting:?} to go, then {next:?}");
}

#[test]
fn manual_only_stays_manual_when_the_app_comes_to_the_front() {
    let rig = hourly_account_just_synced();
    rig.last_synced_yesterday();
    assert!(rig.worker.send(Command::SetSyncInterval { minutes: None }));

    assert_eq!(rig.next_sync_after_coming_to_the_front(), None);
}
