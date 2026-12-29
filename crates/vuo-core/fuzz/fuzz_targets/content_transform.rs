#![no_main]
#![allow(missing_docs, clippy::panic)]

use libfuzzer_sys::fuzz_target;
use vuo_core::content::{transform, Limits, TransformContext};

fuzz_target!(|data: &[u8]| {
    let Ok(html) = std::str::from_utf8(data) else {
        return;
    };

    let Ok(instance) = url::Url::parse("https://miniflux.example/") else {
        return;
    };
    let limits = Limits {
        max_input_bytes: 64 * 1024,
        max_depth: 64,
        max_blocks: 256,
        max_text_bytes: 64 * 1024,
        max_quote_depth: 4,
        max_list_indent: 4,
        ..Limits::default()
    };
    let ctx = TransformContext {
        base_url: url::Url::parse("https://blog.example/post/").ok(),
        limits,
        ..TransformContext::new(instance)
    };

    let document = transform(html, &ctx);

    assert!(
        document.blocks.len() <= limits.max_blocks,
        "block cap breached"
    );
    for block in &document.blocks {
        assert!(
            block.quote_depth <= limits.max_quote_depth,
            "quote depth cap breached"
        );
        if let vuo_core::content::BlockKind::ListItem { indent, .. } = &block.kind {
            assert!(
                *indent <= limits.max_list_indent,
                "list indent cap breached"
            );
        }
        if let vuo_core::content::BlockKind::Image { src, .. }
        | vuo_core::content::BlockKind::Media { src, .. } = &block.kind
        {
            let scheme = src.as_url().scheme();
            assert!(
                scheme == "http" || scheme == "https",
                "a {scheme}: address survived"
            );
        }
    }

    for block in &document.blocks {
        if let vuo_core::content::BlockKind::Paragraph { spans }
        | vuo_core::content::BlockKind::Heading { spans, .. }
        | vuo_core::content::BlockKind::ListItem { spans, .. } = &block.kind
        {
            let styled = vuo_core::content::Span::render_styled_text(spans);
            assert_no_foreign_tags(&styled);
            drop(vuo_core::content::Span::render_plain_text(spans));
        }
        if let vuo_core::content::BlockKind::Table { rows } = &block.kind {
            assert_no_foreign_tags(&vuo_core::content::Span::render_styled_table(rows));
        }
    }
});

fn assert_no_foreign_tags(styled: &str) {
    const ALLOWED: &[&str] = &["b", "/b", "i", "/i", "br", "/a"];

    let bytes = styled.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes.get(i) != Some(&b'<') {
            i = i.saturating_add(1);
            continue;
        }
        let rest = styled.get(i.saturating_add(1)..).unwrap_or_default();
        let Some(end) = rest.find('>') else {
            panic!("unterminated tag in rendered output: {styled:?}");
        };
        let tag = rest.get(..end).unwrap_or_default();

        let ok = ALLOWED.contains(&tag)
            || (tag.starts_with("a href=\"") && tag.ends_with('"') && {
                let href = tag
                    .strip_prefix("a href=\"")
                    .and_then(|t| t.strip_suffix('"'))
                    .unwrap_or_default();
                (href.starts_with("http://") || href.starts_with("https://"))
                    && !href.contains('"')
                    && !href.contains('<')
                    && !href.contains('>')
            });

        assert!(
            ok,
            "rendered output contains a tag the renderer must never emit: <{tag}> in {styled:?}"
        );
        i = i.saturating_add(end).saturating_add(2);
    }
}
