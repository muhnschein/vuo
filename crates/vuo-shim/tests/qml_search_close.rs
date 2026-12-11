//! Search list hands its query back when it goes.
//!
//! App-level search model outlives search page; query left in it rescans
//! mirror on every later generation bump. Closed search list must leave it
//! empty; other lists sharing a model must not touch its query.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r#"
    import QtQuick 2.0
    Item {
        ListModel {
            id: fake
            property bool ready: true
            property bool syncing: false
            property int titleMatches: 0
            property int feedMatches: 0
            property int textMatches: 0
            property int titleShown: 0
            property int feedShown: 0
            property int textShown: 0
            property int titleNextLoad: 0
            property int feedNextLoad: 0
            property int textNextLoad: 0
            function loadMoreIn(kind) {}
            property string searched: ""
            function setSearch(text) { searched = text }
            function setSearchFilter(feed, unread, favourite, since) {}
            function setScope(kind, id) {}
            function requestSync() {}
        }
        id: probe
        property bool gone: false
        function itemGone() { gone = true; Qt.quit() }
        Item {
            id: host
            property int status: 0
        }
        Loader { id: loader }
        Timer {
            id: hangGuard
            interval: 10000
            onTriggered: Qt.quit()
        }
        function findAll(node, name, out) {
            if (!node) { return out }
            if (node.objectName === name) { out.push(node) }
            if (node.searchHeading) { findAll(node.searchHeading, name, out) }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) { findAll(kids[i], name, out) }
            return out
        }
        function load(url, searching) {
            loader.source = ""
            loader.setSource(url, { width: 540, height: 960, searching: searching,
                                    entryModel: fake, hostPage: host })
            return loader.status === Loader.Ready ? 'ok' : 'load-failed'
        }
        function search(text) {
            loader.item.searchText = text
            findAll(loader.item, 'searchDelay', [])[0].triggered()
            return fake.searched
        }
        function setSearched(text) { fake.searched = text; return fake.searched }
        function unload() {
            gone = false
            Qt.createQmlObject('import QtQuick 2.0; QtObject { '
                               + 'Component.onDestruction: probe.itemGone() }',
                               loader.item)
            hangGuard.start()
            loader.source = ""
            return gone ? 'gone' : 'pending'
        }
        function searched() { hangGuard.stop(); return gone + '|' + fake.searched }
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
fn a_closed_search_list_leaves_its_model_without_a_query_and_other_lists_leave_it_alone() {
    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    let url = QString::from(format!(
        "file://{}",
        repo_root()
            .join("qml/components/EntryListView.qml")
            .display()
    ));

    macro_rules! call {
        ($name:expr $(, $arg:expr)*) => {{
            let result = engine.invoke_method(
                $name.into(),
                &[$(QVariant::from($arg)),*],
            );
            QString::from_qvariant(result)
                .map(|value| value.to_string())
                .unwrap_or_default()
        }};
    }

    assert_eq!(call!("load", url.clone(), true), "ok");
    assert_eq!(
        call!("search", QString::from("harbour")),
        "harbour",
        "the search list hands its query to the model"
    );
    if call!("unload") == "pending" {
        engine.exec();
    }
    assert_eq!(
        call!("searched"),
        "true|",
        "closed, the search list leaves the model without a query: nothing left to rescan"
    );

    assert_eq!(call!("load", url, false), "ok");
    assert_eq!(call!("setSearched", QString::from("kept")), "kept");
    if call!("unload") == "pending" {
        engine.exec();
    }
    assert_eq!(
        call!("searched"),
        "true|kept",
        "a list that is not searching leaves the model's query alone"
    );
}
