//! "Select all" takes the whole list, not the rows loaded of it.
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

use vuo_core::db::{outbox, Database};
use vuo_core::model::EntryId;
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    import Vuo 1.0
    Item {
        width: 540; height: 960
        property int recounts: 0
        EntryModel { id: entries; onCountChanged: recounts++ }
        property QtObject pageStack: QtObject { function pop() {} }
        Loader { id: loader; width: 540; height: 960 }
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
        function open(url, kind) {
            loader.source = ""
            entries.setScope(kind, kind === 3 ? 1 : 0)
            loader.setSource(url, { entryModel: entries, scopeKind: kind,
                                    selecting: true, width: 540, height: 960 })
            return loader.status === Loader.Ready ? 'ok' : 'load-failed'
        }
        function menuItem(text) {
            return find(loader.item, function(n) {
                return n.text === text && n.clicked !== undefined
            })
        }
        function state() {
            return loader.item.selectedCount + ' of ' + entries.count + ' rows, '
                   + (menuItem("Select all") ? 'can select' : '')
                   + (menuItem("Deselect all") ? 'can deselect' : '')
        }
        function pick(text) {
            var item = menuItem(text)
            if (!item) { return 'no ' + text }
            item.clicked()
            return state()
        }
        function recountsOf(text) {
            var before = recounts
            pick(text)
            return (recounts - before) + ' recounts'
        }
        function toggle(id) { loader.item.toggleSelected(id); return state() }
        function unstar(row) { entries.setStarred(row, false); return state() }
        function setRead(row) { entries.setRead(row, true); return state() }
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
            "INSERT INTO feeds (id, title) VALUES (1, 'Busy'), (2, 'Other');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
             INSERT INTO entries (id, feed_id, status, title, published_at)
             SELECT i, 1, iif(i > 30, 'unread', 'read'), 'e', i FROM n;
             INSERT INTO entries (id, feed_id, status, title, published_at)
             VALUES (500, 2, 'unread', 'elsewhere', 500);
             UPDATE entries SET starred = 1 WHERE id IN (31, 500);",
        )?)
    })
    .expect("seed");
    vuo_shim::context::refresh(&paths).expect("context");
}

fn waiting_and_unread() -> (Vec<i64>, i64) {
    let ctx = vuo_shim::context::current().expect("context");
    ctx.read(|db| {
        let mut ids: Vec<i64> = outbox::pending(db.conn())
            .expect("outbox")
            .iter()
            .filter(|mark| matches!(mark.value, outbox::DesiredValue::Status(_)))
            .map(|mark| mark.entry_id)
            .map(EntryId::get)
            .collect();
        ids.sort_unstable();
        let unread = vuo_core::db::store::unread_count(db.conn()).expect("count");
        (ids, unread)
    })
    .expect("the mirror")
}

#[test]
fn select_all_takes_the_articles_not_loaded_yet_too() {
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
    let pick = |text: &str| [QVariant::from(QString::from(text))];

    assert_eq!(call("open", &[url(), 0.into()]), "ok");
    assert_eq!(call("setRead", &[0.into()]), "0 of 150 rows, can select");
    assert_eq!(
        call("pick", &pick("Select all")),
        "371 of 150 rows, can deselect",
        "370 unread, and the read one still on screen"
    );
    assert_eq!(
        call("toggle", &[500.into()]),
        "370 of 150 rows, can select",
        "one missing: all of them can be picked again"
    );

    assert_eq!(call("open", &[url(), 1.into()]), "ok");
    assert_eq!(call("unstar", &[0.into()]), "0 of 2 rows, can select");
    assert_eq!(
        call("pick", &pick("Select all")),
        "2 of 2 rows, can deselect",
        "Favourites too keeps a row on screen that no longer belongs"
    );

    assert_eq!(call("open", &[url(), 3.into()]), "ok");
    assert_eq!(
        call("pick", &pick("Select all")),
        "400 of 150 rows, can deselect"
    );
    assert_eq!(
        call("pick", &pick("Deselect all")),
        "0 of 150 rows, can select"
    );

    call("pick", &pick("Select all"));
    assert_eq!(
        call("recountsOf", &pick("Mark as read")),
        "1 recounts",
        "one count of the list, not one for each row on screen"
    );
    assert_eq!(
        waiting_and_unread(),
        ((31..=400).chain([500]).collect(), 0),
        "articles read before are not sent to the server again"
    );
}
