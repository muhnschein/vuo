//! Feed settings page saves the feed it was opened for, wherever its row goes.
//!
//! Page opened through the feed list's own menu item, on a real `FeedModel`: checks what
//! the list hands over as well as what the page does with it.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

use vuo_core::db::Database;
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r#"
    import QtQuick 2.6
    import Vuo 1.0
    Item {
        id: root
        width: 540; height: 960
        property var pushed: null
        Item {
            id: stack
            function push(url, props) { root.pushed = { url: url, props: props } }
        }
        FeedModel { id: feeds }
        Loader { id: list; width: 540; height: 960 }
        Loader { id: settings; width: 540; height: 960 }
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
        function openSettingsOf(url, name) {
            feeds.refresh()
            list.setSource(url, { model: feeds, pageStack: stack, status: 2 })
            if (list.status !== Loader.Ready) { return 'list failed to load' }
            var view = find(list.item, function(n) {
                return n.delegate !== undefined && n.contentItem !== undefined
            })
            view.forceLayout()
            var row = find(view.contentItem, function(n) {
                return n.menu !== undefined && find(n, function(m) {
                    return m.text === name
                }) !== null
            })
            if (!row) { return 'no row' }
            var menu = row.menu.createObject(row)
            find(menu, function(n) { return n.text === "Feed settings" }).clicked()
            menu.destroy()
            var props = root.pushed.props
            props.status = 2
            settings.setSource(root.pushed.url, props)
            if (settings.status !== Loader.Ready) { return 'settings failed to load' }
            return nameField() ? nameField().text : 'no name field'
        }
        function nameField() {
            return find(settings.item, function(n) {
                return n.placeholderText !== undefined && n.label !== undefined
            })
        }
        function typeNameAndLeave(name) {
            if (name !== "") { nameField().text = name }
            settings.item.status = 3
            settings.item.status = 2
            return ''
        }
        function poll() { return feeds.pollSync() ? 'changed' : 'same' }
        function names() {
            return [feeds.feedIdAt(0), feeds.feedIdAt(1)].join(' ')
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

fn miniflux() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}/", listener.local_addr().expect("address"));
    let (seen, requests) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("header");
                if line.trim().is_empty() {
                    break;
                }
                head.push(line.trim().to_lowercase());
            }
            let length = head
                .iter()
                .find_map(|line| line.strip_prefix("content-length:"))
                .map_or(0, |n| n.trim().parse().expect("a length"));
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let request = head[0].trim_end_matches(" http/1.1");
            seen.send(format!("{request} {}", String::from_utf8_lossy(&body)))
                .ok();
            reader
                .get_mut()
                .write_all(
                    b"HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .expect("reply");
        }
    });
    (url, requests)
}

fn mirror(dir: &tempfile::TempDir, server_url: String, rows: &str) {
    let paths = AppPaths::under(dir.path().join("harbour-vuo"));
    save_account(
        &paths.account,
        &Account {
            server_url,
            token: "k".to_owned(),
            sync_interval_index: 0,
            ..Account::default()
        },
    )
    .expect("account");
    let mut db = Database::open(&paths.database).expect("mirror");
    db.with_tx(|tx| Ok(tx.execute_batch(rows)?)).expect("rows");
    vuo_shim::context::refresh(&paths).expect("context");
}

fn engine() -> QmlEngine {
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
    engine
}

fn call(engine: &mut QmlEngine, name: &str, args: &[&str]) -> String {
    let args: Vec<QVariant> = args
        .iter()
        .map(|arg| QVariant::from(QString::from(*arg)))
        .collect();
    let result = engine.invoke_method(name.into(), &args);
    QString::from_qvariant(result)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

const HANG: Duration = Duration::from_secs(30);

fn wait_for_a_changed_list(engine: &mut QmlEngine) {
    let started = Instant::now();
    while call(engine, "poll", &[]) != "changed" {
        assert!(started.elapsed() < HANG, "the saved edit never came back");
        std::thread::yield_now();
    }
}

#[test]
fn a_rename_that_moves_the_feed_leaves_its_neighbour_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux();
    mirror(
        &dir,
        server,
        "INSERT INTO feeds (id, title) VALUES (1, 'Alpha'), (2, 'Beta');",
    );
    let mut engine = engine();
    let list = format!(
        "file://{}",
        repo_root().join("qml/pages/FeedListPage.qml").display()
    );
    assert_eq!(
        call(&mut engine, "openSettingsOf", &[&list, "Alpha"]),
        "Alpha"
    );
    assert_eq!(call(&mut engine, "names", &[]), "1 2");

    call(&mut engine, "typeNameAndLeave", &["Zeta"]);
    assert_eq!(
        requests.recv_timeout(HANG).expect("the rename is sent"),
        r#"put /v1/feeds/1 {"title":"Zeta"}"#
    );
    wait_for_a_changed_list(&mut engine);
    assert_eq!(
        call(&mut engine, "names", &[]),
        "2 1",
        "the renamed feed sorts after its neighbour now"
    );

    call(&mut engine, "typeNameAndLeave", &[""]);
    call(&mut engine, "typeNameAndLeave", &["Zeus"]);
    assert_eq!(
        requests
            .recv_timeout(HANG)
            .expect("the second rename is sent"),
        r#"put /v1/feeds/1 {"title":"Zeus"}"#,
        "nothing goes to the feed that took the renamed one's row"
    );
}
