//! Feed list and feed settings act on the feed they were opened for, and tell when the
//! server refuses.
//!
//! Driven through the feed list's own row menu, on a real `FeedModel` and worker, against
//! a local HTTP server.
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
            function pop() { root.pushed = null }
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
        function openList(url) {
            settings.source = ""
            list.source = ""
            feeds.refresh()
            list.setSource(url, { model: feeds, pageStack: stack, status: 2 })
            return list.status === Loader.Ready ? 'ok' : 'failed to load'
        }
        function rowOf(name) {
            var view = find(list.item, function(n) {
                return n.delegate !== undefined && n.contentItem !== undefined
            })
            view.forceLayout()
            return find(view.contentItem, function(n) {
                return n.menu !== undefined && find(n, function(m) {
                    return m.text === name
                }) !== null
            })
        }
        function choose(name, action) {
            var row = rowOf(name)
            if (!row) { return 'no row' }
            var menu = row.menu.createObject(row)
            find(menu, function(n) { return n.text === action }).clicked()
            root.menuGone = false
            menu.Component.destruction.connect(function() {
                root.menuGone = true
                Qt.quit()
            })
            menu.destroy()
            return 'ok'
        }
        property bool menuGone: false
        Timer {
            id: menuHang
            interval: 30000
            onTriggered: Qt.quit()
        }
        function awaitMenuGone() {
            menuHang.restart()
            return ''
        }
        function menuState() {
            menuHang.stop()
            return menuGone ? 'gone' : 'still there'
        }
        property var remorse: null
        function chooseUnsubscribe(name) {
            var chosen = choose(name, "Unsubscribe")
            if (chosen === 'ok') { root.remorse = rowOf(name).remorse }
            return chosen
        }
        function remorseEnds() {
            root.remorse()
            return ''
        }
        function dim(name) {
            rowOf(name).opacity = 0
            return ''
        }
        function opacityOf(name) { return '' + rowOf(name).opacity }
        function setListStatus(status) {
            list.item.status = parseInt(status)
            return ''
        }
        function bannerIn(page) {
            return find(page, function(n) { return n.autoHideMs !== undefined })
        }
        function dismissBanner() {
            bannerIn(list.item).dismiss()
            if (settings.item) { bannerIn(settings.item).dismiss() }
            return ''
        }
        function bannerOf(page) {
            var banner = bannerIn(page)
            return banner.open ? banner.message : 'silent'
        }
        function banner() { return bannerOf(list.item) }
        function settingsBanner() { return bannerOf(settings.item) }
        function openSettingsOf(name) {
            var chosen = choose(name, "Feed settings")
            if (chosen !== 'ok') { return chosen }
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
        Loader { id: adding }
        function addFeed(url, address) {
            adding.setSource(url, { model: feeds, feedUrl: address })
            if (adding.status !== Loader.Ready) { return 'failed to load' }
            adding.item.accepted()
            return 'ok'
        }
        function findTimer(node) {
            return find(node, function(n) {
                return n.triggeredOnStart !== undefined && n.interval === 1
            })
        }
        function offered() {
            root.pushed = null
            var timer = findTimer(list.item)
            if (timer.running) { timer.triggered() }
            if (!root.pushed) { return 'nothing' }
            var props = root.pushed.props
            props.pageStack = stack
            settings.setSource(root.pushed.url, props)
            if (settings.status !== Loader.Ready) { return 'failed to load' }
            return props.feeds.map(function(f) { return f.title + ' ' + f.url }).join(', ')
        }
        function take(title) {
            var view = find(settings.item, function(n) {
                return n.delegate !== undefined && n.contentItem !== undefined
            })
            view.forceLayout()
            find(view.contentItem, function(n) {
                return n.objectName === "foundFeed" && find(n, function(m) {
                    return m.text === title
                }) !== null
            }).clicked()
            return root.pushed === null ? 'closed' : 'still open'
        }
        function flip(text) {
            var knob = find(settings.item, function(n) {
                return n.automaticCheck !== undefined && n.text === text
            })
            knob.checked = !knob.checked
            return ''
        }
        function leaveSettings() {
            settings.item.status = 3
            return ''
        }
        function poll() { return feeds.pollSync() ? 'changed' : 'same' }
        function ids() {
            var ids = []
            for (var i = 0; i < feeds.count; i++) { ids.push(feeds.feedIdAt(i)) }
            return ids.join(' ')
        }
        function failure() { return feeds.failedAction }
        Loader { id: app }
        function openApp(url) {
            app.setSource(url)
            if (app.status !== Loader.Ready) { return 'failed to load' }
            app.item.pollModels()
            return 'ok'
        }
        function pollApp() {
            app.item.pollModels()
            return find(app.item, function(n) {
                return n.failedAction !== undefined && n.feedIdAt !== undefined
            }).failedAction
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

fn miniflux(
    answer: impl Fn(&str) -> (u16, &'static str) + Send + 'static,
) -> (String, mpsc::Receiver<String>) {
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
            let request = format!("{request} {}", String::from_utf8_lossy(&body));
            let (status, reply) = if request == "get /v1/feeds " {
                (200, "[]")
            } else {
                let answered = answer(&request);
                seen.send(request).ok();
                answered
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .expect("reply");
        }
    });
    (url, requests)
}

fn mirror(dir: &tempfile::TempDir, server_url: String, rows: &str) -> AppPaths {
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
    change(&paths, rows);
    vuo_shim::context::refresh(&paths).expect("context");
    paths
}

fn change(paths: &AppPaths, sql: &str) {
    let mut db = Database::open(&paths.database).expect("mirror");
    db.with_tx(|tx| Ok(tx.execute_batch(sql)?)).expect("change");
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

fn open_list(engine: &mut QmlEngine) {
    let url = file_url("qml/pages/FeedListPage.qml");
    assert_eq!(call(engine, "openList", &[&url]), "ok");
}

fn file_url(path: &str) -> String {
    format!("file://{}", repo_root().join(path).display())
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

fn choose_unsubscribe(engine: &mut QmlEngine, name: &str) {
    assert_eq!(call(engine, "chooseUnsubscribe", &[name]), "ok");
    call(engine, "awaitMenuGone", &[]);
    engine.exec();
    assert_eq!(call(engine, "menuState", &[]), "gone");
}

const HANG: Duration = Duration::from_secs(30);

fn poll_until(engine: &mut QmlEngine, method: &str, wanted: impl Fn(&str) -> bool) {
    let started = Instant::now();
    loop {
        call(engine, "poll", &[]);
        let now = call(engine, method, &[]);
        if wanted(&now) {
            return;
        }
        assert!(started.elapsed() < HANG, "{method} stays {now}");
        std::thread::yield_now();
    }
}

fn a_rename_that_moves_the_feed_leaves_its_neighbour_alone(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux(|_| (201, "{}"));
    mirror(
        &dir,
        server,
        "INSERT INTO feeds (id, title) VALUES (1, 'Alpha'), (2, 'Beta');",
    );
    open_list(engine);
    assert_eq!(call(engine, "openSettingsOf", &["Alpha"]), "Alpha");
    assert_eq!(call(engine, "ids", &[]), "1 2");

    call(engine, "typeNameAndLeave", &["Zeta"]);
    assert_eq!(
        requests.recv_timeout(HANG).expect("the rename is sent"),
        r#"put /v1/feeds/1 {"title":"Zeta"}"#
    );
    poll_until(engine, "ids", |ids| ids == "2 1");

    call(engine, "typeNameAndLeave", &[""]);
    call(engine, "typeNameAndLeave", &["Zeus"]);
    assert_eq!(
        requests
            .recv_timeout(HANG)
            .expect("the second rename is sent"),
        r#"put /v1/feeds/1 {"title":"Zeus"}"#,
        "nothing goes to the feed that took the renamed one's row"
    );
}

fn a_refused_edit_is_told_on_the_page_the_reader_is_on(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, _requests) = miniflux(|_| (500, r#"{"error_message":"no such luck"}"#));
    mirror(&dir, server, THREE_FEEDS);
    open_list(engine);
    assert_eq!(call(engine, "openSettingsOf", &["Beta"]), "Beta");
    call(engine, "setListStatus", &["0"]);

    call(engine, "flip", &["Hide from Unread and All"]);
    poll_until(engine, "settingsBanner", |told| told != "silent");
    let told = call(engine, "settingsBanner", &[]);
    assert!(told.starts_with("Could not save: "), "{told}");
    assert!(told.contains("no such luck"), "{told}");
    assert_eq!(call(engine, "failure", &[]), "", "told once");

    call(engine, "dismissBanner", &[]);
    call(engine, "flip", &["Do not refresh this feed"]);
    poll_until(engine, "settingsBanner", |told| {
        told.contains("no such luck")
    });

    call(engine, "leaveSettings", &[]);
    poll_until(engine, "failure", |failed| failed == "save");
    assert_eq!(call(engine, "banner", &[]), "silent", "not on screen yet");

    call(engine, "setListStatus", &["2"]);
    let told = call(engine, "banner", &[]);
    assert!(told.starts_with("Could not save: "), "{told}");
    assert!(told.contains("no such luck"), "{told}");
    assert_eq!(call(engine, "failure", &[]), "", "told once");
}

fn a_refused_feed_is_told_on_the_list(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, _requests) = miniflux(|_| (500, r#"{"error_message":"no such luck"}"#));
    mirror(&dir, server, THREE_FEEDS);
    add(engine, "https://blog.example/feed.xml");

    poll_until(engine, "banner", |told| told != "silent");
    let told = call(engine, "banner", &[]);
    assert!(told.starts_with("Could not add the feed: "), "{told}");
    assert!(told.contains("no such luck"), "{told}");
}

fn add(engine: &mut QmlEngine, typed: &str) {
    open_list(engine);
    let page = file_url("qml/pages/AddFeedPage.qml");
    assert_eq!(call(engine, "addFeed", &[&page, typed]), "ok");
}

fn a_site_address_subscribes_to_the_feed_found_there(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux(|request| {
        if request.starts_with("post /v1/discover ") {
            let found = r#"[{"title":"Blog","url":"https://blog.example/feed.xml","type":"rss"}]"#;
            (200, found)
        } else if request.starts_with("post /v1/feeds ") {
            (201, r#"{"feed_id":9}"#)
        } else {
            (404, "{}")
        }
    });
    mirror(&dir, server, THREE_FEEDS);
    add(engine, " blog.example ");
    assert_eq!(
        requests.recv_timeout(HANG).expect("the server is asked"),
        r#"post /v1/discover {"url":"https://blog.example"}"#
    );
    assert_eq!(
        requests.recv_timeout(HANG).expect("the feed is added"),
        r#"post /v1/feeds {"feed_url":"https://blog.example/feed.xml"}"#
    );
}

fn a_site_with_several_feeds_lets_the_reader_choose(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux(|request| {
        if request.starts_with("post /v1/discover ") {
            let found = r#"[{"title":"Articles","url":"https://blog.example/a.xml"},
                            {"title":"Comments","url":"https://blog.example/c.xml"}]"#;
            (200, found)
        } else {
            (201, r#"{"feed_id":9}"#)
        }
    });
    mirror(&dir, server, THREE_FEEDS);
    add(engine, "http://blog.example/");
    assert_eq!(
        requests.recv_timeout(HANG).expect("the server is asked"),
        r#"post /v1/discover {"url":"http://blog.example/"}"#
    );
    poll_until(engine, "offered", |offered| offered != "nothing");
    assert_eq!(call(engine, "take", &["Comments"]), "closed");
    assert_eq!(
        requests.recv_timeout(HANG).expect("the choice is added"),
        r#"post /v1/feeds {"feed_url":"https://blog.example/c.xml"}"#
    );
    assert_eq!(call(engine, "offered", &[]), "nothing", "offered once");
}

fn a_site_without_a_feed_is_told_on_the_list(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, _requests) = miniflux(|_| (404, r#"{"error_message":"Resource Not Found"}"#));
    mirror(&dir, server, THREE_FEEDS);
    add(engine, "blog.example");
    poll_until(engine, "banner", |told| told != "silent");
    assert_eq!(
        call(engine, "banner", &[]),
        "Could not find a feed at https://blog.example"
    );
}

const THREE_FEEDS: &str =
    "INSERT INTO feeds (id, title) VALUES (1, 'Alpha'), (2, 'Beta'), (3, 'Gamma');";

fn unsubscribe_reaches_the_server_after_its_menu_is_gone(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux(|_| (204, ""));
    mirror(&dir, server, THREE_FEEDS);
    open_list(engine);
    choose_unsubscribe(engine, "Beta");
    call(engine, "remorseEnds", &[]);

    assert_eq!(
        requests.recv_timeout(HANG).expect("unsubscribe is sent"),
        "delete /v1/feeds/2 "
    );
    poll_until(engine, "ids", |ids| ids == "1 3");
}

fn unsubscribe_removes_the_feed_it_was_chosen_for_after_the_list_reordered(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, requests) = miniflux(|_| (204, ""));
    let paths = mirror(&dir, server, THREE_FEEDS);
    open_list(engine);
    choose_unsubscribe(engine, "Alpha");

    change(&paths, "UPDATE feeds SET title = 'Zeta' WHERE id = 1");
    vuo_shim::context::current()
        .expect("context")
        .signal()
        .bump();
    poll_until(engine, "ids", |ids| ids == "2 3 1");
    call(engine, "remorseEnds", &[]);

    assert_eq!(
        requests.recv_timeout(HANG).expect("unsubscribe is sent"),
        "delete /v1/feeds/1 "
    );
    poll_until(engine, "ids", |ids| ids == "2 3");
    assert_eq!(call(engine, "banner", &[]), "silent");
}

fn a_refused_unsubscribe_keeps_the_row_in_sight_and_says_why(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, _requests) = miniflux(|_| (500, r#"{"error_message":"no such luck"}"#));
    mirror(&dir, server, THREE_FEEDS);
    open_list(engine);
    choose_unsubscribe(engine, "Beta");
    call(engine, "dim", &["Beta"]);
    call(engine, "setListStatus", &["0"]);
    call(engine, "remorseEnds", &[]);

    assert_eq!(
        call(engine, "opacityOf", &["Beta"]),
        "1",
        "what the countdown did to the row goes with the countdown"
    );
    assert_eq!(call(engine, "ids", &[]), "1 2 3");
    poll_until(engine, "failure", |failed| failed == "unsubscribe");
    assert_eq!(
        call(engine, "banner", &[]),
        "silent",
        "another page covers the list"
    );

    call(engine, "setListStatus", &["2"]);
    let told = call(engine, "banner", &[]);
    assert!(told.starts_with("Could not unsubscribe: "), "{told}");
    assert!(told.contains("no such luck"), "{told}");
    assert_eq!(call(engine, "failure", &[]), "", "told once");

    call(engine, "dismissBanner", &[]);
    choose_unsubscribe(engine, "Beta");
    call(engine, "remorseEnds", &[]);
    poll_until(engine, "banner", |told| told.contains("no such luck"));
}

fn the_app_hears_of_a_refusal_that_changed_no_article(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let (server, _requests) = miniflux(|_| (500, "{}"));
    mirror(&dir, server, THREE_FEEDS);
    open_list(engine);
    assert_eq!(
        call(engine, "openApp", &[&file_url("qml/harbour-vuo.qml")]),
        "ok"
    );
    vuo_shim::context::current()
        .expect("context")
        .signal()
        .post(vuo_shim::context::Notice::Unsubscribed {
            ok: false,
            message: String::new(),
        });
    assert_eq!(call(engine, "pollApp", &[]), "unsubscribe");
}

#[test]
fn feed_pages_act_on_the_feed_they_were_opened_for() {
    let mut engine = engine();
    a_rename_that_moves_the_feed_leaves_its_neighbour_alone(&mut engine);
    unsubscribe_reaches_the_server_after_its_menu_is_gone(&mut engine);
    unsubscribe_removes_the_feed_it_was_chosen_for_after_the_list_reordered(&mut engine);
    a_refused_unsubscribe_keeps_the_row_in_sight_and_says_why(&mut engine);
    a_refused_edit_is_told_on_the_page_the_reader_is_on(&mut engine);
    a_refused_feed_is_told_on_the_list(&mut engine);
    a_site_address_subscribes_to_the_feed_found_there(&mut engine);
    a_site_with_several_feeds_lets_the_reader_choose(&mut engine);
    a_site_without_a_feed_is_told_on_the_list(&mut engine);
    the_app_hears_of_a_refusal_that_changed_no_article(&mut engine);
}
