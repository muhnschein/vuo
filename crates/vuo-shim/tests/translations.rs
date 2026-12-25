//! Catalogues: every one holds English's ids, all translated; English loads
//! under the reader's language, so a missing language or string shows English,
//! never an id.
//!
//! Locale comes from environment at application start, so each case runs in a
//! child process (this test binary re-executed) with its own `LC_ALL`.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};

const CHILD_DIR: &str = "VUO_TRANSLATIONS_DIR";
const CHILD_QUERIES: &str = "VUO_TRANSLATIONS_QUERIES";
const INSTALLED: &str = "VUO-INSTALLED ";
const SHOWS: &str = "VUO-SHOWS ";

const PROBE_QML: &str = r"
    import QtQuick 2.6
    QtObject {
        function tr(id, n) { return n < 0 ? qsTrId(id) : qsTrId(id, n) }
    }
";

fn repo_root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .expect("repository root")
        .to_path_buf()
}

fn translations_dir() -> String {
    repo_root()
        .join("translations")
        .to_string_lossy()
        .into_owned()
}

fn run_child_if_asked() {
    let Ok(dir) = std::env::var(CHILD_DIR) else {
        return;
    };
    let queries = std::env::var(CHILD_QUERIES).unwrap_or_default();
    let mut engine = QmlEngine::new();
    let installed = vuo_shim::translations::install(&dir);
    engine.load_data(QByteArray::from(PROBE_QML));
    let mut lines = vec![format!("{INSTALLED}{installed}")];
    for query in queries.split(';').filter(|q| !q.is_empty()) {
        let (id, n) = query.split_once(':').expect("id:n");
        let n: i32 = n.parse().expect("a count");
        let shown = engine.invoke_method(
            "tr".into(),
            &[QVariant::from(QString::from(id)), QVariant::from(n)],
        );
        let shown = QString::from_qvariant(shown)
            .map(|s| s.to_string())
            .unwrap_or_default();
        lines.push(format!("{SHOWS}{shown}"));
    }
    #[allow(clippy::print_stdout)]
    {
        println!("{}", lines.join("\n"));
    }
    std::process::exit(0);
}

