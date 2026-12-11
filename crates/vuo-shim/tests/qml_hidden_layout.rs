//! Lists keep their layout while hidden.
//!
//! Page stack hides page under the top one; app in background hides them all. Height
//! bound to an item's own `visible` reads effective visibility: header collapses while
//! hidden, list clamps to new top, header grows back above reader on return. Probe hides
//! list's parent and reads back every height reader would see move.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::borrow_as_ptr
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r#"
    import QtQuick 2.0
    Item {
        ListModel {
            id: fake
            property bool ready: true
            property bool syncing: false
            property bool searchBusy: false
            property bool hasMore: false
            property int titleMatches: 4
            property int feedMatches: 1
            property int textMatches: 1
            property int titleShown: 2
            property int feedShown: 1
            property int textShown: 1
            property int titleNextLoad: 10
            property int feedNextLoad: 10
            property int textNextLoad: 10
            function loadMoreIn(kind) {}
            function setSearch(text) {}
            function setSearchFilter(feed, unread, favourite, since) {}
            property bool syncErrorIsAuth: false
            property string syncError: ""
            function setScope(kind, id) {}
            function requestSync() {}
            function loadMore() {}
            ListElement {
                entryId: 1; feedId: 1; author: ""; unread: true; starred: false
                published: 0; readingTime: 3; url: ""; feedIcon: ""
                title: "Harbour at dusk"; titleStyled: "<b>Harbour</b> at dusk"
                feedName: "Daily"; feedNameStyled: "Daily"
                matchKind: "title"; excerpt: ""; unreadCount: 0
            }
            ListElement {
                entryId: 3; feedId: 1; author: ""; unread: true; starred: false
                published: 0; readingTime: 0; url: ""; feedIcon: ""
                title: "Harbour lights"; titleStyled: "<b>Harbour</b> lights"
                feedName: "Daily"; feedNameStyled: "Daily"
                matchKind: "title"; excerpt: ""; unreadCount: 0
            }
            ListElement {
                entryId: -4; feedId: 4; author: ""; unread: true; starred: false
                published: 0; readingTime: 0; url: ""; feedIcon: ""
                title: "Harbour Gazette with a name long enough to wrap beside its count"
                titleStyled: "<b>Harbour</b> Gazette with a name long enough to wrap beside its count"
                feedName: "Harbour Gazette"; feedNameStyled: ""
                matchKind: "feed"; excerpt: ""; unreadCount: 7
            }
            ListElement {
                entryId: 2; feedId: 1; author: ""; unread: true; starred: false
                published: 0; readingTime: 0; url: ""; feedIcon: ""
                title: "entry 2"; titleStyled: "entry 2"
                feedName: "Daily"; feedNameStyled: "Daily"
                matchKind: "text"; excerpt: "A walk by the <b>harbour</b>."
                unreadCount: 0
            }
        }
        Item {
            id: host
            property int status: 0
            property bool isPortrait: true
        }
        property QtObject pageStack: QtObject {
            function push(url, props) {}
        }
        Item {
            id: shown
            width: 540
            height: 960
            Loader { id: loader; anchors.fill: parent }
        }
        function loadList(url, searching, title) {
            loader.source = ""
            loader.setSource(url, { width: 540, height: 960, searching: searching,
                                    title: title, entryModel: fake, hostPage: host })
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            loader.item.forceLayout()
            return 'ok'
        }
        function loadPage(url) {
            loader.source = ""
            loader.setSource(url, { width: 540, height: 960, model: fake,
                                    scopeModels: [fake, fake, fake], scopeKind: 0 })
            return loader.status === Loader.Ready ? 'ok' : 'load-failed'
        }
        function findAll(node, name, out) {
            if (!node) { return out }
            if (node.objectName === name) { out.push(node) }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) { findAll(kids[i], name, out) }
            return out
        }
        function setVisible(on) {
            shown.visible = on
            if (loader.item && loader.item.forceLayout) { loader.item.forceLayout() }
            return '' + loader.item.visible
        }
        function listLayout() {
            var list = loader.item
            var rows = findAll(list, 'listItem', []).map(function(item) {
                return item.parent.height
            })
            var read = function(name, property) {
                return findAll(list, name, []).map(function(item) {
                    return item[property]
                }).join(',')
            }
            return ['header', list.headerItem ? list.headerItem.height : -1,
                    'originY', list.originY, 'contentHeight', list.contentHeight,
                    'titles', read('titleLabel', 'width'),
                    'excerpts', read('excerptLabel', 'height'),
                    'counts', read('feedUnread', 'text'),
                    'rows', rows.join(',')].join(' ')
        }
        function pageLayout() {
            return 'strip ' + loader.item.stripBand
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

fn probe() -> QmlEngine {
    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    engine
}

fn url(path: &str) -> QString {
    QString::from(format!("file://{}", repo_root().join(path).display()))
}

fn call(engine: &mut QmlEngine, name: &str, args: &[QVariant]) -> String {
    QString::from_qvariant(engine.invoke_method(name.into(), args))
        .map(|value| value.to_string())
        .unwrap_or_default()
}

fn hidden_and_back(engine: &mut QmlEngine, layout: &str) -> (String, String, String) {
    let before = call(engine, layout, &[]);
    assert_eq!(call(engine, "setVisible", &[false.into()]), "false");
    let hidden = call(engine, layout, &[]);
    assert_eq!(call(engine, "setVisible", &[true.into()]), "true");
    let back = call(engine, layout, &[]);
    (before, hidden, back)
}

#[test]
fn hidden_lists_keep_their_layout_for_when_they_come_back() {
    let mut engine = probe();

    assert_eq!(
        call(
            &mut engine,
            "loadList",
            &[
                url("qml/components/EntryListView.qml").into(),
                true.into(),
                QString::from("Daily").into(),
            ],
        ),
        "ok"
    );
    let (before, hidden, back) = hidden_and_back(&mut engine, "listLayout");
    assert!(
        !before.starts_with("header 0 ") && before.contains(",7,") && !before.ends_with("rows "),
        "a header and rows to measure: {before}"
    );
    assert_eq!(
        hidden, before,
        "page title, feed name, excerpt, Load more and a feed's count hold their room while hidden"
    );
    assert_eq!(back, before);

    assert_eq!(
        call(
            &mut engine,
            "loadList",
            &[
                url("qml/components/EntryListView.qml").into(),
                false.into(),
                QString::from("Daily").into(),
            ],
        ),
        "ok"
    );
    let (before, hidden, _) = hidden_and_back(&mut engine, "listLayout");
    assert!(!before.starts_with("header 0 "), "{before}");
    assert_eq!(
        hidden, before,
        "a feed's page keeps its title and name while an article is open over it"
    );

    assert_eq!(
        call(
            &mut engine,
            "loadPage",
            &[url("qml/pages/EntryListPage.qml").into()],
        ),
        "ok"
    );
    let (before, hidden, _) = hidden_and_back(&mut engine, "pageLayout");
    assert_ne!(before, "strip 0", "a tab strip to measure");
    assert_eq!(
        hidden, before,
        "the tab strip holds its room while the app is in the background"
    );
}
