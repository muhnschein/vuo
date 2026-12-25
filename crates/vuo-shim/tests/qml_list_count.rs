//! Number above a list counts the list, not the rows loaded of it.
//!
//! Real list over real model and mirror. Run under `QT_QPA_PLATFORM=offscreen`;
//! `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_core::db::Database;
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    import Vuo 1.0
    Item {
        width: 540; height: 960
        Item { id: host; property int status: 0; property bool isLandscape: false }
        Item { id: headingHost; width: 540 }
        EntryModel { id: entries }
        Loader { id: loader; width: 540; height: 960 }
        function find(node, name) {
            if (!node) { return null }
            if (node.objectName === name) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = find(kids[i], name)
                if (hit) { return hit }
            }
            return null
        }
        function open(url, kind, tabs) {
            loader.source = ""
            entries.setScope(kind, kind === 3 ? 1 : 0)
            loader.setSource(url, { entryModel: entries, scopeKind: kind, hostPage: host,
                                    headingHost: headingHost, searching: kind === 5,
                                    showScopeTabs: tabs, width: 540, height: 960 })
            return loader.status === Loader.Ready ? 'ok' : 'load-failed'
        }
        function search(text) { loader.item.search(text); return 'ok' }
        function settled() { entries.pollSearch(); return '' + !entries.searchPending }
        function poll() { return '' + entries.pollSync() }
        function heading() {
            return find(loader.item.headerItem, 'listTitle').description + ', '
                   + entries.count + ' rows'
        }
        function searchHeading() {
            return find(loader.item.searchHeading, 'searchTitle').description + ', '
                   + entries.count + ' rows'
        }
    }
"#;

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn mirror(dir: &tempfile::TempDir) {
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
    let mut db = Database::open(&paths.database).expect("mirror");
    db.with_tx(|tx| {
        Ok(tx.execute_batch(
            "INSERT INTO feeds (id, title) VALUES (1, 'Harbour'), (2, 'Other');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
             INSERT INTO entries (id, feed_id, status, title, content, published_at)
             SELECT i, 1, 'unread', iif(i > 20, 'harbour', 'entry'),
                    iif(i > 10, '', '<p>harbour</p>'), i FROM n;
             INSERT INTO entries (id, feed_id, status, title, published_at)
             VALUES (500, 2, 'unread', 'elsewhere', 500);",
        )?)
    })
    .expect("seed");
    vuo_shim::context::refresh(&paths).expect("context");
}

#[test]
fn the_number_above_a_list_counts_articles_not_loaded_rows() {
    let dir = tempfile::tempdir().expect("tempdir");
    mirror(&dir);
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
    let url = || {
        let list = repo_root().join("qml/components/EntryListView.qml");
        QVariant::from(QString::from(format!("file://{}", list.display())))
    };

    assert_eq!(call("open", &[url(), 3.into(), false.into()]), "ok");
    assert_eq!(call("heading", &[]), "400 articles, 150 rows");

    let ctx = vuo_shim::context::current().expect("context");
    ctx.write(|db| {
        db.with_tx(|tx| {
            Ok(tx.execute_batch(
                "INSERT INTO entries (id, feed_id, status, title, published_at)
                 VALUES (401, 1, 'unread', 'new', 401)",
            )?)
        })
    })
    .expect("the mirror")
    .expect("an arrival");
    ctx.signal().bump();
    assert_eq!(call("poll", &[]), "true");
    assert!(
        call("heading", &[]).starts_with("401 articles, "),
        "a sync's articles are counted as they arrive"
    );

    assert_eq!(call("open", &[url(), 0.into(), true.into()]), "ok");
    assert_eq!(
        call("heading", &[]),
        ", 150 rows",
        "a tab has no heading to count for"
    );

    assert_eq!(call("open", &[url(), 5.into(), false.into()]), "ok");
    call("search", &[QString::from("harbour").into()]);
    let hang = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while call("settled", &[]) != "true" {
        assert!(
            std::time::Instant::now() < hang,
            "the search thread answers"
        );
        std::thread::yield_now();
    }
    assert_eq!(
        call("searchHeading", &[]),
        "390 articles, 11 rows",
        "380 titles and 10 texts match; rows are five of each, and the feed"
    );
}
