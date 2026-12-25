//! Setup and settings page while a connection test runs.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    Item {
        Loader { id: loader }
        function find(node, test) {
            if (!node) { return null }
            if (test(node)) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = find(kids[i], test)
                if (hit) { return hit }
            }
            return null
        }
        function field(label) {
            return find(loader.item, function(n) { return n.label === label })
        }
        function button() {
            return find(loader.item, function(n) { return n.text === "Test connection" })
        }
        function state() {
            var busy = find(loader.item, function(n) {
                return ('' + n).indexOf("BusyIndicator") === 0
            })
            var failed = find(loader.item, function(n) {
                return ('' + n.text).indexOf("Test failed") === 0 && n.visible
            })
            return (button().enabled ? 'ready' : 'waiting')
                 + (busy.running ? ' busy' : '')
                 + (failed ? ' failed' : '')
        }
        function open(url) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            field("Server address").text = "http://127.0.0.1:9/"
            field("API key").text = "k"
            return state()
        }
        function test() {
            button().clicked()
            return state()
        }
        function retype(label) {
            field(label).text += "1"
            return state()
        }
        function poll() {
            find(loader.item, function(n) { return n.interval === 400 }).triggered()
            return state()
        }
    }
"#;

const TEST: &str = "a_running_connection_test_shows_and_ends_with_an_answer_or_an_edit";
const CHILD: &str = "VUO_CONNECTION_TEST_CHILD";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

#[test]
fn a_running_connection_test_shows_and_ends_with_an_answer_or_an_edit() {
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", TEST])
            .env(CHILD, "1")
            .env("XDG_DATA_HOME", dir.path())
            .status()
            .expect("child");
        assert!(status.success());
        return;
    }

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

    let mut call = |name: &str, argument: &str| {
        let arguments = [QVariant::from(QString::from(argument))];
        let arguments: &[QVariant] = if argument.is_empty() { &[] } else { &arguments };
        QString::from_qvariant(engine.invoke_method(name.into(), arguments))
            .map(|value| value.to_string())
            .unwrap_or_default()
    };

    for page in ["SetupDialog.qml", "SettingsPage.qml"] {
        let url = format!(
            "file://{}",
            repo_root().join("qml/pages").join(page).display()
        );
        assert_eq!(call("open", &url), "ready", "{page}");

        for label in ["Server address", "API key"] {
            assert_eq!(call("test", ""), "waiting busy", "{page}");
            assert_eq!(
                call("retype", label),
                "ready",
                "{page}: a corrected {label} can be tested at once"
            );
        }

        assert_eq!(call("test", ""), "waiting busy", "{page}");
        let asked = std::time::Instant::now();
        let mut state = String::from("waiting busy");
        while state == "waiting busy" {
            assert!(
                asked.elapsed() < std::time::Duration::from_secs(20),
                "{page}: the test never ends"
            );
            std::thread::yield_now();
            state = call("poll", "");
        }
        assert_eq!(state, "ready failed", "{page}");
        assert_eq!(
            call("retype", "Server address"),
            "ready",
            "{page}: the answer goes with the address it was for"
        );
    }
}
