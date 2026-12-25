//! Pulling server state into mirror.
//!
//! # Cursor
//!
//! §11 first question: *which query parameters give a reliable "changed since"
//! pull without gaps or unbounded re-fetching, and how are server-side
//! deletions detected.* Answer, from server source:
//!
//! **`changed_after` for window, keyset on `id` for paging.** Not `offset`.
//! Server's `ORDER BY` has one expression, no id tiebreaker: every order but
//! `id` is *unstable*. One mark-all-as-read stamps thousands of rows with same
//! `changed_at`; offset paging silently skips and duplicates.
//! `order=id&direction=asc&after_entry_id=N` compiles to `e.id > N` over
//! primary key: true keyset cursor, no ties.
//!
//! **Why no gaps.** Entry mutated *during* pass: `id > last_id` (this pass sees
//! it) or `id <= last_id` (doesn't). Second case: `changed_at` ≥ pass start,
//! after persisted cursor, so next pass catches it. Overlap bounded by skew
//! constant, not corpus size: re-fetch stays bounded.
//!
//! **Why cursor from server's clock.** Comparison server-side; phone clock
//! untrustworthy (hours out, jumps when travelling). Pass reads first
//! response's `Date` header, persists it minus [`CURSOR_SKEW_SECS`]: covers
//! skew and transactions whose `now()` predates commit visibility.
//!
//! **Cursor persisted only after whole pass commits.** Crash mid-pass goes on
//! from old cursor, after last id stored with its page
//! ([`store::UnfinishedPull`]). Next cursor then comes from FIRST attempt's
//! clock: pages it fetched may have changed since, and next pass sees them.
//!
//! # What cursor can't see
//!
//! Two blind spots, both real, both handled elsewhere:
//!
//! 1. **Deletions.** From 2.3.0 hard-deleted, no API trace; before, became
//!    `status=removed`. Neither reachable via `changed_after`. See
//!    [`reconcile`].
//! 2. **Content edits.** Feed refresh rewriting title or body does *not* bump
//!    `changed_at`: pull never re-fetches edited body for held entry. Vuo
//!    refreshes content on user open ([`entry`]); cursor doesn't pretend to
//!    cover it.

use crate::api::{convert, EntriesQuery, MinifluxClient};
use crate::db::{store, Database};
use crate::error::Result;
use crate::model::{Category, Entry, EntryId, Feed};

/// Seconds subtracted from server's clock when persisting cursor.
///
/// Covers skew between responses and transactions whose `now()` predates
/// visibility. Re-seeing entry free (idempotent upsert); missing one isn't:
/// errs generous.
pub const CURSOR_SKEW_SECS: i64 = 60;

/// Entries per page. Well under server's 1000 cap; failed page cheap to retry
/// over phone connection.
pub const PAGE_SIZE: u32 = 250;

/// Safety valve on pages per pass.
///
/// Pass failing to advance must terminate, not loop against user's data
/// allowance.
pub const MAX_PAGES_PER_PASS: usize = 400;

/// What one [`entries`] pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PullOutcome {
    /// Entries that validated and were written to the mirror.
    pub upserted: usize,
    /// Entries dropped because they failed validation.
    pub rejected: usize,
    /// Entries pre-2.3 server reported `removed`, deleted locally.
    pub removed: usize,
    /// Pages requested, including the final short one.
    pub pages: usize,
    /// The cursor to persist if the whole pass succeeds.
    pub next_cursor: Option<i64>,
}

/// What [`taxonomy`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxonomyOutcome {
    /// Whether anything reader can see changed. Feed's check time and error
    /// count don't count: move on every server refresh, shown nowhere.
    pub changed: bool,
    /// Whether mirror held another account and was emptied first.
    pub started_over: bool,
}

