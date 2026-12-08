//! Permissive wire types: exactly what Miniflux puts on socket.
//!
//! §9.2: treat every JSON field as absent, wrong-typed or absurd. Versions
//! skew, fields come and go. Deserialise permissively, validate into strict
//! domain types at boundary, reject entry not sync.
//!
//! Nothing here validates. Structs make `serde` succeed on any plausible
//! response; validation happens after, per item, where failure is attributable.
//! Strict types: [`crate::model`]; translation: [`crate::api::convert`].
//!
//! # Three rules, from server's own history
//!
//! 1. **No `deny_unknown_fields`, anywhere.** `Feed` gained a dozen fields,
//!    `User` eight, within tolerated version window. Unknown keys must be
//!    uninteresting, not fatal.
//! 2. **`#[serde(default)]` on every container.** `Option<T>` alone doesn't
//!    make a field optional (missing key still errors without default).
//!    Container-level `default` covers every field, incl. future ones.
//! 3. **Absence has three spellings**, Miniflux uses all: key omitted (`feed`,
//!    `category`), key `null` (`icon`, `enclosures`, `tags`), or zero value
//!    (`""`, `0`, `false`, Go zero time `"0001-01-01T00:00:00Z"`). First two
//!    are serde's problem; third handled by [`de_opt_time`].

use serde::{Deserialize, Deserializer, Serialize};
use time::OffsetDateTime;

/// Go zero `time.Time`, `0001-01-01T00:00:00Z`, as Unix timestamp.
///
/// Miniflux sends this for unset timestamps instead of omitting or null.
/// Treating it as real date corrupts sort order.
const GO_ZERO_TIME_SECS: i64 = -62_135_596_800;

/// Whether `t` is Go zero time (Miniflux's unset-timestamp sentinel).
#[must_use]
pub fn is_zero_time(t: &OffsetDateTime) -> bool {
    t.unix_timestamp() == GO_ZERO_TIME_SECS
}

/// Deserialise timestamp that may be absent, `null`, or zero sentinel.
///
/// All three → `None`: callers needn't know which "unset" spelling server
/// chose.
///
/// # Errors
///
/// Deserialiser's error when value is neither `null` nor RFC 3339 timestamp.
pub fn de_opt_time<'de, D>(d: D) -> Result<Option<OffsetDateTime>, D::Error>
where
    D: Deserializer<'de>,
{
    let opt = time::serde::rfc3339::option::deserialize(d)?;
    Ok(opt.filter(|t| !is_zero_time(t)))
}

/// Deserialise collection that may arrive as `null`.
///
/// `null` → empty collection: no call site branches.
///
/// # Errors
///
/// Deserialiser's error when non-null value doesn't decode as `T`.
pub fn de_null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// `{ "total": N, "entries": [...] }`
///
/// `total` = `count(*) OVER()`, full match count ignoring limit/offset. *Not*
/// safe loop bound for keyset pagination: with `after_entry_id` it counts only
/// rows ahead of cursor, shrinks every page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EntriesResponse {
    /// Count of every matching entry; type docs say why it's no loop bound.
    pub total: i64,
    /// This page of entries.
    #[serde(deserialize_with = "de_null_default")]
    pub entries: Vec<Entry>,
}

/// `{ "total": N, "entry_ids": [...] }` from `GET /v1/entries/ids`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EntryIdsResponse {
    /// Count of every matching entry id.
    pub total: i64,
    /// The matching entry ids.
    #[serde(deserialize_with = "de_null_default")]
    pub entry_ids: Vec<i64>,
}

