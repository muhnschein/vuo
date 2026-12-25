//! Reading the attached website page counts towards marking the article read.
//!
//! `Qt.application.active` turns true only with a window shown, and offscreen
//! platform has no OpenGL: test runs in child process with software renderer.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QMetaType, QQuickView, QString, QVariant};
use vuo_core::db::Database;
use vuo_shim::worker::{save_account, Account, AppPaths};

const CHILD_VAR: &str = "VUO_SITE_COUNTS_CHILD";

const PROBE_JS: &str = ".pragma library\nvar target = null\n";

const VIEW_QML: &str = r#"
    import QtQuick 2.6
    import "probe.js" as Probe
    Item {
        id: root
        width: 540; height: 960
        Loader { id: loader; anchors.fill: parent }
        Item {
            id: stack
            property Item site: Item { property int status: 0 }
            function pushAttached(url, props) { return site }
        }
        function open(url) {
            loader.setSource(url, { entryId: 7, pageStack: stack, status: 2 })
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            loader.item.status = 1
            loader.item.status = 2
            return counting()
        }
        function swipeToSite() {
            loader.item.status = 0
            stack.site.status = 2
            return counting()
        }
        function backToArticle() {
            stack.site.status = 0
            loader.item.status = 2
            return counting()
        }
        function leave() {
            loader.item.status = 0
            return counting()
        }
        function counting() {
            for (var i = 0; i < loader.item.data.length; i++) {
                var timer = loader.item.data[i]
                if (timer.interval === 5000) { return timer.running ? 'counting' : 'stopped' }
            }
            return 'no-timer'
        }
        Component.onCompleted: Probe.target = root
        Connections {
            target: Qt.application
            onActiveChanged: if (Qt.application.active) { Qt.quit() }
        }
        Timer { interval: 10000; running: true; onTriggered: Qt.quit() }
    }
"#;

const ROOT_QML: &str = r#"
    import QtQuick 2.6
    import "probe.js" as Probe
    QtObject {
        function open(url) { return Probe.target.open(url) }
        function swipeToSite() { return Probe.target.swipeToSite() }
        function backToArticle() { return Probe.target.backToArticle() }
        function leave() { return Probe.target.leave() }
    }
"#;

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

#[test]
fn an_article_read_on_its_website_is_marked_read_too() {
    if std::env::var_os(CHILD_VAR).is_none() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "an_article_read_on_its_website_is_marked_read_too",
                "--nocapture",
            ])
            .env(CHILD_VAR, "1")
            .env("QT_QPA_PLATFORM", "offscreen")
            .env("QT_QUICK_BACKEND", "software")
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        return;
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let paths = AppPaths::under(dir.path().join("harbour-vuo"));
    save_account(
        &paths.account,
        &Account {
            server_url: "http://127.0.0.1:9/".to_owned(),
            token: "k".to_owned(),
            sync_interval_index: 0,
            ..Account::default()
        },
    )
    .expect("account");
    Database::open(&paths.database)
        .expect("mirror")
        .with_tx(|tx| {
            Ok(tx.execute_batch(
                "INSERT INTO feeds (id, title) VALUES (1, 'Links');
                 INSERT INTO entries (id, feed_id, status, title, url)
                 VALUES (7, 1, 'unread', 'e', 'https://example.org/a');",
            )?)
        })
        .expect("seed");
    vuo_shim::context::refresh(&paths).expect("context");
    vuo_shim::register_qml_types();
    std::fs::write(dir.path().join("probe.js"), PROBE_JS).unwrap();
    std::fs::write(dir.path().join("View.qml"), VIEW_QML).unwrap();
    std::fs::write(dir.path().join("Root.qml"), ROOT_QML).unwrap();

    let mut view = QQuickView::new();
    view.engine().add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    view.set_source(QString::from(format!(
        "file://{}",
        dir.path().join("View.qml").display()
    )));
    view.show();
    view.engine().load_file(QString::from(
        dir.path().join("Root.qml").to_string_lossy().into_owned(),
    ));
    view.engine().exec();
    let url = format!(
        "file://{}",
        repo_root().join("qml/pages/ArticlePage.qml").display()
    );
    let opened = view
        .engine()
        .invoke_method("open".into(), &[QVariant::from(QString::from(url))]);
    assert_eq!(
        QString::from_qvariant(opened).unwrap().to_string(),
        "counting"
    );
    for (step, expected, why) in [
        (
            "swipeToSite",
            "counting",
            "the reader is still on this article",
        ),
        ("backToArticle", "counting", "and back on its text"),
        ("leave", "stopped", "neither page is on screen"),
    ] {
        let seen = view.engine().invoke_method(step.into(), &[]);
        assert_eq!(
            QString::from_qvariant(seen).unwrap().to_string(),
            expected,
            "{why}"
        );
    }
}
