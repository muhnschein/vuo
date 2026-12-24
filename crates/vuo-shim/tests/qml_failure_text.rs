//! Reasons for failures: pages show words of this language, never codes or
//! core's English.
//!
//! Real pages, real `Settings` object and context; worker's answer posted by
//! test, picked up by page's own poll. Silica stubbed: words checked, not looks.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};
use vuo_core::error::TransportKind;
use vuo_core::redact::SafeUrl;
use vuo_core::Error;
use vuo_shim::context::{self, Notice};
use vuo_shim::worker::{save_account, Account, AppPaths};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    Item {
        Loader { id: loader }
        function find(node, matches) {
            if (!node) { return null }
            if (matches(node)) { return node }
            var kids = node.data !== undefined ? node.data : node.children
            for (var i = 0; kids && i < kids.length; i++) {
                var hit = find(kids[i], matches)
                if (hit) { return hit }
            }
            return null
        }
        function poll(url) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            var settings = find(loader.item, function(o) {
                return o.connectionTested !== undefined
            })
            var label = find(loader.item, function(o) { return o.objectName === 'testResult' })
            if (!settings || !label) { return 'missing' }
            if (!settings.pollNotice()) { return 'nothing-to-say' }
            return label.visible ? label.text : 'hidden'
        }
        function words(url, message) {
            var component = Qt.createComponent(url)
            var failure = component.createObject(loader)
            return failure ? failure.of(message) : component.errorString()
        }
        function notice(url, message) {
            loader.setSource(url)
            if (loader.status !== Loader.Ready) { return 'load-failed' }
            var page = loader.item
            if (page.noticeModel !== undefined) {
                page.noticeModel = { syncErrorIsAuth: false, syncError: message }
            } else if (page.saving !== undefined) {
                page.saving = true
                page.model = { updateSerial: 7, updateOk: false, updateError: message }
            } else {
                var article = find(page, function(o) { return o.fetchMessage !== undefined })
                article.fetchMessage = message
                page.fetchStatus = page.fetchFailed
            }
            var banner = find(page, function(o) { return o.autoHideMs !== undefined })
            return banner.open ? banner.message : 'no-notice'
        }
    }
";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn context_that_never_syncs(dir: &tempfile::TempDir) -> std::rc::Rc<context::AppContext> {
    let paths = AppPaths::under(dir.path().to_path_buf());
    let account = Account {
        server_url: "http://127.0.0.1:9/".to_owned(),
        token: "t".to_owned(),
        sync_interval_index: 0,
        ..Account::default()
    };
    save_account(&paths.account, &account).expect("account file");
    context::refresh(&paths).expect("context")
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

fn ask(engine: &mut QmlEngine, function: &str, file: &str, message: &str) -> String {
    let url = format!("file://{}", repo_root().join("qml").join(file).display());
    let said = engine.invoke_method(
        function.into(),
        &[
            QVariant::from(QString::from(url)),
            QVariant::from(QString::from(message)),
        ],
    );
    QString::from_qvariant(said).map_or_else(String::new, |text| text.to_string())
}

fn both_pages_say_what_a_failed_connection_test_means(engine: &mut QmlEngine) {
    let dir = tempfile::tempdir().expect("tempdir");
    let ctx = context_that_never_syncs(&dir);

    for page in ["SetupDialog", "SettingsPage"] {
        let url = format!(
            "file://{}",
            repo_root().join(format!("qml/pages/{page}.qml")).display()
        );
        let mut answer = |ok: bool, message: &str| {
            ctx.signal_handle().post(Notice::ConnectionTested {
                test: 0,
                ok,
                message: message.to_owned(),
            });
            let said =
                engine.invoke_method("poll".into(), &[QVariant::from(QString::from(url.clone()))]);
            QString::from_qvariant(said).map(|text| text.to_string())
        };
        assert_eq!(
            answer(false, "key|").as_deref(),
            Some("Test failed: The server rejected the API key."),
            "{page}"
        );
        assert_eq!(
            answer(false, "proxy|").as_deref(),
            Some(
                "Test failed: The request was refused before it reached Miniflux. \
                 Check the proxy in front of your server."
            ),
            "{page}"
        );
        assert_eq!(
            answer(false, "timed out").as_deref(),
            Some("Test failed: timed out"),
            "{page}"
        );
        assert_eq!(
            answer(true, "alice").as_deref(),
            Some("Connected as alice"),
            "{page}"
        );
    }
}

