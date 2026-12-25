//! "Test connection" on settings page and in setup: what result says.
//!
//! Signal fired by hand on page's own `Settings`; no worker, no server.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QObjectBox, QString, QVariant, QmlEngine};
use vuo_shim::context::{Notice, SyncSignal};
use vuo_shim::settings::Settings;

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    Item {
        property string heard: ""
        Loader { id: loader }
        Connections {
            target: polled
            onConnectionTested: heard = [ok, message, oldVersion].join('|')
        }
        function lastHeard() { return heard }
        function nodes(from) {
            var found = []
            var queue = [from]
            while (queue.length > 0) {
                var node = queue.shift()
                found.push(node)
                for (var i = 0; node.data && i < node.data.length; i++) { queue.push(node.data[i]) }
            }
            return found
        }
        function answer(url, ok, oldVersion) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            var all = nodes(loader.item)
            for (var i = 0; i < all.length; i++) {
                if (all[i].testConnection) { all[i].connectionTested(ok === 'ok', 'alice', oldVersion) }
            }
            return all.filter(function (n) {
                return n.visible && n.text && /alice|2\.3\.2/.test(n.text)
            }).map(function (n) { return n.text }).join('|')
        }
    }
"#;

const TOO_OLD: &str =
    "Vuo can send favourites only to Miniflux 2.3.2 or later. This server runs Miniflux 2.2.14.";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repository root")
        .to_path_buf()
}

#[test]
fn a_server_too_old_for_favourites_is_named_beside_the_result() {
    vuo_shim::register_qml_types();
    let root = repo_root();
    let mut engine = QmlEngine::new();
    assert!(
        vuo_shim::translations::install(&root.join("translations").to_string_lossy()),
        "English catalogue"
    );
    for dir in ["qml-stubs", "qml"] {
        engine.add_import_path(QString::from(root.join(dir).to_string_lossy().into_owned()));
    }
    let polled = QObjectBox::new(Settings::default());
    engine.set_object_property("polled".into(), polled.pinned());
    engine.load_data(QByteArray::from(PROBE_QML));

    let signal = SyncSignal::default();
    signal.post(Notice::ConnectionTested {
        test: 0,
        ok: true,
        message: "alice".to_owned(),
        old_version: Some("2.2.14".to_owned()),
    });
    assert!(polled.pinned().borrow_mut().poll_notice_from(&signal));
    let heard = QString::from_qvariant(engine.invoke_method("lastHeard".into(), &[]));
    assert_eq!(
        heard.unwrap_or_default().to_string(),
        "true|alice|2.2.14",
        "the page's poll hands on everything the worker found"
    );

    let mut answer = |page: &str, ok: &str, old_version: &str| {
        let url = format!("file://{}", root.join("qml/pages").join(page).display());
        let shown = engine.invoke_method(
            "answer".into(),
            &[url.as_str(), ok, old_version].map(|arg| QVariant::from(QString::from(arg))),
        );
        QString::from_qvariant(shown)
            .unwrap_or_default()
            .to_string()
    };

    for page in ["SettingsPage.qml", "SetupDialog.qml"] {
        assert_eq!(
            answer(page, "ok", "2.2.14"),
            format!("Connected as alice|{TOO_OLD}"),
            "{page}"
        );
        assert_eq!(answer(page, "ok", ""), "Connected as alice", "{page}");
        assert_eq!(
            answer(page, "failed", "2.2.14"),
            "Test failed: alice",
            "{page}"
        );
    }
}
