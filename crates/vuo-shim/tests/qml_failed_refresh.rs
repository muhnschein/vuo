//! Failed refresh is told each time, and only while it holds.
//!
//! Real page and app window over real model; failures come in as worker posts them.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_shim::context::Notice;
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    import Vuo 1.0
    Item {
        id: root
        width: 540; height: 960
        EntryModel { id: unread }
        Loader { id: page; anchors.fill: parent }
        Loader { id: window }
        property var cover: null
        function find(node, property) {
            if (!node) { return null }
            if (node[property] !== undefined) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = find(kids[i], property)
                if (hit) { return hit }
            }
            return null
        }
        function open(pageUrl, windowUrl) {
            page.setSource(pageUrl, { scopeModels: [unread, unread, unread],
                                      model: unread, noticeModel: unread })
            window.setSource(windowUrl)
            if (page.status !== Loader.Ready || window.status !== Loader.Ready) {
                return 'load-failed'
            }
            cover = window.item.cover.createObject(root)
            return shown()
        }
        function shown() {
            unread.pollSync()
            window.item.pollModels()
            var banner = find(page.item, 'autoHideMs')
            return 'page: ' + (banner.open ? banner.message : '-')
                   + ', cover: ' + (cover._showFailure ? 'failed' : '-')
        }
        function timedOut() {
            find(page.item, 'autoHideMs').dismiss()
            cover._showFailure = false
            return shown()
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

fn url(path: &str) -> QVariant {
    QString::from(format!("file://{}", repo_root().join(path).display())).into()
}

#[test]
fn a_failed_refresh_shows_every_time_and_not_after_one_that_worked() {
    const FAILED: &str = "page: Refresh failed: no route, cover: failed";
    const QUIET: &str = "page: -, cover: -";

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
    let ctx = vuo_shim::context::refresh(&paths).expect("context");
    let fail = || {
        ctx.signal().post(Notice::SyncFailed {
            auth: false,
            message: "no route".to_owned(),
        });
    };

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
    let mut call = |name: &str, args: &[QVariant]| {
        QString::from_qvariant(engine.invoke_method(name.into(), args))
            .map(|value| value.to_string())
            .unwrap_or_default()
    };

    assert_eq!(
        call(
            "open",
            &[
                url("qml/pages/EntryListPage.qml"),
                url("qml/harbour-vuo.qml")
            ]
        ),
        QUIET
    );

    fail();
    assert_eq!(call("shown", &[]), FAILED);
    assert_eq!(call("timedOut", &[]), QUIET);
    fail();
    assert_eq!(
        call("shown", &[]),
        FAILED,
        "failing again in the same words is told again"
    );

    ctx.signal().clear_failure();
    assert_eq!(call("shown", &[]), QUIET, "a sync that worked ends it");

    ctx.signal().post(Notice::SyncFailed {
        auth: true,
        message: String::new(),
    });
    assert_eq!(
        call("shown", &[]),
        "page: The server rejected the API key., cover: failed"
    );
}
