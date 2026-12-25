//! Row says how old its article is now, not when row was made.
//!
//! Stubbed `Format` answers what the probe's clock says, without telling QML it moved:
//! as Silica's does.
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
    import Sailfish.Silica 1.0
    Item {
        width: 540; height: 960
        ListModel {
            id: fake
            property bool ready: true
            property bool syncing: false
            property bool searchBusy: false
            property bool hasMore: false
            property int titleMatches: 1
            property int feedMatches: 0
            property int textMatches: 0
            property int titleShown: 1
            property int feedShown: 0
            property int textShown: 0
            property int titleNextLoad: 0
            property int feedNextLoad: 0
            property int textNextLoad: 0
            function setSearch(text) {}
            function setSearchFilter(feed, unread, favourite, since) {}
            ListElement {
                entryId: 1; feedId: 1; author: ""; unread: true; starred: false
                published: 1000; readingTime: 0; url: ""; feedIcon: ""
                title: "Harbour"; titleStyled: "Harbour"
                feedName: "Daily"; feedNameStyled: "Daily"
                matchKind: "title"; excerpt: ""; unreadCount: 0
            }
        }
        Loader { id: loader }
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
        function shown() { return find(loader.item, 'detailLabel').text }
        function open(url, searching) {
            Format.clock.elapsed = "5 minutes ago"
            loader.source = ""
            loader.setSource(url, { width: 540, height: 960, searching: searching,
                                    appActive: true, entryModel: fake })
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            loader.item.forceLayout()
            return shown()
        }
        function setActive(active, elapsed) {
            Format.clock.elapsed = elapsed
            loader.item.appActive = active
            return shown()
        }
    }
"#;

#[test]
fn rows_tell_the_time_again_when_the_app_comes_to_the_front() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repository root");
    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(
        root.join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    let mut call = |name: &str, args: &[QVariant]| {
        QString::from_qvariant(engine.invoke_method(name.into(), args))
            .map(|value| value.to_string())
            .unwrap_or_default()
    };
    let list = root.join("qml/components/EntryListView.qml");
    let url = || QVariant::from(QString::from(format!("file://{}", list.display())));

    for searching in [false, true] {
        let fresh = "Daily  \u{b7}  5 minutes ago";
        assert_eq!(call("open", &[url(), searching.into()]), fresh);
        assert_eq!(
            call(
                "setActive",
                &[false.into(), QString::from("1 hour ago").into()]
            ),
            fresh,
            "no work on the way to the background, searching: {searching}"
        );
        assert_eq!(
            call(
                "setActive",
                &[true.into(), QString::from("10 hours ago").into()]
            ),
            "Daily  \u{b7}  10 hours ago",
            "searching: {searching}"
        );
    }
}
