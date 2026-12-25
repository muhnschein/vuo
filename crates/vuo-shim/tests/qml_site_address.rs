//! Website page: "Open in browser" means the page on screen.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    Item {
        Loader { id: loader }
        function open(page, url) {
            loader.setSource(page, { width: 540, height: 960, url: url })
            return '' + loader.item.addressShown
        }
        function show() {
            loader.item.status = 2
            return '' + loader.item.addressShown
        }
        function browse(url) {
            webView(loader.item).url = url
            return '' + loader.item.addressShown
        }
        function webView(node) {
            if (node.webView) { return node.webView }
            for (var i = 0; i < node.children.length; i++) {
                var hit = webView(node.children[i])
                if (hit) { return hit }
            }
            return null
        }
    }
";

const ARTICLE: &str = "https://example.org/a?b=1&c=d%26e";

#[test]
fn the_browser_gets_the_page_on_screen() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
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

    let page = format!("file://{root}/qml/pages/SitePage.qml");
    assert_eq!(
        call!("open", page, ARTICLE),
        ARTICLE,
        "before the site loads"
    );
    assert_eq!(call!("show"), ARTICLE, "the article's own page");
    assert_eq!(
        call!("browse", "https://example.org/next?x=1&y=2"),
        "https://example.org/next?x=1&y=2",
        "a link followed inside the page"
    );
    assert_eq!(
        call!("browse", "http://example.org/"),
        "http://example.org/"
    );
    for not_a_site in [
        "about:blank",
        "file:///etc/passwd",
        "about:neterror?u=https:",
        "",
    ] {
        assert_eq!(call!("browse", not_a_site), ARTICLE, "{not_a_site:?}");
    }
}

#[test]
fn the_menu_opens_the_address_on_screen() {
    let page = concat!(env!("CARGO_MANIFEST_DIR"), "/../../qml/pages/SitePage.qml");
    let source = std::fs::read_to_string(page).expect("the website page");
    let opened: Vec<&str> = source
        .match_indices("Qt.openUrlExternally(")
        .filter_map(|(at, call)| source.get(at + call.len()..)?.split(')').next())
        .collect();
    assert_eq!(opened, ["page.addressShown"]);
}
