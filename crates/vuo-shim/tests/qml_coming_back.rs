//! List holds its place while an article is read over it.
//!
//! Real page over real model and mirror: page re-scopes on every return, as page stack
//! drives it. Probe scrolls down, reads an article, comes back, reads back what the
//! reader sees at the top edge.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_core::db::Database;
use vuo_core::model::{EntryId, EntryStatus};
use vuo_shim::worker::{apply_local_status, save_account, Account, AppPaths};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    import Sailfish.Silica 1.0
    import Vuo 1.0
    Item {
        width: 540; height: 960
        EntryModel { id: entries }
        FeedModel { id: feeds }
        Loader { id: loader; anchors.fill: parent }
        function findList(node) {
            if (!node) { return null }
            if (node.selectedIds !== undefined) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = findList(kids[i])
                if (hit) { return hit }
            }
            return null
        }
        property var list: null
        function open(url, kind) {
            loader.setSource(url, { width: 540, height: 960, model: entries,
                                    feedModel: feeds, scopeKind: kind,
                                    scopeId: kind === 3 ? 1 : 0,
                                    searching: kind === 5, status: PageStatus.Active })
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            list = findList(loader.item)
            return list ? 'ok' : 'no list'
        }
        function searchUnread(text) {
            list.searchUnread = true
            list.search(text)
            return 'ok'
        }
        function settled() {
            entries.pollSearch()
            list.forceLayout()
            return '' + !entries.searchPending
        }
        function more(kind) {
            if (kind === 5) { entries.loadMoreIn("title") } else { entries.loadMore() }
            return '' + entries.count
        }
        function scrollTo(row) {
            list.movementStarted()
            list.positionViewAtIndex(row, ListView.Beginning)
            list.forceLayout()
            return top()
        }
        function top() {
            var row = -1
            for (var y = 1; row < 0 && y < list.height; y++) {
                row = list.indexAt(10, list.contentY + y)
            }
            return entries.entryIdAt(row) + ' of ' + entries.count
        }
        function away() { loader.item.status = PageStatus.Inactive; return 'ok' }
        function poll() { return '' + entries.pollSync() }
        function back() {
            loader.item.status = PageStatus.Activating
            loader.item.status = PageStatus.Active
            list.forceLayout()
            return top()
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

struct Probe {
    engine: QmlEngine,
    _dir: tempfile::TempDir,
}

impl Probe {
    fn over(articles: u32) -> Probe {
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
        let mut db = Database::open(&paths.database).expect("mirror");
        db.with_tx(|tx| {
            tx.execute("INSERT INTO feeds (id, title) VALUES (1, 'Busy')", [])?;
            tx.execute(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                 INSERT INTO entries (id, feed_id, status, title, published_at)
                 SELECT i, 1, 'unread', 'harbour ' || i, i FROM n",
                [articles],
            )?;
            Ok(())
        })
        .expect("seed");
        vuo_shim::context::refresh(&paths).expect("context");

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
        Probe { engine, _dir: dir }
    }

    fn call(&mut self, name: &str, args: &[QVariant]) -> String {
        QString::from_qvariant(self.engine.invoke_method(name.into(), args))
            .map(|value| value.to_string())
            .unwrap_or_default()
    }

    fn open(&mut self, kind: i32) {
        let url = format!(
            "file://{}",
            repo_root().join("qml/pages/EntryListPage.qml").display()
        );
        assert_eq!(
            self.call("open", &[QString::from(url).into(), kind.into()]),
            "ok"
        );
    }

    fn settle(&mut self) {
        let hang = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while self.call("settled", &[]) != "true" {
            assert!(
                std::time::Instant::now() < hang,
                "the search thread answers"
            );
            std::thread::yield_now();
        }
    }
}

fn read_article(id: i64) {
    let ctx = vuo_shim::context::current().expect("context");
    ctx.write(|db| apply_local_status(db, EntryId(id), EntryStatus::Read))
        .expect("the mirror")
        .expect("mark read");
    ctx.signal().bump();
}

#[test]
fn a_list_is_where_it_was_after_an_article() {
    let mut probe = Probe::over(400);
    probe.open(3);
    assert_eq!(probe.call("more", &[3.into()]), "300");
    assert_eq!(probe.call("scrollTo", &[250.into()]), "150 of 300");

    probe.call("away", &[]);
    read_article(148);
    assert_eq!(probe.call("poll", &[]), "true");
    assert_eq!(
        probe.call("back", &[]),
        "150 of 300",
        "a feed: same article at the top edge, no page lost"
    );

    probe.open(5);
    probe.call("searchUnread", &[QString::from("harbour").into()]);
    probe.settle();
    assert_eq!(probe.call("more", &[5.into()]), "15");
    assert_eq!(probe.call("more", &[5.into()]), "35");
    assert_eq!(probe.call("scrollTo", &[20.into()]), "380 of 35");

    probe.call("away", &[]);
    read_article(378);
    assert_eq!(probe.call("poll", &[]), "true");
    probe.settle();
    probe.call("back", &[]);
    probe.settle();
    assert_eq!(
        probe.call("top", &[]),
        "380 of 35",
        "a search: read article leaves the Unread filter, the rest hold still"
    );
}