/// Pull categories and feeds. Cheap; needed before entries so entry's feed
/// exists when UI joins against it.
///
/// Per-item conversion failures drop item, not errors.
///
/// Mirror filled from another account ([`is_another_account`]) is emptied first,
/// incl. sync state and unsent intents: ids mean other articles here. Mirror
/// without feeds only loses its cursor: nothing held, nothing to resume from.
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when either
///   listing request fails.
/// - [`Error::Db`] when mirror write/read fails.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Db`]: crate::error::Error::Db
pub async fn taxonomy(
    db: &mut Database,
    client: &MinifluxClient,
    generation: i64,
) -> Result<TaxonomyOutcome> {
    let categories = client.categories().await?;
    let feeds = client.feeds().await?;
    let before = visible_taxonomy(db)?;

    let categories: Vec<_> = categories
        .into_iter()
        .filter_map(|c| convert::category(c).ok())
        .collect();
    let feeds: Vec<_> = feeds
        .into_iter()
        .filter_map(|f| convert::feed(f).ok())
        .collect();
    let started_over = is_another_account(&before.1, &feeds);
    if started_over {
        tracing::warn!("the mirror holds another account's articles; starting over");
    }

    db.with_tx(|tx| {
        if started_over {
            store::clear_account(tx)?;
        } else if before.1.is_empty() {
            let state = store::SyncState {
                cursor_changed_after: None,
                unfinished_pull: None,
                ..store::sync_state(tx)?
            };
            store::set_sync_state(tx, &state)?;
        }
        for c in &categories {
            store::upsert_category(tx, c, generation)?;
        }
        for f in &feeds {
            store::upsert_feed(tx, f, generation)?;
        }
        Ok(())
    })?;

    let live: std::collections::HashSet<i64> = feeds.iter().map(|f| f.id.get()).collect();
    let local = store::feeds(db.conn())?;

    if feeds.is_empty() && !local.is_empty() {
        tracing::warn!(
            local = local.len(),
            "the server listed no feeds at all; refusing to treat that as a mass unsubscribe"
        );
        return Ok(TaxonomyOutcome {
            changed: visible_taxonomy(db)? != before,
            started_over,
        });
    }

    let gone: Vec<_> = local
        .iter()
        .map(|f| f.id)
        .filter(|id| !live.contains(&id.get()))
        .collect();
    if !gone.is_empty() {
        db.with_tx(|tx| {
            for id in &gone {
                store::delete_feed(tx, *id)?;
            }
            Ok(())
        })?;
    }
    Ok(TaxonomyOutcome {
        changed: visible_taxonomy(db)? != before,
        started_over,
    })
}

/// Whether `mirrored` feeds belong to another account than `listed` ones.
///
/// Feed ids never reused on one server: shared id = same feed, unless server is
/// another. Majority decides, not single match: feeds moved by OPML land on
/// scattered ids, a few on their old one. Address or title enough, so editing
/// either in Miniflux doesn't look like a move.
///
/// Either side empty: nothing to tell by, `false`.
#[must_use]
pub fn is_another_account(mirrored: &[Feed], listed: &[Feed]) -> bool {
    if mirrored.is_empty() || listed.is_empty() {
        return false;
    }
    let listed: std::collections::HashMap<_, _> = listed.iter().map(|f| (f.id, f)).collect();
    let shared: Vec<_> = mirrored
        .iter()
        .filter_map(|feed| listed.get(&feed.id).map(|listed| (feed, *listed)))
        .collect();
    let same = shared
        .iter()
        .filter(|(a, b)| (a.feed_url.is_some() && a.feed_url == b.feed_url) || a.title == b.title)
        .count();
    shared.is_empty() || same.saturating_mul(2) < shared.len()
}

/// Whether server `client` talks to is the one mirror was filled from. Asks for
/// feed list only, writes nothing.
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when request
///   fails.
/// - [`Error::Db`] when mirror read fails.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Db`]: crate::error::Error::Db
pub async fn serves_the_mirrored_account(db: &Database, client: &MinifluxClient) -> Result<bool> {
    let listed: Vec<_> = client
        .feeds()
        .await?
        .into_iter()
        .filter_map(|f| convert::feed(f).ok())
        .collect();
    Ok(!is_another_account(&store::feeds(db.conn())?, &listed))
}

fn visible_taxonomy(db: &Database) -> Result<(Vec<Category>, Vec<Feed>)> {
    let mut feeds = store::feeds(db.conn())?;
    for feed in &mut feeds {
        feed.checked_at = None;
        feed.parsing_error_count = 0;
    }
    Ok((store::categories(db.conn())?, feeds))
}

