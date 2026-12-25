//! Opening the app tells the worker, which then syncs if one is overdue.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{mpsc, Mutex};
use std::time::Duration;

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_shim::worker::{save_account, Account, AppPaths};

const HANG_GUARD: Duration = Duration::from_secs(20);

const PROBE_QML: &str = r"
    import QtQuick 2.6
    Item {
        Loader { id: loader }
        function open(url) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            loader.item._active = false
            return 'ok'
        }
        function show(unused) {
            loader.item._active = true
            return 'ok'
        }
    }
";

struct Lines(mpsc::Sender<String>);

impl std::io::Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(String::from_utf8_lossy(bytes).into_owned())
            .ok();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn log_lines() -> mpsc::Receiver<String> {
    let (tx, lines) = mpsc::channel();
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Mutex::new(Lines(tx)))
        .init();
    lines
}

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repository root")
        .to_path_buf()
}

fn engine() -> QmlEngine {
    vuo_shim::register_qml_types();
    let mut engine = QmlEngine::new();
    assert!(
        vuo_shim::translations::install(&repo_root().join("translations").to_string_lossy()),
        "English catalogue"
    );
    engine.add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    engine
}

fn call(engine: &mut QmlEngine, name: &str) -> String {
    let url = format!(
        "file://{}",
        repo_root().join("qml/harbour-vuo.qml").display()
    );
    let result = engine.invoke_method(name.into(), &[QVariant::from(QString::from(url))]);
    QString::from_qvariant(result)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

#[test]
fn opening_the_app_after_a_long_sleep_brings_the_overdue_sync_forward() {
    let lines = log_lines();
    let dir = tempfile::tempdir().expect("tempdir");
    let paths = AppPaths::under(dir.path().join("harbour-vuo"));
    save_account(
        &paths.account,
        &Account {
            server_url: "http://127.0.0.1:9/".to_owned(),
            token: "k".to_owned(),
            ..Account::default()
        },
    )
    .expect("account");
    vuo_shim::worker::record_sync_time(&paths.last_sync);
    vuo_shim::context::refresh(&paths).expect("context");
    let mut engine = engine();
    assert_eq!(call(&mut engine, "open"), "ok");
    std::fs::write(&paths.last_sync, "1\n").expect("an old stamp");

    assert_eq!(call(&mut engine, "show"), "ok");

    let schedule = std::iter::from_fn(|| lines.recv_timeout(HANG_GUARD).ok())
        .find(|line| line.contains("the app came to the front"))
        .expect("the worker heard of it");
    let secs: f64 = schedule
        .split_once("next_sync_in=Some(")
        .and_then(|(_, rest)| rest.split_once("s)"))
        .and_then(|(secs, _)| secs.parse().ok())
        .unwrap_or_else(|| panic!("seconds to go in: {schedule}"));
    assert!(secs <= 10.0, "{schedule}");
}
