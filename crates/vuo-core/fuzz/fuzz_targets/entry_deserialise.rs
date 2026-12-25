//! Fuzz JSON response deserialiser and validation.
//!
//! Two properties (§9.2):
//!
//! 1. Permissive wire types accept *any* JSON object: server versions skew,
//!    unknown fields must be uninteresting, not fatal.
//! 2. Validation into strict domain types rejects cleanly, per item. Panic
//!    would kill sync over one absurd entry.

#![no_main]

use libfuzzer_sys::fuzz_target;
use vuo_core::api::{convert, wire};

fuzz_target!(|data: &[u8]| {
    if let Ok(response) = serde_json::from_slice::<wire::EntriesResponse>(data) {
        let page = convert::entries(response.entries);
        for error in &page.rejected {
            assert!(error.is_item_local(), "a bad entry escalated to a sync failure: {error}");
        }
        for id in &page.removed {
            assert!(
                !page.valid.iter().any(|e| e.id == *id),
                "an entry was reported as both valid and removed"
            );
        }
        for entry in &page.valid {
            for url in [entry.url.as_ref(), entry.comments_url.as_ref()].into_iter().flatten() {
                let scheme = url.as_url().scheme();
                assert!(scheme == "http" || scheme == "https", "a {scheme}: URL survived");
            }
            assert!(entry.reading_time >= 0, "a negative reading time survived");
        }
    }

    if let Ok(found) = serde_json::from_slice::<Vec<wire::DiscoveredFeed>>(data) {
        for feed in convert::found_feeds(found) {
            let scheme = feed.url.as_url().scheme();
            assert!(scheme == "http" || scheme == "https", "a {scheme}: feed address survived");
        }
    }

    if let Ok(entry) = serde_json::from_slice::<wire::Entry>(data) {
        let _ = convert::entry(entry);
    }
    if let Ok(feed) = serde_json::from_slice::<wire::Feed>(data) {
        let _ = convert::feed(feed);
    }
    if let Ok(icon) = serde_json::from_slice::<wire::Icon>(data) {
        let _ = vuo_core::api::decode_icon(&icon, vuo_core::api::IconLimits::default());
    }
});