/// Whether entry this pass writes would be NEWS if new to mirror.
///
/// Upsert decides "new to mirror" (only INSERT half marks, see
/// [`store::upsert_entry`]); this rules out two ways a row inserts without
/// being fresh article:
///
/// - **Mirror's first pass.** `cursor` `None`, every entry = insert. Announcing
///   whole corpus as "new" on setup day tells reader nothing.
/// - **Old entry returning.** Cursor = `changed_after`; entry changes when
///   anything touches it (marked unread on web, starred elsewhere). One
///   retention pruned (see [`store::prune_entries`]), or torn-listing reconcile
///   never had, re-enters as insert. Its `created_at` (server first stored it,
///   server clock = cursor's clock) predates window: gives it away.
///
/// No `created_at` at all: benefit of doubt. Every API-capable Miniflux sends
/// one; absence = unknown server, "insert happened" still best evidence.
#[must_use]
pub fn arrival_for(entry: &Entry, cursor: Option<i64>) -> store::Arrival {
    let Some(window_start) = cursor else {
        return store::Arrival::Quiet;
    };
    match entry.created_at {
        Some(created) if created.unix_timestamp() < window_start => store::Arrival::Quiet,
        _ => store::Arrival::Announce,
    }
}

/// One incremental entry pass.
///
/// Returns cursor to persist; caller stores it only after rest of sync commits.
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when any page
///   request fails.
/// - [`Error::Db`] when writing page to mirror fails.
///
/// Pages written before failure stay; no cursor returned, next pass goes on
/// after them.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Db`]: crate::error::Error::Db
pub async fn entries(
    db: &mut Database,
    client: &MinifluxClient,
    cursor: Option<i64>,
    generation: i64,
) -> Result<PullOutcome> {
    entries_with_page_cap(db, client, cursor, generation, MAX_PAGES_PER_PASS).await
}

/// [`entries`] with explicit page cap.
///
/// Cap stops endless pass; holding cursor back when it fires stops next pass
/// skipping everything beyond stop point. Real cap = 400 pages × 250 = 100,000
/// rows through mock server, too slow to test; injecting cap makes branch
/// reachable in ms.
///
/// # Errors
///
/// As for [`entries`].
pub async fn entries_with_page_cap(
    db: &mut Database,
    client: &MinifluxClient,
    cursor: Option<i64>,
    generation: i64,
    max_pages: usize,
) -> Result<PullOutcome> {
    let mut outcome = PullOutcome::default();
    let unfinished = store::sync_state(db.conn())?.unfinished_pull;
    let mut after = unfinished.map(|pull| pull.reached);
    let mut started_at = unfinished.map(|pull| pull.started_at);
    let mut incomplete = false;

    loop {
        if outcome.pages >= max_pages {
            tracing::warn!(
                pages = outcome.pages,
                "stopping pull at the page cap; the cursor will not advance"
            );
            incomplete = true;
            break;
        }

        let query = EntriesQuery::keyset(PAGE_SIZE)
            .changed_after(cursor)
            .after_entry_id(after);
        let (page, date) = client.entries(&query).await?;
        outcome.pages = outcome.pages.saturating_add(1);

        let started = *started_at
            .get_or_insert_with(|| date.unwrap_or_else(time::UtcDateTime::now).unix_timestamp());

        let count = page.entries.len();
        let last_id = page.entries.last().map(|e| EntryId(e.id));

        let decoded = convert::entries(page.entries);
        for e in &decoded.rejected {
            tracing::debug!(error = %e, "dropped an unusable entry");
        }
        outcome.rejected = outcome.rejected.saturating_add(decoded.rejected.len());
        outcome.upserted = outcome.upserted.saturating_add(decoded.valid.len());
        outcome.removed = outcome.removed.saturating_add(decoded.removed.len());

        db.with_tx(|tx| {
            for e in &decoded.valid {
                store::upsert_entry(tx, e, generation, arrival_for(e, cursor))?;
            }
            for id in &decoded.removed {
                store::delete_entry(tx, *id)?;
            }
            if let Some(reached) = last_id {
                let state = store::SyncState {
                    unfinished_pull: Some(store::UnfinishedPull {
                        reached,
                        started_at: started,
                    }),
                    ..store::sync_state(tx)?
                };
                store::set_sync_state(tx, &state)?;
            }
            Ok(())
        })?;

        if count < PAGE_SIZE as usize {
            break;
        }
        match last_id {
            Some(id) if Some(id) != after => after = Some(id),
            _ => {
                incomplete = true;
                break;
            }
        }
    }

    outcome.next_cursor = if incomplete {
        None
    } else {
        started_at.map(|at| at.saturating_sub(CURSOR_SKEW_SECS))
    };

    Ok(outcome)
}

