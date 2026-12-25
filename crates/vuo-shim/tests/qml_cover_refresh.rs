//! The minimised app keeps watching a refresh until it ends.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_self
)]

use qmetaobject::{
    qml_register_type, qt_base_class, qt_method, QByteArray, QMetaType, QObject, QString, QVariant,
    QmlEngine,
};

use vuo_shim::worker::{save_account, Account, AppPaths};

#[derive(QObject, Default)]
struct Refresh {
    base: qt_base_class!(trait QObject),
    end: qt_method!(fn(&self)),
}

impl Refresh {
    fn end(&self) {
        vuo_shim::context::current()
            .expect("context")
            .signal()
            .set_running(false);
    }
}

const PROBE_QML: &str = r"
    import QtQuick 2.6
    import VuoTest 1.0
    Item {
        id: root
        property Item cover
        property bool endsWhenSeen: false
        Loader { id: loader }
        Refresh { id: refresh }
        Connections {
            target: root.cover
            onSyncingChanged: if (root.endsWhenSeen) { refresh.end() }
        }
        function mirrorPoll() {
            var parts = loader.item.__content
            for (var i = 0; i < parts.length; i++) {
                if (parts[i].triggered && parts[i].interval > 1000) { return parts[i] }
            }
            return null
        }
        function open(url) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            if (!mirrorPoll()) { return 'no poll' }
            loader.item._active = true
            root.cover = loader.item.cover.createObject(root)
            return 'open'
        }
        function state() {
            return (root.cover.syncing ? 'Refreshing' : 'idle')
                 + (loader.item._watching ? ', watching' : ', not watching')
        }
        function minimise(unused) {
            loader.item._active = false
            return state()
        }
        function show(unused) {
            loader.item._active = true
            return state()
        }
        function look(unused) {
            mirrorPoll().triggered()
            return state()
        }
        function lookAsItEnds(unused) {
            root.endsWhenSeen = true
            mirrorPoll().triggered()
            root.endsWhenSeen = false
            return state()
        }
    }
";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("repository root")
        .to_path_buf()
}

fn engine() -> QmlEngine {
    vuo_shim::register_qml_types();
    qml_register_type::<Refresh>(c"VuoTest", 1, 0, c"Refresh");
    let mut engine = QmlEngine::new();
    assert!(
        vuo_shim::translations::install(&repo_root().join("translations").to_string_lossy()),
        "English catalogue"
    );
    engine.add_import_path(QString::from(
        repo_root().join("qml-stubs").to_string_lossy().into_owned(),
    ));
    engine.load_data(QByteArray::from(PROBE_QML));
    engine
}

fn call(engine: &mut QmlEngine, name: &str) -> String {
    let url = format!(
        "file://{}",
        repo_root().join("qml/harbour-vuo.qml").display()
    );
    let result = engine.invoke_method(name.into(), &[QVariant::from(QString::from(url))]);
    QString::from_qvariant(result)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

#[test]
fn a_refresh_is_watched_from_the_cover_until_it_ends_however_it_started() {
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
    let ctx = vuo_shim::context::refresh(&paths).expect("context");
    let mut engine = engine();
    assert_eq!(call(&mut engine, "open"), "open");

    call(&mut engine, "minimise");
    assert_eq!(
        call(&mut engine, "look"),
        "idle, not watching",
        "nothing is running: one look, then quiet"
    );

    ctx.signal().set_running(true);
    assert_eq!(
        call(&mut engine, "look"),
        "Refreshing, watching",
        "an automatic sync that a slow look runs into"
    );
    ctx.signal().set_running(false);
    assert_eq!(call(&mut engine, "look"), "idle, not watching", "it ended");

    call(&mut engine, "show");
    call(&mut engine, "look");
    ctx.signal().set_running(true);
    assert_eq!(
        call(&mut engine, "minimise"),
        "idle, watching",
        "minimised right after a refresh started"
    );
    assert_eq!(
        call(&mut engine, "look"),
        "Refreshing, watching",
        "the next look finds it running"
    );
    ctx.signal().set_running(false);
    assert_eq!(call(&mut engine, "look"), "idle, not watching", "it ended");

    call(&mut engine, "show");
    ctx.signal().set_running(true);
    call(&mut engine, "look");
    ctx.signal().set_running(false);
    assert_eq!(
        call(&mut engine, "minimise"),
        "Refreshing, watching",
        "minimised between the end and the look that would have seen it"
    );
    assert_eq!(call(&mut engine, "look"), "idle, not watching", "it ended");

    ctx.signal().set_running(true);
    assert_eq!(
        call(&mut engine, "lookAsItEnds"),
        "Refreshing, watching",
        "the refresh ends while a look is under way"
    );
    assert_eq!(call(&mut engine, "look"), "idle, not watching", "it ended");
}
