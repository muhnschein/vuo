//! Failed connection test: setup and settings pages say what to do.
//!
//! Real pages, real `Settings` object and context; worker's answer posted by
//! test, picked up by page's own poll. Silica stubbed: words checked, not looks.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};
use vuo_shim::context::{self, Notice};
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    Item {
        Loader { id: loader }
        function find(node, matches) {
            if (!node) { return null }
            if (matches(node)) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = find(kids[i], matches)
                if (hit) { return hit }
            }
            return null
        }
        function poll(url) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            var settings = find(loader.item, function(o) {
                return o.connectionTested !== undefined
            })
            var label = find(loader.item, function(o) { return o.objectName === 'testResult' })
            if (!settings || !label) { return 'missing' }
            if (!settings.pollNotice()) { return 'nothing-to-say' }
            return label.visible ? label.text : 'hidden'
        }
    }
";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn context_that_never_syncs(dir: &tempfile::TempDir) -> std::rc::Rc<context::AppContext> {
    let paths = AppPaths::under(dir.path().to_path_buf());
    let account = Account {
        server_url: "http://127.0.0.1:9/".to_owned(),
        token: "t".to_owned(),
        sync_interval_index: 0,
        ..Account::default()
    };
    save_account(&paths.account, &account).expect("account file");
    context::refresh(&paths).expect("context")
}

#[test]
fn both_pages_say_what_a_failed_connection_test_means() {
    let dir = tempfile::tempdir().expect("tempdir");
    let ctx = context_that_never_syncs(&dir);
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

    for page in ["SetupDialog", "SettingsPage"] {
        let url = format!(
            "file://{}",
            repo_root().join(format!("qml/pages/{page}.qml")).display()
        );
        let mut answer = |ok: bool, message: &str| {
            ctx.signal_handle().post(Notice::ConnectionTested {
                test: 0,
                ok,
                message: message.to_owned(),
                old_version: None,
            });
            let said =
                engine.invoke_method("poll".into(), &[QVariant::from(QString::from(url.clone()))]);
            QString::from_qvariant(said).map(|text| text.to_string())
        };
        assert_eq!(
            answer(false, "key|").as_deref(),
            Some("Test failed: The server rejected the API key."),
            "{page}"
        );
        assert_eq!(
            answer(false, "proxy|").as_deref(),
            Some(
                "Test failed: The request was refused before it reached Miniflux. \
                 Check the proxy in front of your server."
            ),
            "{page}"
        );
        assert_eq!(
            answer(false, "timed out").as_deref(),
            Some("Test failed: timed out"),
            "{page}"
        );
        assert_eq!(
            answer(true, "alice").as_deref(),
            Some("Connected as alice"),
            "{page}"
        );
    }
}