/// Fetch one held entry anew. True when mirror changed.
///
/// Covers content edits and re-signed media proxy URLs, both invisible to
/// [`entries`]. Entry mirror no longer holds stays gone. Pending intents and
/// scraped body win, as in [`store::upsert_entry`].
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when request
///   fails.
/// - [`Error::Item`] when entry fails validation.
/// - [`Error::Db`] when mirror read/write fails.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Item`]: crate::error::Error::Item
/// [`Error::Db`]: crate::error::Error::Db
pub async fn entry(db: &mut Database, client: &MinifluxClient, id: EntryId) -> Result<bool> {
    let fresh = convert::entry(client.entry(id).await?)?;
    let generation = store::sync_state(db.conn())?.sync_generation;
    db.with_tx(|tx| {
        let Some(held) = store::entry(tx, fresh.id)? else {
            return Ok(false);
        };
        store::upsert_entry(tx, &fresh, generation, store::Arrival::Quiet)?;
        Ok(store::entry(tx, fresh.id)?.as_ref() != Some(&held))
    })
}

/// Cheap per-feed divergence check.
///
/// `GET /v1/feeds/counters`: one small request, "does any feed hold different
/// count than I think". Agreeing feeds skipped: common case near-zero
/// bandwidth. Full id reconcile only on divergence.
///
/// Returns disagreeing feed ids.
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when counters
///   request fails.
/// - [`Error::Db`] when reading local counts fails.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Db`]: crate::error::Error::Db
pub async fn diverging_feeds(db: &Database, client: &MinifluxClient) -> Result<Vec<i64>> {
    let counters = client.counters().await?;
    let local = store::entry_counts_by_feed(db.conn())?;

    let mut server: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for (key, value) in counters.reads.iter().chain(counters.unreads.iter()) {
        if let Ok(id) = key.parse::<i64>() {
            let slot = server.entry(id).or_insert(0);
            *slot = slot.saturating_add(*value);
        }
    }

    let mut diverging = Vec::new();
    for (feed_id, local_count) in &local {
        let server_count = server.get(feed_id).copied().unwrap_or(0);
        if *local_count > server_count {
            diverging.push(*feed_id);
        }
    }
    diverging.sort_unstable();
    Ok(diverging)
}

/// Full deletion reconcile via `GET /v1/entries/ids`.
///
/// Needs server 2.3.2+; check
/// [`crate::model::ServerVersion::has_entry_ids_endpoint`] first.
///
/// # Correctness guard
///
/// Endpoint pages by `offset` over `id DESC`: *not* stable under concurrent
/// inserts/deletes; window shifts, id falls through crack. Acting on that
/// deletes live entry.
///
/// So accumulated id count checked against first page's `total`; mismatch
/// **aborts reconcile**, deletes nothing. Skipped reconcile = slightly stale
/// cache; reconcile on torn listing destroys user data.
///
/// # Errors
///
/// - [`Error::Transport`], [`Error::Http`] or [`Error::Protocol`] when any id
///   listing page fails, incl. [`Error::Http`] from server without endpoint.
/// - [`Error::Db`] when reading local ids or deleting stale entries fails.
///
/// Listing failing guard not error: `Ok`, `completed` false, nothing deleted.
///
/// [`Error::Transport`]: crate::error::Error::Transport
/// [`Error::Http`]: crate::error::Error::Http
/// [`Error::Protocol`]: crate::error::Error::Protocol
/// [`Error::Db`]: crate::error::Error::Db
pub async fn reconcile(db: &mut Database, client: &MinifluxClient) -> Result<Reconcile> {
    const PAGE: u32 = 1000;

    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let mut offset = 0u32;
    let mut declared_total: Option<i64> = None;

    loop {
        let query = EntriesQuery::default().with_limit(PAGE);
        let page = client.entry_ids(&query, offset).await?;
        if declared_total.is_none() {
            declared_total = Some(page.total);
        }
        let count = page.entry_ids.len();
        seen.extend(page.entry_ids);

        if count < PAGE as usize {
            break;
        }
        offset = offset.saturating_add(PAGE);
        if u64::from(offset) > 5_000_000 {
            tracing::warn!("aborting deletion reconcile: the id listing never ended");
            return Ok(Reconcile::aborted());
        }
    }

    let Some(total) = declared_total.filter(|t| *t >= 0) else {
        tracing::warn!("aborting deletion reconcile: the server declared no usable total");
        return Ok(Reconcile::aborted());
    };
    if i64::try_from(seen.len()).ok() != Some(total) {
        tracing::warn!(
            declared = total,
            collected = seen.len(),
            "aborting deletion reconcile: the id listing was torn by concurrent writes"
        );
        return Ok(Reconcile::aborted());
    }

    let local = store::local_entry_ids(db.conn())?;
    let stale: Vec<EntryId> = local
        .into_iter()
        .filter(|id| !seen.contains(&id.get()))
        .collect();
    if stale.is_empty() {
        return Ok(Reconcile {
            completed: true,
            deleted: 0,
        });
    }

    let removed = stale.len();
    db.with_tx(|tx| {
        for id in &stale {
            store::delete_entry(tx, *id)?;
        }
        Ok(())
    })?;
    Ok(Reconcile {
        completed: true,
        deleted: removed,
    })
}