/// One entry (article), as `GET /v1/entries` and friends send it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// The server's id for the entry.
    pub id: i64,
    /// The user who owns the entry.
    pub user_id: i64,
    /// The feed the entry came from.
    pub feed_id: i64,
    /// `String` on purpose, not enum.
    ///
    /// Pre-2.3 server can still send retired `"removed"`; newer one may add
    /// values. Enum would fail whole page instead of one row.
    pub status: String,
    /// Miniflux's hash identifying the entry within its feed.
    pub hash: String,
    /// The article title. Foreign text.
    pub title: String,
    /// Link to the article on its own site. Foreign text, validated on conversion.
    pub url: String,
    /// Link to the article's discussion page, if the feed gives one. Foreign text.
    pub comments_url: String,
    /// Added in 2.3.x; absent on older servers.
    pub language: String,
    /// When the feed says the article was published.
    #[serde(deserialize_with = "de_opt_time")]
    pub published_at: Option<OffsetDateTime>,
    /// When the server first stored the entry.
    #[serde(deserialize_with = "de_opt_time")]
    pub created_at: Option<OffsetDateTime>,
    /// When the server last changed the entry.
    #[serde(deserialize_with = "de_opt_time")]
    pub changed_at: Option<OffsetDateTime>,
    /// The article body as HTML. Foreign text.
    pub content: String,
    /// The article's author. Foreign text.
    pub author: String,
    /// The public share code, empty when the entry has not been shared.
    pub share_code: String,
    /// Whether the user has starred (bookmarked) the entry.
    pub starred: bool,
    /// Estimated reading time in minutes.
    pub reading_time: i32,
    /// Attached media; `null` on the wire becomes empty.
    #[serde(deserialize_with = "de_null_default")]
    pub enclosures: Vec<Enclosure>,
    /// Omitted when nil; partially populated when present.
    pub feed: Option<Feed>,
    /// Tags (categories) the feed attached to the entry. Foreign text; `null` becomes empty.
    #[serde(deserialize_with = "de_null_default")]
    pub tags: Vec<String>,
}

// Miniflux's own shape, field for field: bools are server's.
/// A subscribed feed, from `GET /v1/feeds` or embedded in an [`Entry`].
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Feed {
    /// The server's id for the feed.
    pub id: i64,
    /// The user who owns the subscription.
    pub user_id: i64,
    /// The URL the server fetches the feed from.
    pub feed_url: String,
    /// The website the feed belongs to. Foreign text.
    pub site_url: String,
    /// The feed title. Foreign text.
    pub title: String,
    /// The feed's description. Foreign text.
    pub description: String,
    /// The feed's declared language. Foreign text.
    pub language: String,
    /// When the server last fetched the feed.
    #[serde(deserialize_with = "de_opt_time")]
    pub checked_at: Option<OffsetDateTime>,
    /// When the server next plans to fetch the feed.
    #[serde(deserialize_with = "de_opt_time")]
    pub next_check_at: Option<OffsetDateTime>,
    /// The `ETag` from the feed's last response.
    pub etag_header: String,
    /// The `Last-Modified` from the feed's last response.
    pub last_modified_header: String,
    /// Why the last fetch failed, empty when it did not. Foreign text.
    pub parsing_error_message: String,
    /// How many fetches in a row have failed.
    pub parsing_error_count: i32,
    /// Scraper rules for fetching full article content.
    pub scraper_rules: String,
    /// Content rewrite rules.
    pub rewrite_rules: String,
    /// Whether the server fetches each article's full content.
    pub crawler: bool,
    /// Rules for entries the server should drop.
    pub blocklist_rules: String,
    /// Rules for entries the server should keep.
    pub keeplist_rules: String,
    /// Rules for rewriting entry URLs.
    pub urlrewrite_rules: String,
    /// A custom user agent for fetching the feed.
    pub user_agent: String,
    /// A custom cookie for fetching the feed.
    pub cookie: String,
    /// Username for a feed behind HTTP authentication.
    pub username: String,
    /// Password for a feed behind HTTP authentication.
    pub password: String,
    /// Whether fetching the feed is paused.
    pub disabled: bool,
    /// Whether the server hides its media player for this feed.
    pub no_media_player: bool,
    /// Whether the server ignores HTTP caching headers when fetching.
    pub ignore_http_cache: bool,
    /// Whether the server accepts a self-signed certificate from the feed's host.
    pub allow_self_signed_certificates: bool,
    /// Whether the server fetches the feed through its proxy.
    pub fetch_via_proxy: bool,
    /// Whether the feed's entries are hidden from the global unread list.
    pub hide_globally: bool,
    /// The category the feed is filed under; omitted when nil.
    pub category: Option<Category>,
    /// Present and `null` when the feed has no icon.
    pub icon: Option<FeedIconRef>,
}

/// The `icon` member of a feed: a reference, not the bytes.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FeedIconRef {
    /// The feed the icon belongs to.
    pub feed_id: i64,
    /// The id to fetch the icon by; `0` means no icon.
    pub icon_id: i64,
    /// Miniflux's external icon id.
    pub external_icon_id: String,
}

