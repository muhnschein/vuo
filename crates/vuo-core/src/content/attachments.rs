//! Entry's enclosures → blocks below the article: links to files, pictures
//! when the text has none.

use crate::content::block::{BlockKind, Document, MediaFetch, Medium, RenderBlock};
use crate::content::url::{MediaDecision, MediaPolicy, MediaUrl};
use crate::model::Enclosure;

/// Attachments shown per article. Foreign list: bounded like every other.
pub const MAX_ATTACHMENTS: usize = 100;

enum Kind {
    Picture,
    File(Medium),
}

/// Append `enclosures` to `document`.
///
/// Files the text already links stay out. Pictures only when text shows none:
/// feeds attach their article pictures again, as thumbnails. One picture in
/// several sizes shows once, in the last one named.
pub fn attach(document: &mut Document, enclosures: &[Enclosure], media: &MediaPolicy) {
    let has_picture = document
        .blocks
        .iter()
        .any(|b| matches!(b.kind, BlockKind::Image { .. }));
    let written = document.blocks.len();

    for enclosure in enclosures.iter().take(MAX_ATTACHMENTS) {
        let Some(url) = &enclosure.url else { continue };
        let Some(kind) = kind_of(&enclosure.mime_type, url) else {
            continue;
        };
        let block = match kind {
            Kind::File(medium) => BlockKind::Media {
                src: url.clone(),
                medium,
                size: u64::try_from(enclosure.size).unwrap_or(0),
            },
            Kind::Picture if has_picture => continue,
            Kind::Picture => {
                let (src, fetch) = match media.decide(url) {
                    MediaDecision::Fetch(src) => (src, MediaFetch::Allowed),
                    MediaDecision::NeedsConsent(src) => (src, MediaFetch::NeedsConsent),
                    MediaDecision::Drop => continue,
                };
                BlockKind::Image {
                    src,
                    alt: String::new(),
                    title: None,
                    fetch,
                    intrinsic: None,
                    link: None,
                }
            }
        };
        let same = document
            .blocks
            .iter()
            .position(|shown| same_file(&shown.kind, &block));
        match same {
            None => document.blocks.push(RenderBlock::new(block)),
            Some(at) if at >= written => {
                if let Some(shown) = document.blocks.get_mut(at) {
                    shown.kind = block;
                }
            }
            Some(_) => {}
        }
    }
}

fn same_file(a: &BlockKind, b: &BlockKind) -> bool {
    match (a, b) {
        (BlockKind::Image { src: a, .. }, BlockKind::Image { src: b, .. })
        | (BlockKind::Media { src: a, .. }, BlockKind::Media { src: b, .. }) => {
            let (a, b) = (a.as_url(), b.as_url());
            a.host_str() == b.host_str() && a.path() == b.path()
        }
        _ => false,
    }
}

fn kind_of(mime: &str, url: &MediaUrl) -> Option<Kind> {
    let mime = mime.trim().to_ascii_lowercase();
    let family = mime.split('/').next().unwrap_or_default();
    match (family, mime.as_str()) {
        (_, "application/x-shockwave-flash") => None,
        ("image", _) if is_avatar(url) => None,
        ("image", _) => Some(Kind::Picture),
        ("audio", _) => Some(Kind::File(Medium::Audio)),
        ("video", _) => Some(Kind::File(Medium::Video)),
        (_, "" | "application/octet-stream") => Some(kind_by_name(url)),
        _ => Some(Kind::File(Medium::File)),
    }
}

fn is_avatar(url: &MediaUrl) -> bool {
    url.site().ends_with("gravatar.com")
}