/// Deletion reconcile outcome.
///
/// `completed` ≠ "deleted something": aborted reconcile deletes nothing, must
/// NOT be recorded as run, else periodic backstop deferred a full interval on
/// unchecked mirror.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reconcile {
    /// `true` when the listing passed the guard and stale entries were removed.
    pub completed: bool,
    /// Local entries deleted because the server no longer lists them.
    pub deleted: usize,
}

impl Reconcile {
    #[must_use]
    fn aborted() -> Self {
        Reconcile {
            completed: false,
            deleted: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skew_is_large_enough_to_be_worth_having() {
        assert!(
            (30..=300).contains(&CURSOR_SKEW_SECS),
            "a cursor skew of {CURSOR_SKEW_SECS}s is outside the range that trades \
             re-reading against missing a concurrent mutation"
        );
    }

    fn account(feeds: &[(i64, &str, &str)]) -> Vec<Feed> {
        feeds
            .iter()
            .map(|(id, name, title)| {
                convert::feed(crate::api::wire::Feed {
                    id: *id,
                    title: (*title).to_owned(),
                    feed_url: format!("https://{name}.example/feed.xml"),
                    ..Default::default()
                })
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn an_account_is_told_by_what_its_shared_feed_ids_name() {
        let mirrored = account(&[(1, "a", "A"), (2, "b", "B"), (3, "c", "C")]);
        for (what, listed, another) in [
            (
                "same",
                &[(1, "a", "A"), (2, "b", "B"), (3, "c", "C")][..],
                false,
            ),
            (
                "two unsubscribed, one new",
                &[(3, "c", "C"), (9, "z", "Z")],
                false,
            ),
            ("addresses edited", &[(1, "x", "A"), (2, "y", "B")], false),
            ("titles edited", &[(1, "a", "X"), (2, "b", "Y")], false),
            (
                "half unrecognisable",
                &[(1, "a", "A"), (2, "y", "Y")],
                false,
            ),
            ("other ids", &[(11, "a", "A"), (12, "b", "B")], true),
            ("other feeds", &[(1, "x", "X"), (2, "y", "Y")], true),
            (
                "moved by OPML, one id met again",
                &[(1, "a", "A"), (2, "c", "C"), (3, "b", "B")],
                true,
            ),
            ("nothing listed", &[], false),
        ] {
            assert_eq!(
                is_another_account(&mirrored, &account(listed)),
                another,
                "{what}"
            );
        }
        assert!(!is_another_account(&[], &mirrored));

        let mut unreadable = [account(&[(1, "a", "A")]), account(&[(1, "x", "X")])];
        for feed in unreadable.iter_mut().flatten() {
            feed.feed_url = None;
        }
        let [mirrored, listed] = &unreadable;
        assert!(
            is_another_account(mirrored, listed),
            "two addresses Vuo can't read aren't the same address"
        );
    }

    const _: () = assert!(PAGE_SIZE <= 1000 && PAGE_SIZE > 0);
}