/// The body of `GET /v1/feeds/{id}/icon` and `GET /v1/icons/{id}`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Icon {
    /// The server's id for the icon.
    pub id: i64,
    /// The mime type the server claims. Not trusted; see [`crate::api::icon`].
    pub mime_type: String,
    /// Base64, **prefixed with mime type**: `"image/png;base64,iVBOR..."`. Not
    /// `data:` URI: no `data:` prefix.
    pub data: String,
}

/// A category, from `GET /v1/categories` or embedded in a [`Feed`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Category {
    /// The server's id for the category.
    pub id: i64,
    /// The user who owns the category.
    pub user_id: i64,
    /// The category title.
    pub title: String,
    /// Whether entries in this category are hidden from the global unread list.
    pub hide_globally: bool,
    /// Only present on `GET /v1/categories?counts=true`.
    pub feed_count: Option<i64>,
    /// Unread entries in the category; likewise only present with `counts=true`.
    pub total_unread: Option<i64>,
}

/// A media attachment on an entry.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Enclosure {
    /// The server's id for the enclosure.
    pub id: i64,
    /// The user who owns the enclosure.
    pub user_id: i64,
    /// The entry the enclosure belongs to.
    pub entry_id: i64,
    /// Where the media lives. Foreign text, validated on conversion.
    pub url: String,
    /// The mime type the feed claims. Foreign text.
    pub mime_type: String,
    /// Size in bytes, as the feed claims it.
    pub size: i64,
    /// Playback position the user reached, in seconds.
    pub media_progression: i64,
}

/// `GET /v1/feeds/counters`.
///
/// Zero-count feeds omitted from maps: missing key = zero.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct FeedCounters {
    /// Read entries per feed, keyed by feed id as a string.
    #[serde(deserialize_with = "de_null_default")]
    pub reads: std::collections::HashMap<String, i64>,
    /// Unread entries per feed, keyed by feed id as a string.
    #[serde(deserialize_with = "de_null_default")]
    pub unreads: std::collections::HashMap<String, i64>,
}

/// `GET /v1/version`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VersionResponse {
    /// The Miniflux version, for example `2.3.2`.
    pub version: String,
    /// The commit the server was built from.
    pub commit: String,
    /// When the server was built.
    pub build_date: String,
    /// The Go version the server was built with.
    pub go_version: String,
    /// The Go compiler used.
    pub compiler: String,
    /// The server's CPU architecture.
    pub arch: String,
    /// The server's operating system.
    pub os: String,
}

/// `GET /v1/me`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct User {
    /// The user's id.
    pub id: i64,
    /// The user's login name.
    pub username: String,
    /// Whether the user is an administrator.
    pub is_admin: bool,
    /// The user's web UI theme.
    pub theme: String,
    /// The user's interface language.
    pub language: String,
    /// The user's time zone name.
    pub timezone: String,
    /// The field the web UI sorts entries by.
    pub entry_sorting_field: String,
    /// The direction the web UI sorts entries in.
    pub entry_sorting_direction: String,
}

/// `GET /v1/entries/{id}/fetch-content`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EntryContentResponse {
    /// The entry's content as the server scraped it from the original page. Foreign text.
    pub content: String,
    /// Reading time in minutes for the scraped content.
    pub reading_time: i32,
}

/// Every Miniflux error body: `{"error_message": "..."}`.
///
/// Message is foreign text: plain text only, never markup.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ApiError {
    /// The server's description of what went wrong. Foreign text.
    pub error_message: String,
}

// ---------------------------------------------------------------- requests