fn kind_by_name(url: &MediaUrl) -> Kind {
    let name = url.as_url().path().to_ascii_lowercase();
    match name.rsplit('.').next().unwrap_or_default() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" => Kind::Picture,
        "mp3" | "m4a" | "ogg" | "opus" => Kind::File(Medium::Audio),
        "mp4" | "m4v" | "webm" => Kind::File(Medium::Video),
        _ => Kind::File(Medium::File),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::content::{transform, TransformContext, UnproxiedMedia};
    use crate::model::EntryId;

    fn enclosure(url: &str, mime: &str, size: i64) -> Enclosure {
        Enclosure {
            id: 1,
            entry_id: EntryId(1),
            url: MediaUrl::parse(url),
            mime_type: mime.to_owned(),
            size,
        }
    }

    fn policy(fallback: UnproxiedMedia) -> MediaPolicy {
        MediaPolicy::ProxyThroughInstance {
            instance: url::Url::parse("https://miniflux.example/").unwrap(),
            extra_trusted: Vec::new(),
            fallback,
        }
    }

    fn shown_with(html: &str, enclosures: &[Enclosure], fallback: UnproxiedMedia) -> Vec<String> {
        let ctx = TransformContext {
            media: policy(UnproxiedMedia::Allow),
            ..TransformContext::new(url::Url::parse("https://miniflux.example/").unwrap())
        };
        let mut doc = transform(html, &ctx);
        attach(&mut doc, enclosures, &policy(fallback));
        doc.blocks
            .iter()
            .map(|b| match &b.kind {
                BlockKind::Media { src, medium, size } => format!("{medium:?} {src} {size}"),
                BlockKind::Image { src, fetch, .. } => format!("Image {src} {fetch:?}"),
                _ => b.plain_text(),
            })
            .collect()
    }

    fn shown(html: &str, enclosures: &[Enclosure]) -> Vec<String> {
        shown_with(html, enclosures, UnproxiedMedia::Allow)
    }

    #[test]
    fn files_stand_below_the_text_with_kind_and_size() {
        assert_eq!(
            shown(
                "<p>Notes.</p>",
                &[
                    enclosure("https://s.example/1.mp3", "audio/mpeg", 45_000_000),
                    enclosure("https://s.example/1", "Video/MP4", 0),
                    enclosure("https://s.example/1.pdf", "application/pdf", 9),
                    enclosure("javascript:alert(1)", "audio/mpeg", 9),
                ]
            ),
            [
                "Notes.",
                "Audio https://s.example/1.mp3 45000000",
                "Video https://s.example/1 0",
                "File https://s.example/1.pdf 9",
            ]
        );
    }

    #[test]
    fn a_file_without_a_type_goes_by_its_name() {
        for (url, wanted) in [
            (
                "https://s.example/a.JPG?w=1",
                "Image https://s.example/a.JPG?w=1 Allowed",
            ),
            ("https://s.example/a.mp3", "Audio https://s.example/a.mp3 0"),
            ("https://s.example/a.mp4", "Video https://s.example/a.mp4 0"),
            ("https://s.example/a", "File https://s.example/a 0"),
        ] {
            for mime in ["", "application/octet-stream"] {
                assert_eq!(shown("", &[enclosure(url, mime, 0)]), [wanted]);
            }
        }
    }

    #[test]
    fn a_file_the_text_already_links_is_not_listed_again() {
        assert_eq!(
            shown(
                r#"<audio src="https://s.example/1.mp3?_=1"></audio>"#,
                &[enclosure("https://s.example/1.mp3", "audio/mpeg", 7)]
            ),
            ["Audio https://s.example/1.mp3?_=1 0"]
        );
    }

    #[test]
    fn attached_pictures_show_only_when_the_text_has_none() {
        let attached = [
            enclosure("https://s.example/a.jpg?width=140", "image/*", 0),
            enclosure("https://s.example/b.jpg", "image/jpeg", 0),
            enclosure("https://s.example/a.jpg?width=700", "image/*", 0),
        ];
        assert_eq!(
            shown("<p>Text.</p>", &attached),
            [
                "Text.",
                "Image https://s.example/a.jpg?width=700 Allowed",
                "Image https://s.example/b.jpg Allowed",
            ]
        );
        assert_eq!(
            shown(r#"<img src="https://s.example/c.jpg">"#, &attached),
            ["Image https://s.example/c.jpg Allowed"]
        );
    }

    #[test]
    fn attached_pictures_follow_the_image_setting() {
        let attached = [enclosure("https://s.example/a.jpg", "image/jpeg", 0)];
        assert_eq!(
            shown_with("", &attached, UnproxiedMedia::Ask),
            ["Image https://s.example/a.jpg NeedsConsent"]
        );
        assert_eq!(
            shown_with("<p>x</p>", &attached, UnproxiedMedia::Strict),
            ["x"]
        );
    }

    #[test]
    fn author_avatars_and_flash_players_are_no_attachments() {
        assert_eq!(
            shown(
                "<p>x</p>",
                &[
                    enclosure("https://1.gravatar.com/avatar/0?s=96", "image/*", 0),
                    enclosure(
                        "https://www.youtube.com/v/abc?version=3",
                        "application/x-shockwave-flash",
                        0
                    ),
                ]
            ),
            ["x"]
        );
    }

    #[test]
    fn a_huge_list_is_cut() {
        let many: Vec<Enclosure> = (0..MAX_ATTACHMENTS + 5)
            .map(|i| enclosure(&format!("https://s.example/{i}.mp3"), "audio/mpeg", 0))
            .collect();
        assert_eq!(shown("", &many).len(), MAX_ATTACHMENTS);
    }
}
