//! Settings page offers custom certificate for every address reached over TLS.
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
    Item {
        Loader { id: loader }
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
        function open(url) {
            loader.setSource(url)
            return loader.status === Loader.Ready ? 'ready' : 'load-failed'
        }
        function offered(address) {
            var field = find(loader.item, function(n) { return n.label === "Server address" })
            var certificate = find(loader.item, function(n) {
                return n.text === "Use a custom CA certificate"
            })
            field.text = address
            return field.text + ' ' + certificate.enabled
        }
    }
"#;

const TEST: &str = "a_custom_certificate_is_offered_unless_the_address_is_plain_http";
const CHILD: &str = "VUO_SETTINGS_CA_TEST_CHILD";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

#[test]
fn a_custom_certificate_is_offered_unless_the_address_is_plain_http() {
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let status = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args(["--exact", TEST])
            .env(CHILD, "1")
            .env("XDG_DATA_HOME", dir.path())
            .status()
            .expect("child");
        assert!(status.success());
        return;
    }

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

    let mut call = |name: &str, argument: &str| {
        let result = engine.invoke_method(name.into(), &[QVariant::from(QString::from(argument))]);
        QString::from_qvariant(result)
            .map(|value| value.to_string())
            .unwrap_or_default()
    };

    let page = repo_root().join("qml/pages/SettingsPage.qml");
    assert_eq!(call("open", &format!("file://{}", page.display())), "ready");
    for (address, offered) in [
        ("nas.local:8080", true),
        ("https://nas.local", true),
        ("http://nas.local", false),
        ("HTTP://nas.local", false),
    ] {
        assert_eq!(call("offered", address), format!("{address} {offered}"));
    }
}
