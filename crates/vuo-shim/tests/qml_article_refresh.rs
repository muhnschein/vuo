//! Article page: text corrected on server replaces held one, reader stays put.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};
use vuo_core::db::Database;
use vuo_shim::worker::{save_account, Account, AppPaths, Command};

const HANG_GUARD: Duration = Duration::from_secs(20);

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
            delegate: Item { property string words: styledText; width: 540; height: 400 }
        }
        function open() {
            article.load(7)
            view.forceLayout()
            return words() + ' ' + article.refreshing
        }
        function scrollTo(row) {
            view.positionViewAtIndex(row, ListView.Beginning)
            return visibleWords()
        }
        function visibleWords() {
            var seen = ''
            for (var y = 1; y < view.height; y += 400) {
                seen += view.itemAt(1, view.contentY + y).words
            }
            return seen
        }
        function poll() {
            var answered = article.pollSync()
            view.forceLayout()
            return answered + ' ' + article.refreshing + ' ' + visibleWords()
        }
        function words() {
            var all = []
            var at = view.contentY
            for (var row = 0; row < view.count; row++) {
                view.positionViewAtIndex(row, ListView.Beginning)
                all.push(view.itemAt(1, view.originY + row * 400 + 1).words)
            }
            view.contentY = at
            return all.join('')
        }
        function close() { article.clear(); return '' + article.refreshing }
    }
";

fn article(letters: &str) -> String {
    letters.chars().fold(String::new(), |body, c| {
        body + "<p>" + &c.to_string() + "</p>"
    })
}

fn three_from_f(letters: &str) -> &str {
    let from = letters.find('f').unwrap();
    letters.get(from..from + 3).unwrap()
}

fn answer(stream: TcpStream, body: &Mutex<String>, asked: &mpsc::Sender<String>) {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request).unwrap();
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap() > 0 && line != "\r\n" {
        line.clear();
    }
    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
    let json = match path.as_str() {
        "/v1/me" => r#"{"id":1,"username":"alice"}"#.to_owned(),
        "/v1/version" => r#"{"version":"2.3.3"}"#.to_owned(),
        "/v1/feeds" => "[]".to_owned(),
        _ => serde_json::json!({
            "id": 7, "feed_id": 1, "status": "unread", "title": "t", "url": "",
            "content": *body.lock().unwrap(),
        })
        .to_string(),
    };
    write!(
        reader.into_inner(),
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{json}",
        json.len()
    )
    .unwrap();
    if path != "/v1/feeds" {
        asked.send(path).unwrap();
    }
}

#[test]
fn a_corrected_article_shows_its_new_text_without_moving_the_reader() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server_url = format!("http://{}/", listener.local_addr().unwrap());
    let served = Arc::new(Mutex::new(String::new()));
    let (tx, asked) = mpsc::channel();
    let body = Arc::clone(&served);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), &body, &tx);
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::under(dir.path());
    save_account(
        &paths.account,
        &Account {
            server_url,
            token: "t".to_owned(),
            sync_interval_index: 0,
            ..Account::default()
        },
    )
    .unwrap();
    Database::open(&paths.database)
        .unwrap()
        .conn()
        .execute_batch(&format!(
            "INSERT INTO feeds (id, title) VALUES (1, 'f');
             INSERT INTO entries (id, feed_id, title, status, content)
             VALUES (7, 1, 't', 'unread', '{}');",
            article("abcdefghij")
        ))
        .unwrap();
    let ctx = vuo_shim::context::refresh(&paths).unwrap();
    vuo_shim::register_qml_types();

    let mut engine = QmlEngine::new();
    engine.load_data(QByteArray::from(PROBE_QML));
    macro_rules! call {
        ($name:expr $(, $arg:expr)*) => {{
            let result = engine.invoke_method($name.into(), &[$(QVariant::from($arg)),*]);
            QString::from_qvariant(result).expect("a string").to_string()
        }};
    }
    let next_request = || asked.recv_timeout(HANG_GUARD).expect("a request");
    let worker_is_idle = || {
        assert!(ctx.send(Command::TestConnection { test: 1 }));
        let first = next_request();
        assert_eq!(next_request(), "/v1/version");
        first
    };

    let mut held = "abcdefghij";
    for (what, corrected) in [
        ("nothing", "abcdefghij"),
        ("a word near the start", "aBcdefghij"),
        ("paragraphs added above the reader", "aBxyzcdefghij"),
        ("paragraphs added at the end", "aBxyzcdefghijkl"),
        ("a paragraph added under the reader's", "aBxyzcdefGghijkl"),
        ("the same one taken out", "aBxyzcdefghijkl"),
        ("a paragraph taken out above", "aBxycdefghijkl"),
        (
            "more text in place of a paragraph above",
            "aBPQRycdefghijkl",
        ),
        ("less text in place of some above", "Zdefghijkl"),
    ] {
        *served.lock().unwrap() = article(corrected);
        assert_eq!(
            call!("open"),
            format!("{held} true"),
            "{what}: held text first"
        );
        let row = i32::try_from(held.find('f').unwrap()).unwrap();
        assert_eq!(call!("scrollTo", row), three_from_f(held));
        assert_eq!(next_request(), "/v1/entries/7");
        assert_eq!(worker_is_idle(), "/v1/me");
        assert_eq!(
            call!("poll"),
            format!("true false {}", three_from_f(corrected)),
            "{what}: reader stays"
        );
        assert_eq!(call!("words"), corrected, "{what}: new text");
        held = corrected;
    }

    call!("open");
    assert_eq!(next_request(), "/v1/entries/7");
    assert_eq!(
        call!("close"),
        "false",
        "a closed article waits for nothing"
    );
    assert!(ctx.send(Command::RefreshEntry { entry_id: 7 }));
    assert_eq!(
        worker_is_idle(),
        "/v1/me",
        "a closed article is not fetched"
    );
}
