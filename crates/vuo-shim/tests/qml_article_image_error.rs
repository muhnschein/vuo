//! Article page: image that cannot load says so and loads on a tap.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    Item {
        id: root
        width: 540; height: 4000
        property var picture: null
        property int awaited: Image.Null
        Loader { id: loader }
        ListModel {
            id: fake
            ListElement {
                blockKind: "image"; styledText: ""; level: 0; quoteDepth: 0; indent: 0
                marker: ""; needsConsent: false; imageHost: "cdn.example"; imageRatio: 0.5
                imageLink: ""; imageAlt: "A chart"; imageSource: ""
            }
        }
        ListView { id: view; anchors.fill: parent }
        Connections {
            target: picture
            onStatusChanged: if (picture.status === awaited) Qt.quit()
        }
        Timer { interval: 20000; running: true; onTriggered: Qt.quit() }
        function find(node, wanted) {
            if (wanted(node)) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = kids[i] ? find(kids[i], wanted) : null
                if (hit) { return hit }
            }
            return null
        }
        function load(url, image) {
            fake.setProperty(0, "imageSource", image)
            loader.setSource(url, { width: 540, height: 960 })
            view.delegate = find(loader.item, function(n) { return n.objectName === "blocks" }).delegate
            view.model = fake
            view.forceLayout()
            picture = find(view.contentItem, function(n) { return n.sourceSize !== undefined })
            awaited = Image.Error
            return seen()
        }
        function retry() {
            awaited = Image.Ready
            box().clicked()
            return seen()
        }
        function box() { return find(view.contentItem, function(n) { return n.failed !== undefined }) }
        function seen() {
            var words = []
            collect(view.contentItem, words)
            return ["null", "ready", "loading", "error"][picture.status]
                + (picture.visible ? '|picture' : '') + (box().visible ? '|box' : '') + '|' + words.join('|')
        }
        function collect(node, words) {
            for (var i = 0; i < node.children.length; i++) {
                var kid = node.children[i]
                if (!kid.visible) { continue }
                if (kid.text) { words.push(kid.text) }
                collect(kid, words)
            }
        }
    }
"#;

const PIXEL: &[u8] = b"\x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00:~\x9bU\
\x00\x00\x00\x0aIDATx\x9cc\xf8\x0f\x00\x01\x01\x01\x00\xb18\xf6\x14\x00\x00\x00\x00IEND\xaeB`\x82";

#[test]
fn a_failed_image_says_so_and_a_tap_loads_it_again() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("chart.png");
    vuo_shim::register_qml_types();
    let mut engine = QmlEngine::new();
    engine.add_import_path(QString::from(format!("{root}/qml-stubs")));
    engine.load_data(QByteArray::from(PROBE_QML));
    macro_rules! call {
        ($name:expr $(, $arg:expr)*) => {{
            let args = [$(QVariant::from(QString::from($arg))),*];
            let result = engine.invoke_method($name.into(), &args);
            QString::from_qvariant(result).expect("a string").to_string()
        }};
    }

    let page = format!("file://{root}/qml/pages/ArticlePage.qml");
    let missing = format!("file://{}", image.display());
    assert_eq!(call!("load", page, missing), "loading|picture|A chart");
    engine.exec();
    assert_eq!(
        call!("seen"),
        "error|box|vuo-image-failed\nvuo-article-image-tap-to-load|A chart"
    );

    std::fs::write(&image, PIXEL).unwrap();
    assert_eq!(call!("retry"), "loading|picture|A chart");
    engine.exec();
    assert_eq!(call!("seen"), "ready|picture|A chart");
}
