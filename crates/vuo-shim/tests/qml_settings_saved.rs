//! Settings page stores each switch and menu when it is changed, address and
//! key only on leaving.
//!
//! Closing the app from the page ends the process before QML destroys it.
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_shim::worker::{load_account, save_account, Account, AppPaths};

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
        function leave() {
            loader.sourceComponent = undefined
            return 'left'
        }
        function toggle(text) {
            var control = find(loader.item, function(n) { return n.text === text })
            control.checked = !control.checked
            control.clicked()
            return 'done'
        }
        function chooseLast(label) {
            var control = find(loader.item, function(n) { return n.label === label })
            control.currentIndex = 4
            return 'done'
        }
        function chooseFirst(label) {
            var control = find(loader.item, function(n) { return n.label === label })
            control.currentIndex = 0
            return 'done'
        }
        function type(address) {
            find(loader.item, function(n) { return n.label === "Server address" }).text = address
            return 'done'
        }
    }
"#;

const TEST: &str = "a_changed_setting_is_stored_while_the_page_is_still_open";
const CHILD: &str = "VUO_SETTINGS_SAVED_TEST_CHILD";
const SERVER: &str = "http://127.0.0.1:9/";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn call(engine: &mut QmlEngine, name: &str, argument: &str) -> String {
    let arguments = [QVariant::from(QString::from(argument))];
    let arguments: &[QVariant] = if argument.is_empty() { &[] } else { &arguments };
    QString::from_qvariant(engine.invoke_method(name.into(), arguments))
        .map(|value| value.to_string())
        .unwrap_or_default()
}

#[test]
fn a_changed_setting_is_stored_while_the_page_is_still_open() {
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

    let paths = AppPaths::resolve().expect("paths");
    let stored = || load_account(&paths.account).expect("account");
    save_account(
        &paths.account,
        &Account {
            server_url: SERVER.to_owned(),
            token: "k".to_owned(),
            ..Account::default()
        },
    )
    .expect("account");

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

    let page = repo_root().join("qml/pages/SettingsPage.qml");
    let page = format!("file://{}", page.display());
    assert_eq!(call(&mut engine, "open", &page), "ready");
    assert_eq!(call(&mut engine, "type", "http://127.0.0.2"), "done");

    type Holds = fn(&Account) -> bool;
    let changes: [(&str, &str, Holds); 7] = [
        ("chooseLast", "Mark as read when opened", |a| {
            a.mark_read_delay_index == 4
        }),
        ("chooseFirst", "Images not proxied by your server", |a| {
            a.media_policy == 0
        }),
        ("chooseLast", "Sync with server", |a| {
            a.sync_interval_index == 4
        }),
        ("toggle", "Only sync on Wi-Fi", |a| a.wifi_only),
        ("toggle", "Notify about new articles", |a| {
            a.notify_new_articles
        }),
        ("chooseLast", "Keep read articles", |a| {
            a.retention_index == 4
        }),
        ("toggle", "Use a custom CA certificate", |a| a.use_custom_ca),
    ];
    for (change, control, holds) in changes {
        assert!(!holds(&stored()), "{control}: nothing to change");
        assert_eq!(call(&mut engine, change, control), "done", "{control}");
        let account = stored();
        assert!(holds(&account), "{control}: lost if the app closes now");
        assert_eq!(account.server_url, SERVER, "{control}: half-typed address");
    }

    assert_eq!(call(&mut engine, "leave", ""), "left");
    assert_eq!(
        stored().server_url,
        "http://127.0.0.2",
        "leaving the page stores the address"
    );
}
