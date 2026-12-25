//! Article text as Qt draws it: what markup from Rust turns into in a real
//! `Text`.
//!
//! Run under `QT_QPA_PLATFORM=offscreen`; `make check` sets it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use qmetaobject::{QByteArray, QMetaType, QString, QVariant, QmlEngine};
use vuo_core::content::{transform, BlockKind, Span, TransformContext};

const PROBE_QML: &str = r"
    import QtQuick 2.6
    Item {
        Text { id: styled; textFormat: Text.StyledText; font.pixelSize: 20 }
        Text { id: plain; textFormat: Text.PlainText; font.pixelSize: 20 }
        function widthOff(markup, words) {
            styled.text = markup
            plain.text = words
            return '' + (styled.implicitWidth - plain.implicitWidth)
        }
        function link(markup) { styled.text = markup; return styled.linkAt(3, 5) }
        function lines(markup) { styled.text = markup; return '' + styled.lineCount }
    }
";

fn styled(html: &str) -> String {
    let instance = url::Url::parse("https://miniflux.example/").expect("url");
    let document = transform(html, &TransformContext::new(instance));
    match document.blocks.first().map(|block| &block.kind) {
        Some(BlockKind::Paragraph { spans }) => Span::render_styled_text(spans),
        other => panic!("not a paragraph: {other:?}"),
    }
}

#[test]
fn article_text_reaches_the_screen_as_written() {
    let mut engine = QmlEngine::new();
    engine.load_data(QByteArray::from(PROBE_QML));
    macro_rules! call {
        ($name:expr $(, $arg:expr)*) => {{
            let args = [$(QVariant::from(QString::from($arg))),*];
            let result = engine.invoke_method($name.into(), &args);
            QString::from_qvariant(result).expect("a string").to_string()
        }};
    }

    assert_eq!(
        call!(
            "widthOff",
            styled("<p>I don&#39;t know</p>"),
            "I don't know"
        ),
        "0",
        "apostrophes stay in the text"
    );
    assert_eq!(
        call!(
            "widthOff",
            styled(r#"<p>a &lt;b&gt; &amp; "c" 'd'</p>"#),
            r#"a <b> & "c" 'd'"#
        ),
        "0",
        "every escaped character comes back"
    );
    let address = styled("<p>Street 1<br>\n00100 Helsinki<br><br>Finland</p>");
    assert_eq!(call!("lines", address), "4", "every <br> starts a new line");
    assert_eq!(
        call!(
            "widthOff",
            styled("<p>10<sup>6</sup> H<sub>2</sub>O <s>old</s></p>"),
            "10\u{2076} H\u{2082}O o\u{336}l\u{336}d\u{336}"
        ),
        "0",
        "raised, lowered and struck-out text is drawn as such"
    );
    let query = r#"<p><a href="https://shop.example/s?cat=7&amp;page=2">Page two</a></p>"#;
    assert_eq!(
        call!("link", styled(query)),
        "https://shop.example/s?cat=7&page=2",
        "a link opens the address it names"
    );
    let quote = r#"<p><a href="https://en.example/wiki/Schr&#39;s_cat">Page two</a></p>"#;
    assert_eq!(
        call!("link", styled(quote)),
        "https://en.example/wiki/Schr%27s_cat"
    );
}
