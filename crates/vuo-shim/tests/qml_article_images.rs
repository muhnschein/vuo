//! Article page: loading one website's images leaves reader where they were.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};
use vuo_core::db::Database;
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    import Vuo 1.0
    Item {
        width: 540; height: 960
        ArticleModel { id: article }
        ListView {
            id: view
            anchors.fill: parent
            model: article
            delegate: Item { property bool held: needsConsent; width: 540; height: 400 }
        }
        function open() { article.load(7); view.forceLayout(); return '' + view.count }
        function scroll(to) { view.contentY = to; return '' + view.contentY }
        function held(row) { return '' + view.itemAt(1, row * 400 + 1).held }
        function allow(row) {
            article.allowImagesFrom(row)
            view.forceLayout()
            return held(row) + ' ' + view.contentY
        }
    }
";

#[test]
fn allowing_images_keeps_the_place_in_the_article() {
    let dir = tempfile::tempdir().expect("tempdir");
    let paths = AppPaths::under(dir.path());
    save_account(
        &paths.account,
        &Account {
            server_url: "https://miniflux.example/".to_owned(),
            token: "t".to_owned(),
            sync_interval_index: 0,
            ..Account::default()
        },
    )
    .expect("account");
    let body = format!(
        r#"{}<img src="https://cdn.example/a.png"><p>end</p>"#,
        "<p>words</p>".repeat(20)
    );
    Database::open(&paths.database)
        .expect("mirror")
        .conn()
        .execute_batch(&format!(
            "INSERT INTO feeds (id, title) VALUES (1, 'f');
             INSERT INTO entries (id, feed_id, title, status, content)
             VALUES (7, 1, 't', 'unread', '{body}');"
        ))
        .expect("seed");
    vuo_shim::context::refresh(&paths).expect("context");
    vuo_shim::register_qml_types();

    let mut engine = QmlEngine::new();
    engine.load_data(QByteArray::from(PROBE_QML));
    macro_rules! call {
        ($name:expr $(, $arg:expr)*) => {{
            let result = engine.invoke_method($name.into(), &[$(QVariant::from($arg)),*]);
            QString::from_qvariant(result).expect("a string").to_string()
        }};
    }

    assert_eq!(call!("open"), "22");
    assert_eq!(call!("scroll", 7600), "7600");
    assert_eq!(call!("held", 20), "true");
    assert_eq!(call!("allow", 20), "false 7600", "image loads, place stays");
}
