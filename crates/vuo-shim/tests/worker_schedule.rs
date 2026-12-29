#![allow(
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vuo_core::api::TransportConfig;
use vuo_core::db::outbox::{self, DesiredValue};
use vuo_core::db::Database;
use vuo_core::model::EntryId;
use vuo_core::net::Network;
use vuo_core::redact::ApiToken;
use vuo_shim::context::SyncSignal;
use vuo_shim::worker::{Command, DueWork, Event, Worker, WorkerAccount};

const HANG_GUARD: Duration = Duration::from_secs(20);
const SOON: Duration = Duration::from_secs(10);
const HOUR: Duration = Duration::from_secs(3600);

struct Rig {
    worker: Worker,
    signal: Arc<SyncSignal>,
    events: mpsc::Receiver<(Event, bool)>,
    stamp: PathBuf,
    _dir: tempfile::TempDir,
}

fn hourly_account_just_synced() -> Rig {
    hourly_account_in(tempfile::tempdir().unwrap(), Network::Offline)
}

fn hourly_account_in(dir: tempfile::TempDir, network: Network) -> Rig {
    let stamp = dir.path().join("last-sync");
    std::fs::write(&stamp, seconds_now().to_string()).unwrap();
    let (tx, events) = mpsc::channel();
    let signal = Arc::new(SyncSignal::default());
    let spinner = Arc::clone(&signal);
    let log = move |event| {
        tx.send((event, spinner.is_running())).ok();
    };
    let worker = Worker::spawn_on(Arc::clone(&signal), log, move || network);
    assert!(worker.send(Command::SetSyncInterval { minutes: Some(60) }));
    let rig = Rig {
        worker,
        signal,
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
    fn next_event(&self) -> Event {
        self.events.recv_timeout(SOON + HANG_GUARD).unwrap().0
    }

    fn last_synced_yesterday(&self) {
        std::fs::write(&self.stamp, (seconds_now() - 86_400).to_string()).unwrap();
    }

    fn last_synced_now(&self) {
        std::fs::write(&self.stamp, seconds_now().to_string()).unwrap();
    }

    fn next_sync_after_coming_to_the_front(&self) -> Option<Duration> {
        assert!(self.worker.send(Command::CameToFront));
        match self.next_event() {
            Event::CameToFront { next_sync_in, .. } => next_sync_in,
            other => panic!("no schedule: {other:?}"),
        }
    }

    fn sync_fails(&self) {
        assert!(self.worker.send(Command::Sync));
        for wanted in ["SyncStarted", "SyncFailed"] {
            let event = self.next_event();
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

#[test]
fn work_that_falls_due_offline_stays_due_and_is_looked_at_again_on_opening() {
    let rig = hourly_account_just_synced();
    rig.last_synced_yesterday();
    assert!(rig.worker.send(Command::FlushOutbox));
    assert!(rig
        .worker
        .send(Command::SetSyncInterval { minutes: Some(60) }));

    let refused = rig.next_event();
    let Event::AutomaticWorkRefused {
        work,
        marks_waiting,
        retry_in,
    } = refused
    else {
        panic!("offline, yet {refused:?}");
    };
    assert_eq!(work, Some(DueWork::Sync));
    assert!(marks_waiting, "the marks are still to be sent");
    assert!(retry_in <= SOON * 6, "looks again only in {retry_in:?}");

    rig.last_synced_now();
    assert!(rig.worker.send(Command::CameToFront));
    let opened = rig.next_event();
    let Event::CameToFront {
        next_sync_in: Some(sync),
        flush_in: Some(flush),
    } = opened
    else {
        panic!("nothing is due any more: {opened:?}");
    };
    assert!(sync <= retry_in, "the refused sync is {sync:?} away");
    assert!(flush <= SOON, "the marks are {flush:?} away");

    let refused_again = rig.next_event();
    assert!(
        matches!(
            refused_again,
            Event::AutomaticWorkRefused { work: Some(DueWork::Flush), retry_in: again, .. }
                if again == retry_in
        ),
        "opening Vuo starts the waits over: {refused_again:?}"
    );
}

#[test]
fn a_sync_that_falls_due_by_itself_shows_the_spinner_and_ends_it() {
    let rig = hourly_account_in(tempfile::tempdir().unwrap(), Network::Wifi);
    rig.last_synced_yesterday();
    assert!(rig
        .worker
        .send(Command::SetSyncInterval { minutes: Some(60) }));

    let (started, spinning) = rig.events.recv_timeout(SOON + HANG_GUARD).unwrap();
    assert!(matches!(started, Event::SyncStarted), "{started:?}");
    assert!(spinning, "a sync runs and no list says so");

    let failed = rig.next_event();
    assert!(matches!(failed, Event::SyncFailed { .. }), "{failed:?}");
    rig.next_sync_after_coming_to_the_front();
    assert!(!rig.signal.is_running(), "the sync is over");
}

#[test]
fn marks_left_from_last_time_are_sent_soon_after_starting() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(&dir.path().join("vuo.sqlite")).unwrap();
    db.with_tx(|tx| outbox::queue(tx, EntryId(1), DesiredValue::Starred(true), 1))
        .unwrap();
    let rig = hourly_account_in(dir, Network::Offline);

    assert!(rig.worker.send(Command::CameToFront));
    let started = rig.next_event();
    assert!(
        matches!(started, Event::CameToFront { flush_in: Some(flush), .. } if flush <= SOON),
        "{started:?}"
    );
}