fn shown_in(test: &str, dir: &str, locale: &str, queries: &[(&str, i32)]) -> (bool, Vec<String>) {
    let exe = std::env::current_exe().expect("test binary path");
    let queries: Vec<String> = queries.iter().map(|(id, n)| format!("{id}:{n}")).collect();
    let output = std::process::Command::new(exe)
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_DIR, dir)
        .env(CHILD_QUERIES, queries.join(";"))
        .env("QT_QPA_PLATFORM", "offscreen")
        .env_remove("LC_MESSAGES")
        .env("LC_ALL", locale)
        .env("LANG", locale)
        .env("LANGUAGE", locale)
        .output()
        .expect("re-exec the test binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let installed = stdout
        .lines()
        .find_map(|l| l.strip_prefix(INSTALLED))
        .unwrap_or_else(|| {
            panic!(
                "child printed nothing: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        });
    let shows = stdout
        .lines()
        .filter_map(|l| l.strip_prefix(SHOWS))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(shows.len(), queries.len(), "one answer per query: {stdout}");
    (installed == "true", shows)
}

struct Message {
    id: String,
    source: String,
    translations: Vec<String>,
    unfinished: bool,
}

struct Catalogue {
    language: String,
    messages: Vec<Message>,
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let start = text.find(open)? + open.len();
    let end = text[start..].find(close)? + start;
    Some(&text[start..end])
}

fn catalogue(path: &std::path::Path) -> Catalogue {
    let text = std::fs::read_to_string(path).expect("catalogue");
    let language = between(&text, "language=\"", "\"")
        .expect("language")
        .to_owned();
    let messages = text
        .split("<message id=\"")
        .skip(1)
        .map(|block| {
            let block = &block[..block.find("</message>").expect("closed message")];
            let translation =
                between(block, "<translation", "</translation>").expect("translation");
            let forms: Vec<String> = if block.contains("numerus=\"yes\"") {
                translation
                    .split("<numerusform>")
                    .skip(1)
                    .map(|f| f[..f.find("</numerusform>").expect("form")].to_owned())
                    .collect()
            } else {
                vec![translation[translation.find('>').expect("tag") + 1..].to_owned()]
            };
            Message {
                id: block[..block.find('"').expect("id")].to_owned(),
                source: between(block, "<source>", "</source>")
                    .expect("source")
                    .to_owned(),
                unfinished: translation.starts_with(" type="),
                translations: forms,
            }
        })
        .collect();
    Catalogue { language, messages }
}

fn catalogues() -> Vec<(String, Catalogue)> {
    let mut found: Vec<(String, Catalogue)> = std::fs::read_dir(repo_root().join("translations"))
        .expect("translations/")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "ts"))
        .map(|p| {
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            (name, catalogue(&p))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn translation(language: &str, id: &str) -> String {
    let (_, cat) = catalogues()
        .into_iter()
        .find(|(name, _)| name == &format!("harbour-vuo-{language}"))
        .expect("catalogue");
    cat.messages
        .into_iter()
        .find(|m| m.id == id)
        .expect("message")
        .translations
        .remove(0)
}

#[test]
fn the_filtered_search_hint_is_formal_in_german_spanish_hungarian_informal_in_latvian() {
    for (language, address) in [
        ("de", "Entfernen Sie "),
        ("es", "Quite "),
        ("hu", "Távolítson "),
        ("lv", "Noņem "),
    ] {
        let hint = translation(language, "vuo-search-empty-filtered-hint");
        assert!(hint.starts_with(address), "{language}: {hint}");
    }
}

#[test]
fn every_catalogue_holds_englishs_ids_all_translated() {
    let all = catalogues();
    assert!(all.len() >= 40, "found {} catalogues", all.len());
    let english = &all
        .iter()
        .find(|(name, _)| name == "harbour-vuo-en")
        .expect("English catalogue")
        .1;
    let ids: Vec<&str> = english.messages.iter().map(|m| m.id.as_str()).collect();
    assert!(ids.len() > 100, "English holds {} messages", ids.len());
    for message in &english.messages {
        if message.translations.len() == 1 {
            assert_eq!(
                message.translations[0], message.source,
                "English must show its own source text for {}",
                message.id
            );
        }
    }
    let mut problems = Vec::new();
    for (name, cat) in &all {
        if cat.language != name.trim_start_matches("harbour-vuo-") {
            problems.push(format!("{name}: language=\"{}\"", cat.language));
        }
        let own: Vec<&str> = cat.messages.iter().map(|m| m.id.as_str()).collect();
        if own != ids {
            problems.push(format!("{name}: ids differ from English"));
        }
        for m in &cat.messages {
            if m.unfinished
                || m.translations.is_empty()
                || m.translations.iter().any(String::is_empty)
            {
                problems.push(format!("{name}: {} not translated", m.id));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn english_shows_for_a_language_vuo_has_no_catalogue_for() {
    run_child_if_asked();
    let (installed, shows) = shown_in(
        "english_shows_for_a_language_vuo_has_no_catalogue_for",
        &translations_dir(),
        "eo",
        &[
            ("vuo-tab-unread", -1),
            ("vuo-list-header-count", 1),
            ("vuo-list-header-count", 2),
        ],
    );
    assert!(installed);
    assert_eq!(shows, ["Unread", "1 article", "2 articles"]);
}

#[test]
fn english_plurals_show_when_no_locale_is_set() {
    run_child_if_asked();
    let (installed, shows) = shown_in(
        "english_plurals_show_when_no_locale_is_set",
        &translations_dir(),
        "C",
        &[("vuo-list-header-count", 1), ("vuo-list-header-count", 5)],
    );
    assert!(installed);
    assert_eq!(shows, ["1 article", "5 articles"]);
}

#[test]
fn the_readers_catalogue_shows_over_english_country_before_language() {
    run_child_if_asked();
    let test = "the_readers_catalogue_shows_over_english_country_before_language";
    let query = [("vuo-search-placeholder", -1)];
    for (locale, language) in [
        ("fi_FI.UTF-8", "fi"),
        ("pt_BR.UTF-8", "pt_BR"),
        ("pt_PT.UTF-8", "pt"),
    ] {
        let (installed, shows) = shown_in(test, &translations_dir(), locale, &query);
        assert!(installed);
        let expected = translation(language, "vuo-search-placeholder");
        assert_ne!(
            expected, "Search articles",
            "{language} must differ from English"
        );
        assert_eq!(shows, [expected], "{locale}");
    }
}

#[test]
fn without_the_english_catalogue_install_says_so_and_ids_show() {
    run_child_if_asked();
    let empty = tempfile::tempdir().expect("tempdir");
    let (installed, shows) = shown_in(
        "without_the_english_catalogue_install_says_so_and_ids_show",
        &empty.path().to_string_lossy(),
        "eo",
        &[("vuo-tab-unread", -1)],
    );
    assert!(!installed);
    assert_eq!(shows, ["vuo-tab-unread"]);
}