fn transport(kind: TransportKind, detail: &str) -> Error {
    Error::Transport {
        endpoint: endpoint(),
        kind,
        detail: detail.to_owned(),
    }
}

fn http(status: u16, message: Option<&str>) -> Error {
    Error::Http {
        status,
        endpoint: endpoint(),
        message: message.map(str::to_owned),
    }
}

fn endpoint() -> SafeUrl {
    SafeUrl::from(url::Url::parse("https://h.example/v1/me").expect("url"))
}

fn every_reason_from_the_core_has_words(engine: &mut QmlEngine) {
    for (error, words) in [
        (
            transport(TransportKind::Connect, ""),
            "The server could not be reached.",
        ),
        (
            transport(TransportKind::Timeout, ""),
            "The server did not answer in time.",
        ),
        (
            transport(TransportKind::Other, ""),
            "The connection to the server was interrupted.",
        ),
        (
            transport(TransportKind::Tls, ""),
            "The server does not use https, or its certificate could not be verified. \
             Your own CA certificate can be added in the settings.",
        ),
        (
            transport(TransportKind::Moved, "https://new.example/"),
            "The server redirects to https://new.example/. Use that address.",
        ),
        (
            transport(TransportKind::RedirectRefused, ""),
            "The server redirects to another page. Check the server address.",
        ),
        (
            transport(TransportKind::BodyTooLarge, ""),
            "The answer of the server could not be read. Check the server address.",
        ),
        (
            http(401, Some("access unauthorized")),
            "The server rejected the API key.",
        ),
        (
            http(403, None),
            "The request was refused before it reached Miniflux. \
             Check the proxy in front of your server.",
        ),
        (http(502, None), "The server answered with error 502."),
        (http(500, Some("a | b")), "The server answered: a | b"),
        (
            Error::Protocol("x".to_owned()),
            "The answer of the server could not be read. Check the server address.",
        ),
        (
            Error::Address("x".to_owned()),
            "The server address must look like https://miniflux.example.com/.",
        ),
        (
            Error::Certificate("x".to_owned()),
            "Your own CA certificate is missing or damaged.",
        ),
        (
            Error::Db("disk full".to_owned()),
            "The articles stored on this phone could not be read or changed: \
             database error: disk full",
        ),
        (
            Error::Config("no words for this".to_owned()),
            "configuration error: no words for this",
        ),
    ] {
        assert_eq!(
            ask(
                engine,
                "words",
                "components/FailureText.qml",
                &error.reason()
            ),
            words,
            "{error:?}"
        );
    }
}

fn text_without_a_code_is_shown_as_it_is(engine: &mut QmlEngine) {
    for text in ["the sync worker is not running; restart Vuo", "a | b", ""] {
        assert_eq!(
            ask(engine, "words", "components/FailureText.qml", text),
            text
        );
    }
}

fn lists_feed_settings_and_articles_say_the_reason_in_words(engine: &mut QmlEngine) {
    let reason = transport(TransportKind::Connect, "").reason();
    for (page, notice) in [
        (
            "EntryListPage",
            "Refresh failed: The server could not be reached.",
        ),
        (
            "EditFeedPage",
            "Could not save: The server could not be reached.",
        ),
        (
            "ArticlePage",
            "Could not fetch the original article: The server could not be reached.",
        ),
    ] {
        assert_eq!(
            ask(engine, "notice", &format!("pages/{page}.qml"), &reason),
            notice
        );
    }
}

#[test]
fn a_failure_is_explained_in_words_wherever_it_shows() {
    let mut engine = engine();
    every_reason_from_the_core_has_words(&mut engine);
    text_without_a_code_is_shown_as_it_is(&mut engine);
    both_pages_say_what_a_failed_connection_test_means(&mut engine);
    lists_feed_settings_and_articles_say_the_reason_in_words(&mut engine);
}