/// Body of `PUT /v1/entries`: only idempotent entry-state write.
///
/// Both fields absolute sets, not deltas: outbox replay safe. Independent;
/// neither = 400 ("either the status or the starred field must be specified",
/// 2.3.2+), empty `entry_ids` too. `starred` exists only from 2.3.2; older
/// servers 400 on starred-only body, so client refuses writes below that floor.
///
/// Never `/star` or `/bookmark`: handler does `SET starred = NOT starred`,
/// replay flips back.
#[derive(Debug, Clone, Serialize)]
pub struct EntriesUpdateRequest {
    /// The entries to change; must not be empty.
    pub entry_ids: Vec<i64>,
    /// The status to set, `"read"` or `"unread"`; omitted when unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'static str>,
    /// The starred flag to set; omitted when unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_survives_a_completely_empty_object() {
        // Point of container-level `default`: server omitting everything still
        // deserialises.
        let e: Entry = serde_json::from_str("{}").unwrap();
        assert_eq!(e.id, 0);
        assert_eq!(e.enclosures.len(), 0);
        assert!(e.feed.is_none());
    }

    #[test]
    fn unknown_fields_are_ignored() {
        // Newer server always sends keys this client predates.
        let json = r#"{"id":1,"title":"x","some_field_from_2027":{"nested":true},"tags":["a"]}"#;
        let e: Entry = serde_json::from_str(json).unwrap();
        assert_eq!(e.id, 1);
        assert_eq!(e.tags, vec!["a".to_owned()]);
    }

    #[test]
    fn null_collections_become_empty_not_errors() {
        let json = r#"{"id":1,"enclosures":null,"tags":null}"#;
        let e: Entry = serde_json::from_str(json).unwrap();
        assert_eq!(e.enclosures.len(), 0);
        assert_eq!(e.tags, Vec::<String>::new());
    }

    #[test]
    fn go_zero_time_becomes_none() {
        let json = r#"{"id":1,"published_at":"0001-01-01T00:00:00Z"}"#;
        let e: Entry = serde_json::from_str(json).unwrap();
        assert!(
            e.published_at.is_none(),
            "the year-1 sentinel must not sort as a real date"
        );
    }

    #[test]
    fn timestamps_keep_their_offset_and_fractional_seconds() {
        let json = r#"{"id":1,"published_at":"2026-03-04T05:06:07.123456+02:00"}"#;
        let e: Entry = serde_json::from_str(json).unwrap();
        let ts = e.published_at.unwrap();
        // 05:06:07+02:00 is 03:06:07Z.
        assert_eq!(ts.unix_timestamp(), 1_772_593_567);
        assert_eq!(ts.offset().whole_seconds(), 2 * 3600);
        // `unix_timestamp()` truncates: assertion above says nothing about
        // fractional part.
        assert_eq!(ts.microsecond(), 123_456);
    }

    #[test]
    fn go_nanosecond_timestamps_keep_every_digit() {
        // Go's JSON encoder writes RFC3339Nano: up to nine fraction digits.
        let json = r#"{"id":1,"changed_at":"2026-03-04T05:06:07.123456789Z"}"#;
        let e: Entry = serde_json::from_str(json).unwrap();
        let ts = e.changed_at.unwrap();
        assert_eq!(ts.unix_timestamp(), 1_772_600_767);
        assert_eq!(ts.nanosecond(), 123_456_789);
    }

    #[test]
    fn null_timestamps_become_none() {
        let json = r#"{"id":1,"checked_at":null}"#;
        let f: Feed = serde_json::from_str(json).unwrap();
        assert!(f.checked_at.is_none());
    }

    #[test]
    fn a_retired_status_value_does_not_fail_the_page() {
        // Pre-2.3 servers still send "removed"; enum would reject whole
        // response.
        let e: Entry = serde_json::from_str(r#"{"id":1,"status":"removed"}"#).unwrap();
        assert_eq!(e.status, "removed");
    }

    #[test]
    fn update_request_omits_absent_fields() {
        let req = EntriesUpdateRequest {
            entry_ids: vec![1, 2],
            status: Some("read"),
            starred: None,
        };
        let json = serde_json::to_string(&req).unwrap();
        assert_eq!(json, r#"{"entry_ids":[1,2],"status":"read"}"#);

        let req = EntriesUpdateRequest {
            entry_ids: vec![3],
            status: None,
            starred: Some(false),
        };
        assert_eq!(
            serde_json::to_string(&req).unwrap(),
            r#"{"entry_ids":[3],"starred":false}"#
        );
    }

    #[test]
    fn counters_tolerate_nulls() {
        let c: FeedCounters = serde_json::from_str(r#"{"reads":null,"unreads":{"7":3}}"#).unwrap();
        assert!(c.reads.is_empty());
        assert_eq!(c.unreads.get("7"), Some(&3));
    }
}
