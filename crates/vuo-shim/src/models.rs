//! `QAbstractListModel` adapters over local mirror.
//!
//! §5: *the local SQLite mirror is the single source of truth for the UI [...]
//! sync writes to SQLite; models observe SQLite.* Models hold no authority:
//! cache of mirror rows, refreshed by [`reload`](EntryModel::reload) when
//! mirror changed. Never talk to network.
//!
//! # Thread affinity
//!
//! Everything runs on Qt thread. Worker never touches `QObject`: writes SQLite,
//! bumps [`crate::context::SyncSignal`] generation; models notice by POLLING it
//! from `pollSync`, driven by QML `Timer`.
//!
//! No callback into model, can't easily be: QML constructs these, Rust holds no
//! handle.
//!
//! # Roles, not rich text
//!
//! Roles expose *data*; QML decides drawing. Titles and authors plain strings;
//! QML sets `textFormat: Text.PlainText` (§9.3). Body text pre-escaped by
//! [`crate::article`] (only place markup generated); QML sets `Text.StyledText`
//! there.

#![allow(non_snake_case)]

use std::collections::{HashMap, HashSet};

use qmetaobject::{
    qt_base_class, qt_method, qt_property, qt_signal, QAbstractListModel, QByteArray, QMetaType,
    QModelIndex, QObject, QString, QVariant, QVariantList, QVariantMap, USER_ROLE,
};
use vuo_core::db::store;
#[allow(unused_imports)]
use vuo_core::model::FeedId;
use vuo_core::model::{EntryId, EntryStatus};
use vuo_core::search::{MatchKind, SearchQuery};

use crate::search::{Found, SearchPoll, SearchRequest};

use crate::context::{AppContext, Notice};
use crate::worker::{self, Command};

/// Rows loaded into list model at once, and what `loadMore` adds.
///
/// List = window onto mirror. Anything acting on "everything in this scope"
/// queries database, doesn't iterate loaded rows.
///
/// FOUR models alive (three tabs, browse list); every generation bump (each
/// sync, each local mark-read) re-runs each query, builds, sorts, compares
/// rows. Phone shows ~ten rows.
///
/// Cost = CPU and resident memory; on Sailfish resident memory decides whether
/// app survives until reader returns. Killed process pays cold start, far worse
/// than any reload saved.
///
/// 150 ≈ fifteen screens: end reached by scrolling, not accident; `loadMore`
/// extends by a page.
pub const PAGE_SIZE: i64 = 150;

/// Results per group a search shows at first.
///
/// Per group, not one window: uninteresting group mustn't push next off screen;
/// unshown rows never read (see [`store::search_hits`]).
pub const SEARCH_FIRST_PAGE: usize = 5;
/// What each "Load more" under group adds, in turn. After last, next loads
/// rest: reader that deep is after something not near top.
pub const SEARCH_LOAD_STEPS: [usize; 2] = [10, 20];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SearchGroup {
    shown: usize,
    loads: u8,
}

impl Default for SearchGroup {
    fn default() -> Self {
        Self {
            shown: SEARCH_FIRST_PAGE,
            loads: 0,
        }
    }
}

impl SearchGroup {
    fn next_load(self) -> Option<usize> {
        SEARCH_LOAD_STEPS.get(usize::from(self.loads)).copied()
    }

    fn load_more(&mut self) {
        self.shown = match self.next_load() {
            Some(step) => self.shown.saturating_add(step),
            None => usize::MAX,
        };
        self.loads = self.loads.saturating_add(1);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SearchGroups {
    title: SearchGroup,
    feed: SearchGroup,
    text: SearchGroup,
}

impl SearchGroups {
    fn get(&self, kind: MatchKind) -> SearchGroup {
        match kind {
            MatchKind::Title => self.title,
            MatchKind::Feed => self.feed,
            MatchKind::Text => self.text,
        }
    }

    fn get_mut(&mut self, kind: MatchKind) -> &mut SearchGroup {
        match kind {
            MatchKind::Title => &mut self.title,
            MatchKind::Feed => &mut self.feed,
            MatchKind::Text => &mut self.text,
        }
    }

    fn pick(&self, found: &[store::SearchMatch]) -> Vec<store::SearchMatch> {
        let mut room = *self;
        found
            .iter()
            .filter(|m| {
                let group = room.get_mut(m.kind);
                let fits = group.shown > 0;
                group.shown = group.shown.saturating_sub(1);
                fits
            })
            .copied()
            .collect()
    }
}

fn match_kind_from_qml(kind: &str) -> Option<MatchKind> {
    match kind {
        "title" => Some(MatchKind::Title),
        "feed" => Some(MatchKind::Feed),
        "text" => Some(MatchKind::Text),
        _ => None,
    }
}

/// Model roles for [`EntryModel`], one per [`EntryRow`] field; model's
/// `role_names` gives QML names.
///
/// `entryId`: [`EntryRow::id`]. Also `feedId` on [`FeedModel`], sharing this
/// number.
pub const ROLE_ID: i32 = USER_ROLE;
/// `title`: [`EntryRow::title`]. FOREIGN TEXT: `Text.PlainText`.
pub const ROLE_TITLE: i32 = USER_ROLE + 1;
/// `author`: [`EntryRow::author`]. FOREIGN TEXT: `Text.PlainText`.
pub const ROLE_AUTHOR: i32 = USER_ROLE + 2;
/// `unread`: [`EntryRow::unread`].
pub const ROLE_UNREAD: i32 = USER_ROLE + 3;
/// `starred`: [`EntryRow::starred`].
pub const ROLE_STARRED: i32 = USER_ROLE + 4;
/// `feedId`: [`EntryRow::feed_id`].
pub const ROLE_FEED_ID: i32 = USER_ROLE + 5;
/// `published`: [`EntryRow::published`].
pub const ROLE_PUBLISHED: i32 = USER_ROLE + 6;
/// `readingTime`: [`EntryRow::reading_time`].
pub const ROLE_READING_TIME: i32 = USER_ROLE + 7;
/// `url`: [`EntryRow::url`].
pub const ROLE_URL: i32 = USER_ROLE + 8;
/// Entry's feed name. FOREIGN TEXT: `Text.PlainText`.
pub const ROLE_FEED_NAME: i32 = USER_ROLE + 9;
/// `data:` URI for feed icon; empty when mirror has none.
pub const ROLE_FEED_ICON: i32 = USER_ROLE + 10;
/// Where search result matched: `title`, `feed`, `text` (group listed under).
/// Empty outside search. `feed` row = FEED, not article: see
/// `EntryRow::feed_found`.
pub const ROLE_MATCH_KIND: i32 = USER_ROLE + 11;
/// Search result title with terms bold. `StyledText` built and ESCAPED in Rust
/// (`SearchQuery::highlight`); QML may render as such (§9.3). Empty outside
/// search.
pub const ROLE_TITLE_STYLED: i32 = USER_ROLE + 12;
/// Feed name, likewise. Empty outside search.
pub const ROLE_FEED_NAME_STYLED: i32 = USER_ROLE + 13;
/// Body-text result: lines around match, terms bold; `StyledText` as above.
/// Empty for other rows.
pub const ROLE_EXCERPT: i32 = USER_ROLE + 14;
/// Feed found by search: unread count as feed list shows. Zero for other rows.
pub const ROLE_UNREAD_COUNT: i32 = USER_ROLE + 15;

/// Row as UI needs it.
///
/// Neither [`vuo_core::model::Entry`] nor copy of feed chrome. Body stays in
/// SQLite; feed name and icon looked up by `feed_id` when delegate asks (see
/// `EntryModel::chrome_for`), not copied in.
///
/// Icon is why: base64 `data:` URI, ordinary 6 KB favicon = 8 KB text, fetcher
/// accepts up to 512 KB. Per-row copy = 8 KB × rows × four models (16 MB on
/// reported mirror, worst case 100× more) to hold ≤ 56 distinct strings, and
/// compared byte by byte every poll (`publish_rows` diffs whole rows).
///
/// `PartialEq`: reload tells moved row from re-read unchanged one (see
/// [`EntryModel::reload`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryRow {
    /// Server's entry id; for feed found by search, feed id negated (see
    /// `feed_found`).
    pub id: i64,
    /// The feed the entry belongs to.
    pub feed_id: i64,
    /// FOREIGN TEXT: the entry's title.
    pub title: String,
    /// FOREIGN TEXT: the entry's author, or empty.
    pub author: String,
    /// Whether it is unread, with any pending local change applied.
    pub unread: bool,
    /// Whether it is starred.
    pub starred: bool,
    /// When the feed says it was published, in Unix seconds; 0 when unknown.
    pub published: i64,
    /// The server's reading-time estimate, in minutes.
    pub reading_time: i32,
    /// The article's link, or empty when there is none.
    pub url: String,
    /// What search result shows of why found. Empty strings (no allocation) on
    /// other lists. See [`ROLE_MATCH_KIND`] and following roles.
    pub match_kind: &'static str,
    /// See [`ROLE_TITLE_STYLED`].
    pub title_styled: String,
    /// See [`ROLE_FEED_NAME_STYLED`].
    pub feed_styled: String,
    /// See [`ROLE_EXCERPT`].
    pub excerpt: String,
    /// See [`ROLE_UNREAD_COUNT`].
    pub unread_count: i64,
}

impl EntryRow {
    fn found(hit: &store::SearchHit, query: Option<&SearchQuery>) -> Self {
        let mut row = Self::from(&hit.row);
        row.match_kind = match hit.kind {
            MatchKind::Title => "title",
            MatchKind::Feed => "feed",
            MatchKind::Text => "text",
        };
        if let Some(query) = query {
            row.title_styled = query.highlight(&row.title);
            row.feed_styled = query.highlight(&hit.feed_title);
            row.excerpt = hit
                .excerpt
                .as_deref()
                .map(|text| query.highlight(text))
                .unwrap_or_default();
        }
        row
    }
}

impl EntryRow {
    fn feed_found(feed: &store::FeedMatch, query: Option<&SearchQuery>) -> Self {
        Self {
            id: feed.id.get().saturating_neg(),
            feed_id: feed.id.get(),
            title: feed.title.clone(),
            unread: true,
            match_kind: "feed",
            title_styled: query.map(|q| q.highlight(&feed.title)).unwrap_or_default(),
            unread_count: feed.unread,
            ..Self::default()
        }
    }
}

impl From<&store::EntryListRow> for EntryRow {
    fn from(e: &store::EntryListRow) -> Self {
        Self {
            id: e.id.get(),
            feed_id: e.feed_id.get(),
            title: e.title.clone(),
            author: e.author.clone(),
            unread: !e.status.is_read(),
            starred: e.starred,
            published: e.published_at.unwrap_or(0),
            reading_time: e.reading_time,
            url: e.url.clone().unwrap_or_default(),
            ..Self::default()
        }
    }
}

trait RowList: QAbstractListModel + Sized {
    /// `PartialEq`: re-read unchanged row told from moved one.
    type Row: PartialEq + Clone;

    fn rows_held(&self) -> &[Self::Row];
    fn rows_held_mut(&mut self) -> &mut Vec<Self::Row>;
    /// What identifies row across reload: mirror's own key.
    fn row_id(row: &Self::Row) -> i64;
    /// Emit model's `countChanged`. `qt_signal` = inherent method generated per
    /// struct; trait can't name it.
    fn emit_count_changed(&mut self);
}

fn publish_rows<M: RowList>(model: &mut M, fresh: Vec<M::Row>) -> bool {
    publish_rows_as(model, fresh, Publish::Reset)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Publish {
    /// Rows that stay keep their order → only rows that left removed, only
    /// arrivals inserted: rows on screen hold still. Else model reset.
    ///
    /// Every list but search. Reset makes view start over at top: sync landing
    /// while reader is down list would throw them back up.
    Reset,
    /// Never reset: as [`Publish::Reset`], but rows that swapped places → every
    /// held row removed, every fresh one inserted.
    ///
    /// For search. Any reset (view starting over) also hands focus to first
    /// row, taking it and keyboard off search field on every typing pause.
    Search,
}

fn publish_rows_as<M: RowList>(model: &mut M, fresh: Vec<M::Row>, how: Publish) -> bool {
    let held_ids: Vec<i64> = model.rows_held().iter().map(M::row_id).collect();
    let fresh_ids: Vec<i64> = fresh.iter().map(M::row_id).collect();
    let run = if how == Publish::Search {
        inserted_run(&held_ids, &fresh_ids)
    } else {
        None
    };
    if let Some((at, added)) = run {
        let first = i32::try_from(at).ok();
        let last = at
            .checked_add(added)
            .and_then(|end| end.checked_sub(1))
            .and_then(|end| i32::try_from(end).ok());
        if let (Some(first), Some(last)) = (first, last) {
            let held_after = fresh
                .get(..at)
                .into_iter()
                .flatten()
                .chain(fresh.get(at.saturating_add(added)..).into_iter().flatten());
            let redraw = !model.rows_held().iter().eq(held_after);
            model.begin_insert_rows(first, last);
            *model.rows_held_mut() = fresh;
            model.end_insert_rows();
            if redraw {
                if let Some(end) = model
                    .rows_held()
                    .len()
                    .checked_sub(1)
                    .and_then(|n| i32::try_from(n).ok())
                {
                    let top = model.row_index(0);
                    let bottom = model.row_index(end);
                    model.data_changed(top, bottom);
                }
            }
            model.emit_count_changed();
            return false;
        }
    }

    let same_rows = model.rows_held().len() == fresh.len()
        && model
            .rows_held()
            .iter()
            .zip(&fresh)
            .all(|(held, new)| M::row_id(held) == M::row_id(new));

    if same_rows {
        let redraw = model.rows_held() != fresh.as_slice();
        *model.rows_held_mut() = fresh;
        if redraw {
            if let Some(last) = model
                .rows_held()
                .len()
                .checked_sub(1)
                .and_then(|n| i32::try_from(n).ok())
            {
                let first = model.row_index(0);
                let last = model.row_index(last);
                model.data_changed(first, last);
            }
        }
        model.emit_count_changed();
        return false;
    }

    if let Some(steps) = ordered_steps(&held_ids, &fresh_ids) {
        return apply_steps(model, fresh, &steps);
    }

    if how == Publish::Search {
        if let Some(last) = held_ids
            .len()
            .checked_sub(1)
            .and_then(|n| i32::try_from(n).ok())
        {
            model.begin_remove_rows(0, last);
            model.rows_held_mut().clear();
            model.end_remove_rows();
        }
        if let Some(last) = fresh
            .len()
            .checked_sub(1)
            .and_then(|n| i32::try_from(n).ok())
        {
            model.begin_insert_rows(0, last);
            *model.rows_held_mut() = fresh;
            model.end_insert_rows();
        }
        model.emit_count_changed();
        return false;
    }

    model.begin_reset_model();
    *model.rows_held_mut() = fresh;
    model.end_reset_model();
    model.emit_count_changed();
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Remove(usize, usize),
    Insert(usize, usize),
}

fn ordered_steps(held: &[i64], fresh: &[i64]) -> Option<Vec<Step>> {
    let held_set: HashSet<i64> = held.iter().copied().collect();
    let fresh_set: HashSet<i64> = fresh.iter().copied().collect();
    if held_set.len() != held.len() || fresh_set.len() != fresh.len() {
        return None;
    }
    let kept_held = held.iter().filter(|id| fresh_set.contains(id));
    let kept_fresh = fresh.iter().filter(|id| held_set.contains(id));
    if !kept_held.eq(kept_fresh) {
        return None;
    }

    let left = runs(held.iter().map(|id| !fresh_set.contains(id)));
    let arrived = runs(fresh.iter().map(|id| !held_set.contains(id)));
    let steps = left
        .into_iter()
        .rev()
        .map(|(first, last)| Step::Remove(first, last))
        .chain(
            arrived
                .into_iter()
                .map(|(first, last)| Step::Insert(first, last)),
        )
        .collect();
    Some(steps)
}

fn runs(marked: impl Iterator<Item = bool>) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    for (at, _) in marked.enumerate().filter(|(_, on)| *on) {
        match found.last_mut() {
            Some((_, last)) if last.checked_add(1) == Some(at) => *last = at,
            _ => found.push((at, at)),
        }
    }
    found
}

fn apply_steps<M: RowList>(model: &mut M, fresh: Vec<M::Row>, steps: &[Step]) -> bool {
    for step in steps {
        match *step {
            Step::Remove(first, last) => {
                if first > last || last >= model.rows_held().len() {
                    continue;
                }
                let (Ok(top), Ok(bottom)) = (i32::try_from(first), i32::try_from(last)) else {
                    continue;
                };
                model.begin_remove_rows(top, bottom);
                model.rows_held_mut().drain(first..=last);
                model.end_remove_rows();
            }
            Step::Insert(first, last) => {
                let (Ok(top), Ok(bottom)) = (i32::try_from(first), i32::try_from(last)) else {
                    continue;
                };
                let Some(arrived) = fresh.get(first..=last) else {
                    continue;
                };
                if first > model.rows_held().len() {
                    continue;
                }
                model.begin_insert_rows(top, bottom);
                model
                    .rows_held_mut()
                    .splice(first..first, arrived.iter().cloned());
                model.end_insert_rows();
            }
        }
    }

    let in_place = model.rows_held().len() == fresh.len()
        && model
            .rows_held()
            .iter()
            .zip(&fresh)
            .all(|(held, new)| M::row_id(held) == M::row_id(new));
    if !in_place {
        model.begin_reset_model();
        *model.rows_held_mut() = fresh;
        model.end_reset_model();
        model.emit_count_changed();
        return true;
    }
    let changed: Vec<usize> = model
        .rows_held()
        .iter()
        .zip(&fresh)
        .enumerate()
        .filter(|(_, (held, new))| held != new)
        .map(|(i, _)| i)
        .collect();
    *model.rows_held_mut() = fresh;
    if let (Some(&first), Some(&last)) = (changed.first(), changed.last()) {
        if let (Ok(first), Ok(last)) = (i32::try_from(first), i32::try_from(last)) {
            let top = model.row_index(first);
            let bottom = model.row_index(last);
            model.data_changed(top, bottom);
        }
    }
    model.emit_count_changed();
    false
}

fn inserted_run(held: &[i64], fresh: &[i64]) -> Option<(usize, usize)> {
    let added = fresh.len().checked_sub(held.len()).filter(|&n| n > 0)?;
    let before = held.iter().zip(fresh).take_while(|(a, b)| a == b).count();
    let after = held
        .iter()
        .rev()
        .zip(fresh.iter().rev())
        .take(held.len().saturating_sub(before))
        .take_while(|(a, b)| a == b)
        .count();
    (before.saturating_add(after) == held.len()).then_some((before, added))
}

/// Which slice of the mirror a model shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Unread entries.
    Unread,
    /// Starred entries.
    Starred,
    /// Every entry in the mirror.
    All,
    /// One feed's entries, by its id.
    Feed(i64),
    /// One category's entries, by its id.
    Category(i64),
    /// Whatever model's search text matches; see `EntryModel::setSearch`. Text
    /// on model, not here: `Scope` stays `Copy`, re-scoping a searching model
    /// keeps typed text.
    Search,
}

impl Scope {
    fn to_filter(self) -> Option<store::EntryFilter> {
        match self {
            Self::Unread => Some(store::EntryFilter::Unread),
            Self::Starred => Some(store::EntryFilter::Starred),
            Self::All => Some(store::EntryFilter::All),
            Self::Feed(id) => Some(store::EntryFilter::Feed(id)),
            Self::Category(id) => Some(store::EntryFilter::Category(id)),
            Self::Search => None,
        }
    }

    fn keeps_place(self) -> bool {
        !matches!(self, Self::Unread | Self::Starred)
    }

    /// Decode integer pair QML passes. No `QEnum` registration on Qt 5.6 here:
    /// scope crosses as two ints.
    #[must_use]
    pub fn from_qml(kind: i32, id: i64) -> Self {
        match kind {
            1 => Self::Starred,
            2 => Self::All,
            3 => Self::Feed(id),
            4 => Self::Category(id),
            5 => Self::Search,
            _ => Self::Unread,
        }
    }
}

/// Entry list: rows of one [`Scope`], re-read when worker changes mirror.
#[allow(clippy::struct_excessive_bools)]
#[derive(QObject, Default)]
pub struct EntryModel {
    base: qt_base_class!(trait QAbstractListModel),

    count: qt_property!(i32; READ row_count NOTIFY countChanged),
    countChanged: qt_signal!(),
    ready: qt_property!(bool; READ is_ready NOTIFY countChanged),

    setScope: qt_method!(fn(&mut self, kind: i32, id: i64)),
    refresh: qt_method!(fn(&mut self)),
    entryIdAt: qt_method!(fn(&self, row: i32) -> i64),
    allIds: qt_method!(fn(&self) -> QVariantList),

    setRead: qt_method!(fn(&mut self, row: i32, read: bool)),
    setReadMany: qt_method!(fn(&mut self, ids: QVariantList, read: bool)),
    setStarred: qt_method!(fn(&mut self, row: i32, starred: bool)),
    requestSync: qt_method!(fn(&mut self)),
    total: qt_property!(i32; READ total NOTIFY countChanged),
    cameToFront: qt_method!(fn(&self)),
    unreadTotal: qt_property!(i32; READ unread_total NOTIFY countChanged),
    syncing: qt_property!(bool; READ is_syncing NOTIFY syncingChanged),
    syncingChanged: qt_signal!(),

    /// Why last refresh failed; empty when fine.
    ///
    /// State on model, not one-shot signal: failure must survive being produced
    /// on cover (cover has own Refresh, no page to receive signal) and on
    /// non-visible page. FOREIGN TEXT (server's words): page renders
    /// `PlainText`.
    pub syncError: qt_property!(QString; NOTIFY syncStateChanged),
    /// True when failure = server rejecting API key.
    ///
    /// Page shows fixed translated line, offers Settings; `syncError` empty
    /// then: server phrasing for bad key not actionable.
    pub syncErrorIsAuth: qt_property!(bool; NOTIFY syncStateChanged),
    /// Moves with every failure and every end of one: page and cover tell a
    /// second failure in the same words from the first.
    pub syncErrorSerial: qt_property!(i32; NOTIFY syncStateChanged),
    syncStateChanged: qt_signal!(),
    pollSync: qt_method!(fn(&mut self) -> bool),
    markAllRead: qt_method!(fn(&mut self)),
    markAllReadIn: qt_method!(fn(&mut self, kind: i32, id: i64)),
    /// True when mirror holds more rows in scope than loaded.
    ///
    /// List binds "load next page" trigger to this: list showing everything
    /// does nothing at end.
    pub hasMore: qt_property!(bool; NOTIFY hasMoreChanged),
    hasMoreChanged: qt_signal!(),
    loadMore: qt_method!(fn(&mut self)),
    setSearch: qt_method!(fn(&mut self, text: QString)),
    setSearchFilter: qt_method!(fn(&mut self, feed: i64, unread: bool, starred: bool, since: i64)),
    titleMatches: qt_property!(i32; READ title_matches NOTIFY matchesChanged),
    feedMatches: qt_property!(i32; READ feed_matches NOTIFY matchesChanged),
    textMatches: qt_property!(i32; READ text_matches NOTIFY matchesChanged),
    titleShown: qt_property!(i32; READ title_shown NOTIFY matchesChanged),
    feedShown: qt_property!(i32; READ feed_shown NOTIFY matchesChanged),
    textShown: qt_property!(i32; READ text_shown NOTIFY matchesChanged),
    titleNextLoad: qt_property!(i32; READ title_next_load NOTIFY matchesChanged),
    feedNextLoad: qt_property!(i32; READ feed_next_load NOTIFY matchesChanged),
    textNextLoad: qt_property!(i32; READ text_next_load NOTIFY matchesChanged),
    matchesChanged: qt_signal!(),
    loadMoreIn: qt_method!(fn(&mut self, kind: QString)),
    searchBusy: qt_property!(bool; NOTIFY searchStateChanged),
    searchPending: qt_property!(bool; NOTIFY searchStateChanged),
    searchStateChanged: qt_signal!(),
    pollSearch: qt_method!(fn(&mut self) -> bool),

    rows: Vec<EntryRow>,
    search_found: Vec<store::SearchMatch>,
    search_feeds: Vec<store::FeedMatch>,
    matches: store::SearchCounts,
    groups: SearchGroups,
    scope: Option<Scope>,
    search: String,
    search_filter: store::SearchFilter,
    search_ticket: Option<u64>,
    search_fresh: bool,
    search_stale: bool,
    limit: i64,
    seen_generation: u64,
    seen_refresh_epoch: u64,
    feed_chrome: std::rc::Rc<HashMap<i64, crate::context::FeedChrome>>,
    seen_running: bool,
    ctx: Option<std::rc::Rc<AppContext>>,
}

impl std::fmt::Debug for EntryModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntryModel").finish_non_exhaustive()
    }
}

impl EntryModel {
    /// Give model context explicitly. Tests only; QML-built model uses
    /// installed context.
    pub fn attach(&mut self, ctx: std::rc::Rc<AppContext>) {
        self.ctx = Some(ctx);
        self.reload();
    }

    fn context(&self) -> Option<std::rc::Rc<AppContext>> {
        self.ctx.clone().or_else(crate::context::current)
    }

    fn setRead(&mut self, row: i32, read: bool) {
        let Some(id) = self.id_at(row) else { return };
        let Some(ctx) = self.context() else { return };
        let status = if read {
            EntryStatus::Read
        } else {
            EntryStatus::Unread
        };
        let applied = ctx
            .write(|db| worker::apply_local_status(db, id, status))
            .transpose()
            .ok()
            .flatten()
            .is_some();
        if applied {
            self.mark_row(id, Some(!read), None);
            self.announce_local_change(&ctx);
            ctx.send(Command::FlushOutbox);
        }
    }

    fn setReadMany(&mut self, ids: QVariantList, read: bool) {
        let Some(ctx) = self.context() else { return };
        let ids: Vec<EntryId> = (&ids)
            .into_iter()
            .filter_map(|v| i64::from_qvariant(v.clone()))
            .map(EntryId)
            .collect();
        if ids.is_empty() {
            return;
        }
        let status = if read {
            EntryStatus::Read
        } else {
            EntryStatus::Unread
        };
        let applied = ctx
            .write(|db| worker::apply_local_status_bulk(db, &ids, status))
            .transpose()
            .ok()
            .flatten()
            .is_some();
        if applied {
            let ids: HashSet<i64> = ids.into_iter().map(EntryId::get).collect();
            for index in 0..self.rows.len() {
                if self
                    .rows
                    .get(index)
                    .is_some_and(|row| ids.contains(&row.id))
                {
                    self.mark_row_at(index, Some(!read), None);
                }
            }
            self.countChanged();
            self.announce_local_change(&ctx);
            ctx.send(Command::FlushOutbox);
        }
    }

    fn setStarred(&mut self, row: i32, starred: bool) {
        let Some(id) = self.id_at(row) else { return };
        let Some(ctx) = self.context() else { return };
        let applied = ctx
            .write(|db| worker::apply_local_starred(db, id, starred))
            .transpose()
            .ok()
            .flatten()
            .is_some();
        if applied {
            self.mark_row(id, None, Some(starred));
            self.announce_local_change(&ctx);
            ctx.send(Command::FlushOutbox);
        }
    }

    fn announce_local_change(&mut self, ctx: &AppContext) {
        ctx.signal().bump_seen(&mut self.seen_generation);
    }

    fn requestSync(&mut self) {
        let ctx = self
            .context()
            .map_or_else(crate::context::refresh_current, Ok);
        self.request_sync_with(ctx);
    }

    fn request_sync_with(&mut self, ctx: vuo_core::Result<std::rc::Rc<AppContext>>) {
        let ctx = match ctx {
            Ok(ctx) => ctx,
            Err(e) => {
                tracing::warn!(error = %e, "no usable account to refresh");
                self.syncErrorIsAuth = false;
                self.syncError = QString::from(e.reason());
                self.syncErrorSerial = self.syncErrorSerial.wrapping_sub(1);
                self.syncStateChanged();
                return;
            }
        };
        ctx.signal().clear_failure();
        self.read_last_sync(ctx.signal());
        ctx.signal().mark_refreshed();
        self.reload_fresh();
        self.announce_local_change(&ctx);
        ctx.signal().set_running(true);
        if !ctx.send(Command::Sync) {
            ctx.signal().set_running(false);
        }
        self.seen_running = ctx.signal().is_running();
        self.syncingChanged();
    }

    fn cameToFront(&self) {
        if let Some(ctx) = self.context() {
            ctx.send(Command::CameToFront);
        }
    }

    fn is_syncing(&self) -> bool {
        self.context().is_some_and(|ctx| ctx.signal().is_running())
    }

    fn pollSync(&mut self) -> bool {
        let Some(ctx) = self.context() else {
            return false;
        };

        let running = ctx.signal().is_running();
        if running != self.seen_running {
            self.seen_running = running;
            self.syncingChanged();
        }

        self.read_last_sync(ctx.signal());

        let generation = ctx.signal().generation();
        if generation == self.seen_generation {
            return false;
        }
        self.seen_generation = generation;
        self.reload();
        true
    }

    fn read_last_sync(&mut self, signal: &crate::context::SyncSignal) {
        let Some(last) = signal.last_sync_after(self.syncErrorSerial) else {
            return;
        };
        let (auth, message) = last
            .failure
            .map_or_else(Default::default, |failure| (failure.auth, failure.message));
        self.syncErrorIsAuth = auth;
        self.syncError = QString::from(message);
        self.syncErrorSerial = last.serial;
        self.syncStateChanged();
    }

    fn total(&self) -> i32 {
        let total = match self.scope.and_then(Scope::to_filter) {
            Some(filter) => self
                .context()
                .and_then(|ctx| ctx.read(|db| store::count_entries(db.conn(), filter).unwrap_or(0)))
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(0)
                .saturating_add(self.finished_ids().count()),
            None => self.matches.title.saturating_add(self.matches.text),
        };
        i32::try_from(total).unwrap_or(i32::MAX)
    }

    fn finished_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.rows
            .iter()
            .filter(|row| match self.scope {
                Some(Scope::Unread) => !row.unread,
                Some(Scope::Starred) => !row.starred,
                _ => false,
            })
            .map(|row| row.id)
    }

    fn allIds(&self) -> QVariantList {
        let Some(filter) = self.scope.and_then(Scope::to_filter) else {
            return QVariantList::default();
        };
        self.context()
            .and_then(|ctx| {
                ctx.read(|db| store::entry_ids_matching(db.conn(), filter).unwrap_or_default())
            })
            .unwrap_or_default()
            .into_iter()
            .map(EntryId::get)
            .chain(self.finished_ids())
            .map(QVariant::from)
            .collect()
    }

    fn unread_total(&self) -> i32 {
        self.context()
            .and_then(|ctx| ctx.read(|db| store::unread_count(db.conn()).unwrap_or(0)))
            .map_or(0, |n| i32::try_from(n).unwrap_or(i32::MAX))
    }

    fn title_matches(&self) -> i32 {
        i32::try_from(self.matches.title).unwrap_or(i32::MAX)
    }

    fn feed_matches(&self) -> i32 {
        i32::try_from(self.matches.feed).unwrap_or(i32::MAX)
    }

    fn text_matches(&self) -> i32 {
        i32::try_from(self.matches.text).unwrap_or(i32::MAX)
    }

    fn shown_in(&self, kind: MatchKind) -> i32 {
        let shown = self.groups.get(kind).shown.min(self.matches.get(kind));
        i32::try_from(shown).unwrap_or(i32::MAX)
    }

    fn title_shown(&self) -> i32 {
        self.shown_in(MatchKind::Title)
    }

    fn feed_shown(&self) -> i32 {
        self.shown_in(MatchKind::Feed)
    }

    fn text_shown(&self) -> i32 {
        self.shown_in(MatchKind::Text)
    }

    fn next_load_in(&self, kind: MatchKind) -> i32 {
        self.groups
            .get(kind)
            .next_load()
            .map_or(0, |step| i32::try_from(step).unwrap_or(i32::MAX))
    }

    fn title_next_load(&self) -> i32 {
        self.next_load_in(MatchKind::Title)
    }

    fn feed_next_load(&self) -> i32 {
        self.next_load_in(MatchKind::Feed)
    }

    fn text_next_load(&self) -> i32 {
        self.next_load_in(MatchKind::Text)
    }

    fn loadMoreIn(&mut self, kind: QString) {
        let Some(kind) = match_kind_from_qml(&kind.to_string()) else {
            return;
        };
        if self.scope != Some(Scope::Search) {
            return;
        }
        let Some(ctx) = self.context() else { return };
        self.groups.get_mut(kind).load_more();
        let rows = self.search_rows(&ctx);
        publish_rows_as(self, rows, Publish::Search);
        self.matchesChanged();
    }

    fn search_rows(&self, ctx: &AppContext) -> Vec<EntryRow> {
        let picked = self.groups.pick(&self.search_found);
        let search = &self.search;
        let hits = ctx
            .read(|db| store::search_hits(db.conn(), search, &picked).unwrap_or_default())
            .unwrap_or_default();
        let query = SearchQuery::parse(search);
        let articles = |kind: MatchKind| {
            hits.iter()
                .filter(move |hit| hit.kind == kind)
                .map(|hit| EntryRow::found(hit, query.as_ref()))
        };
        let feeds = self
            .search_feeds
            .iter()
            .take(self.groups.get(MatchKind::Feed).shown)
            .map(|feed| EntryRow::feed_found(feed, query.as_ref()));
        articles(MatchKind::Title)
            .chain(feeds)
            .chain(articles(MatchKind::Text))
            .collect()
    }

    fn markAllRead(&mut self) {
        let Some(scope) = self.scope else { return };
        self.mark_all_read_in(scope);
    }

    fn markAllReadIn(&mut self, kind: i32, id: i64) {
        self.mark_all_read_in(Scope::from_qml(kind, id));
    }

    fn mark_all_read_in(&mut self, scope: Scope) {
        let Some(ctx) = self.context() else { return };
        let done = match scope {
            Scope::Feed(feed_id) => ctx
                .write(|db| worker::apply_local_mark_feed_read(db, feed_id))
                .transpose()
                .ok()
                .flatten()
                .is_some(),
            Scope::Category(category_id) => ctx
                .write(|db| worker::apply_local_mark_category_read(db, category_id))
                .transpose()
                .ok()
                .flatten()
                .is_some(),
            _ => {
                let Some(filter) = scope.to_filter() else {
                    return;
                };
                let ids: Vec<EntryId> = ctx
                    .read(|db| store::entry_ids_matching(db.conn(), filter).unwrap_or_default())
                    .unwrap_or_default();
                ctx.write(|db| worker::apply_local_status_bulk(db, &ids, EntryStatus::Read))
                    .transpose()
                    .ok()
                    .flatten()
                    .is_some()
            }
        };
        if done {
            self.reload_fresh();
            self.announce_local_change(&ctx);
            ctx.send(Command::FlushOutbox);
        }
    }

    fn is_ready(&self) -> bool {
        self.scope.is_some()
    }

    fn id_at(&self, row: i32) -> Option<EntryId> {
        usize::try_from(row)
            .ok()
            .and_then(|i| self.rows.get(i))
            .map(|r| EntryId(r.id))
    }

    fn setScope(&mut self, kind: i32, id: i64) {
        let scope = Scope::from_qml(kind, id);
        let returning = self.scope == Some(scope) && scope.keeps_place();
        self.scope = Some(scope);
        if returning {
            self.reload();
        } else {
            self.reload_fresh();
        }
    }

    fn refresh(&mut self) {
        self.reload();
    }

    fn setSearch(&mut self, text: QString) {
        let text = text.to_string();
        if text == self.search {
            return;
        }
        self.search = text;
        if self.scope == Some(Scope::Search) {
            self.reload_fresh();
        }
    }

    fn setSearchFilter(&mut self, feed: i64, unread: bool, starred: bool, since: i64) {
        let filter = store::SearchFilter {
            feed: (feed != 0).then_some(vuo_core::model::FeedId(feed)),
            unread,
            starred,
            since: (since != 0).then_some(since),
        };
        if filter == self.search_filter {
            return;
        }
        self.search_filter = filter;
        if self.scope == Some(Scope::Search) {
            self.reload_fresh();
        }
    }

    fn entryIdAt(&self, row: i32) -> i64 {
        usize::try_from(row)
            .ok()
            .and_then(|i| self.rows.get(i))
            .map_or(0, |r| r.id)
    }

    /// Re-read rows from mirror, KEEPING rows on screen.
    ///
    /// Row no longer matching list (read on Unread, unstarred on Favourites)
    /// stays, drawn in new state, until reader asks for fresh list; else it
    /// vanishes on next poll and rows below jump under thumb. Rows LEAVE only
    /// on manual refresh (`requestSync`), scope change, or "mark all as read"
    /// (via `reload_fresh`), and off Unread and All when reader hides their
    /// feed. Rows still ARRIVE here (sync landing while open
    /// shows new articles); kept row mirror lost (server deleted) goes.
    ///
    /// Rows that stay keep their order → only rows that left removed, only
    /// arrivals inserted, so rows on screen hold still. Rows that swapped
    /// places → full reset.
    ///
    /// Returns true when model RESET (costs reader scroll position).
    pub fn reload(&mut self) -> bool {
        self.reload_keeping(true)
    }

    fn reload_fresh(&mut self) -> bool {
        self.limit = PAGE_SIZE;
        self.reload_keeping(false)
    }

    fn window(&self) -> i64 {
        if self.limit < PAGE_SIZE {
            PAGE_SIZE
        } else {
            self.limit
        }
    }

    fn loadMore(&mut self) {
        if !self.hasMore {
            return;
        }
        self.limit = self.window().saturating_add(PAGE_SIZE);
        self.reload();
    }

    fn reload_keeping(&mut self, keep_shown: bool) -> bool {
        let Some(ctx) = self.context() else {
            return false;
        };
        let Some(scope) = self.scope else {
            return false;
        };

        let epoch = ctx.signal().refresh_epoch();
        let keep_shown = keep_shown && epoch == self.seen_refresh_epoch;
        self.seen_refresh_epoch = epoch;

        let Some(filter) = scope.to_filter() else {
            return self.search_in_background(&ctx, keep_shown);
        };
        self.forget_search(&ctx);

        let shown: Vec<i64> = if keep_shown {
            self.rows.iter().map(|r| r.id).collect()
        } else {
            Vec::new()
        };

        let window = self.window();
        let mut full_window = false;
        let entries = ctx
            .read(|db| {
                let mut entries =
                    store::list_entries(db.conn(), filter, window, 0).unwrap_or_default();
                full_window = i64::try_from(entries.len()).unwrap_or(i64::MAX) >= window;
                let listed: HashSet<i64> = entries.iter().map(|e| e.id.get()).collect();
                let hidden = match filter {
                    store::EntryFilter::Unread | store::EntryFilter::All => {
                        store::hidden_feeds(db.conn()).unwrap_or_default()
                    }
                    _ => Vec::new(),
                };
                for id in shown {
                    if listed.contains(&id) {
                        continue;
                    }
                    if let Ok(Some(entry)) = store::entry_list_row(db.conn(), EntryId(id)) {
                        if !hidden.contains(&entry.feed_id) {
                            entries.push(entry);
                        }
                    }
                }
                entries
            })
            .unwrap_or_default();
        let mut rows: Vec<EntryRow> = entries.iter().map(EntryRow::from).collect();
        rows.sort_by_key(|r| (std::cmp::Reverse(r.published), std::cmp::Reverse(r.id)));

        self.set_has_more(full_window);
        self.publish(&ctx, rows, Publish::Reset)
    }

    fn set_has_more(&mut self, more: bool) {
        if more != self.hasMore {
            self.hasMore = more;
            self.hasMoreChanged();
        }
    }

    fn publish(&mut self, ctx: &AppContext, rows: Vec<EntryRow>, how: Publish) -> bool {
        let chrome = ctx.feed_chrome();
        let chrome_moved = !std::rc::Rc::ptr_eq(&self.feed_chrome, &chrome);
        self.feed_chrome = chrome;

        let reset = publish_rows_as(self, rows, how);
        if !reset && chrome_moved {
            self.redraw_all_rows();
        }
        reset
    }

    fn search_in_background(&mut self, ctx: &AppContext, keep_shown: bool) -> bool {
        self.set_has_more(false);
        if keep_shown && self.search_ticket.is_some() {
            self.search_stale = true;
            return false;
        }
        self.search_stale = false;
        let fresh = !keep_shown;
        let ticket = ctx
            .database()
            .filter(|_| SearchQuery::parse(&self.search).is_some())
            .and_then(|database| {
                ctx.searcher().submit(SearchRequest {
                    database: database.to_owned(),
                    query: self.search.clone(),
                    filter: self.search_filter,
                })
            });
        let Some(ticket) = ticket else {
            self.forget_search(ctx);
            return self.show_found(ctx, Found::default(), fresh);
        };
        self.search_ticket = Some(ticket);
        self.search_fresh = fresh;
        self.set_search_state(fresh, true);
        false
    }

    fn pollSearch(&mut self) -> bool {
        self.take_search().is_some()
    }

    fn take_search(&mut self) -> Option<bool> {
        let ticket = self.search_ticket?;
        let ctx = self.context()?;
        match ctx.searcher().poll(ticket) {
            SearchPoll::Pending => None,
            SearchPoll::Superseded => {
                self.search_ticket = None;
                self.set_search_state(false, false);
                None
            }
            SearchPoll::Ready(found) => {
                self.search_ticket = None;
                self.set_search_state(false, false);
                let fresh = self.search_fresh;
                let reset = self.show_found(&ctx, found, fresh);
                if self.search_stale {
                    self.search_in_background(&ctx, true);
                }
                Some(reset)
            }
        }
    }

    fn forget_search(&mut self, ctx: &AppContext) {
        self.search_stale = false;
        if let Some(ticket) = self.search_ticket.take() {
            ctx.searcher().cancel(ticket);
        }
        self.set_search_state(false, false);
    }

    fn set_search_state(&mut self, busy: bool, pending: bool) {
        if (busy, pending) != (self.searchBusy, self.searchPending) {
            self.searchBusy = busy;
            self.searchPending = pending;
            self.searchStateChanged();
        }
    }

    fn show_found(&mut self, ctx: &AppContext, found: Found, fresh: bool) -> bool {
        let before = (self.matches, self.groups);
        if fresh {
            self.groups = SearchGroups::default();
        }
        self.search_found = found.matches;
        self.search_feeds = found.feeds;
        self.matches = store::SearchCounts::of(&self.search_found, &self.search_feeds);
        if before != (self.matches, self.groups) {
            self.matchesChanged();
        }
        let rows = self.search_rows(ctx);
        self.publish(ctx, rows, Publish::Search)
    }

    fn chrome_for(&self, feed_id: i64) -> Option<&crate::context::FeedChrome> {
        self.feed_chrome.get(&feed_id)
    }

    fn redraw_all_rows(&mut self) {
        let Some(last) = self
            .rows
            .len()
            .checked_sub(1)
            .and_then(|n| i32::try_from(n).ok())
        else {
            return;
        };
        let first = QAbstractListModel::row_index(self, 0);
        let last = QAbstractListModel::row_index(self, last);
        QAbstractListModel::data_changed(self, first, last);
    }

    /// Update one row in place after local mutation, no full reload.
    pub fn mark_row(&mut self, id: EntryId, unread: Option<bool>, starred: Option<bool>) {
        let Some(index) = self.rows.iter().position(|r| r.id == id.get()) else {
            return;
        };
        self.mark_row_at(index, unread, starred);
        if unread.is_some() {
            self.countChanged();
        }
    }

    fn mark_row_at(&mut self, index: usize, unread: Option<bool>, starred: Option<bool>) {
        if let Some(row) = self.rows.get_mut(index) {
            if let Some(u) = unread {
                row.unread = u;
            }
            if let Some(s) = starred {
                row.starred = s;
            }
        }
        let Ok(i) = i32::try_from(index) else { return };
        let model_index = QAbstractListModel::row_index(self, i);
        QAbstractListModel::data_changed(self, model_index, model_index);
    }

    /// The rows as they stand, in display order.
    #[must_use]
    pub fn rows(&self) -> &[EntryRow] {
        &self.rows
    }
}

impl RowList for EntryModel {
    type Row = EntryRow;

    fn rows_held(&self) -> &[EntryRow] {
        &self.rows
    }

    fn rows_held_mut(&mut self) -> &mut Vec<EntryRow> {
        &mut self.rows
    }

    fn row_id(row: &EntryRow) -> i64 {
        row.id
    }

    fn emit_count_changed(&mut self) {
        self.countChanged();
    }
}

impl QAbstractListModel for EntryModel {
    fn row_count(&self) -> i32 {
        i32::try_from(self.rows.len()).unwrap_or(i32::MAX)
    }

    fn data(&self, index: QModelIndex, role: i32) -> QVariant {
        let Ok(i) = usize::try_from(index.row()) else {
            return QVariant::default();
        };
        let Some(row) = self.rows.get(i) else {
            return QVariant::default();
        };

        match role {
            ROLE_ID => row.id.into(),
            ROLE_FEED_ID => row.feed_id.into(),
            ROLE_TITLE => QString::from(row.title.clone()).into(),
            ROLE_AUTHOR => QString::from(row.author.clone()).into(),
            ROLE_UNREAD => row.unread.into(),
            ROLE_STARRED => row.starred.into(),
            ROLE_PUBLISHED => row.published.into(),
            ROLE_READING_TIME => row.reading_time.into(),
            ROLE_URL => QString::from(row.url.clone()).into(),
            ROLE_FEED_NAME => self
                .chrome_for(row.feed_id)
                .map(|c| c.name.clone())
                .unwrap_or_default()
                .into(),
            ROLE_FEED_ICON => self
                .chrome_for(row.feed_id)
                .map(|c| c.icon_uri.clone())
                .unwrap_or_default()
                .into(),
            ROLE_MATCH_KIND => QString::from(row.match_kind).into(),
            ROLE_TITLE_STYLED => QString::from(row.title_styled.clone()).into(),
            ROLE_FEED_NAME_STYLED => QString::from(row.feed_styled.clone()).into(),
            ROLE_EXCERPT => QString::from(row.excerpt.clone()).into(),
            ROLE_UNREAD_COUNT => row.unread_count.into(),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> HashMap<i32, QByteArray> {
        let mut names = HashMap::new();
        names.insert(ROLE_ID, "entryId".into());
        names.insert(ROLE_FEED_ID, "feedId".into());
        names.insert(ROLE_TITLE, "title".into());
        names.insert(ROLE_AUTHOR, "author".into());
        names.insert(ROLE_UNREAD, "unread".into());
        names.insert(ROLE_STARRED, "starred".into());
        names.insert(ROLE_PUBLISHED, "published".into());
        names.insert(ROLE_READING_TIME, "readingTime".into());
        names.insert(ROLE_URL, "url".into());
        names.insert(ROLE_FEED_NAME, "feedName".into());
        names.insert(ROLE_FEED_ICON, "feedIcon".into());
        names.insert(ROLE_MATCH_KIND, "matchKind".into());
        names.insert(ROLE_TITLE_STYLED, "titleStyled".into());
        names.insert(ROLE_FEED_NAME_STYLED, "feedNameStyled".into());
        names.insert(ROLE_EXCERPT, "excerpt".into());
        names.insert(ROLE_UNREAD_COUNT, "unreadCount".into());
        names
    }
}

/// Model roles for [`FeedModel`], one per [`FeedRow`] field; reuses [`ROLE_ID`]
/// for feed id.
///
/// `title`: [`FeedRow::title`]. FOREIGN TEXT: `Text.PlainText`.
pub const ROLE_FEED_TITLE: i32 = USER_ROLE + 1;
/// `unreadCount`: [`FeedRow::unread`].
pub const ROLE_FEED_UNREAD: i32 = USER_ROLE + 2;
/// `errorMessage`: [`FeedRow::error`].
pub const ROLE_FEED_ERROR: i32 = USER_ROLE + 3;
/// `categoryId`: [`FeedRow::category_id`].
pub const ROLE_FEED_CATEGORY: i32 = USER_ROLE + 4;
/// "Fetch original content" for every entry of this feed, server-side.
pub const ROLE_FEED_CRAWLER: i32 = USER_ROLE + 5;
/// The server has stopped refreshing this feed.
pub const ROLE_FEED_DISABLED: i32 = USER_ROLE + 6;
/// Keep this feed out of the global unread list.
pub const ROLE_FEED_HIDDEN: i32 = USER_ROLE + 7;
/// `data:` URI for feed icon; empty when mirror has none.
///
/// Separate from [`ROLE_FEED_ICON`] though same content: role numbers per
/// model, both number from `USER_ROLE` independently.
pub const ROLE_FEED_ICON_URI: i32 = USER_ROLE + 8;

/// `PartialEq` for same reason as [`EntryRow`]: reload finding held list must
/// not reset model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedRow {
    /// The server's id for the feed.
    pub id: i64,
    /// FOREIGN TEXT: the feed's name.
    pub title: String,
    /// How many of its entries are unread in the mirror.
    pub unread: i32,
    /// Non-empty when server last failed to refresh feed. Foreign text: plain
    /// only.
    pub error: String,
    /// The feed's category, or 0 when it has none.
    pub category_id: i64,
    /// See [`ROLE_FEED_CRAWLER`].
    pub crawler: bool,
    /// See [`ROLE_FEED_DISABLED`].
    pub disabled: bool,
    /// See [`ROLE_FEED_HIDDEN`].
    pub hide_globally: bool,
    /// Feed icon as `data:` URI, or empty. Built from bytes already in mirror:
    /// drawing fetches nothing (§9.3).
    ///
    /// `QString` from shared chrome map: this row and every entry list drawing
    /// same feed share one buffer (see [`crate::context::FeedChrome`]).
    pub icon_uri: QString,
}

/// Feed list, and feed-level actions: subscribe, unsubscribe, edit, mark read.
#[derive(QObject, Default)]
pub struct FeedModel {
    base: qt_base_class!(trait QAbstractListModel),
    count: qt_property!(i32; READ row_count NOTIFY countChanged),
    countChanged: qt_signal!(),
    refresh: qt_method!(fn(&mut self)),
    feedIdAt: qt_method!(fn(&self, row: i32) -> i64),
    pollSync: qt_method!(fn(&mut self) -> bool),
    markFeedRead: qt_method!(fn(&mut self, row: i32)),
    findFeeds: qt_method!(fn(&mut self, address: QString)),
    /// Feeds the server found where reader has to choose: `{ title, url }` each,
    /// FOREIGN TEXT, plain text only. Empty once shown, see `foundFeedsShown`.
    pub foundFeeds: qt_property!(QVariantList; NOTIFY foundFeedsChanged),
    foundFeedsShown: qt_method!(fn(&mut self)),
    foundFeedsChanged: qt_signal!(),
    subscribe: qt_method!(fn(&mut self, feed_url: QString)),
    unsubscribe: qt_method!(fn(&mut self, feed_id: i64)),
    updateFeed: qt_method!(
        fn(
            &mut self,
            feed_id: i64,
            title: QString,
            category_id: i64,
            crawler: bool,
            disabled: bool,
            hide_globally: bool,
        ) -> bool
    ),
    /// What failed at the server and hasn't been shown yet: `"find"` (no feed at
    /// that address), `"subscribe"`, `"unsubscribe"`, `"save"` (feed settings),
    /// or empty. Stays until a page has shown it, see
    /// `failureShown`.
    pub failedAction: qt_property!(QString; NOTIFY failureChanged),
    /// The server's reason for `failedAction`; for `"find"` the address. FOREIGN TEXT: plain text only.
    pub failedReason: qt_property!(QString; NOTIFY failureChanged),
    failureShown: qt_method!(fn(&mut self)),
    failureChanged: qt_signal!(),

    rows: Vec<FeedRow>,
    underway: HashMap<i64, EditsUnderway>,
    seen_generation: u64,
    ctx: Option<std::rc::Rc<AppContext>>,
}

struct EditsUnderway {
    answers_due: usize,
    as_sent: FeedRow,
}

impl std::fmt::Debug for FeedModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedModel").finish_non_exhaustive()
    }
}

impl FeedModel {
    /// Give model context explicitly, load list. Tests only; QML-built model
    /// uses installed context.
    pub fn attach(&mut self, ctx: std::rc::Rc<AppContext>) {
        self.ctx = Some(ctx);
        self.reload();
    }

    fn context(&self) -> Option<std::rc::Rc<AppContext>> {
        self.ctx.clone().or_else(crate::context::current)
    }

    fn pollSync(&mut self) -> bool {
        let Some(ctx) = self.context() else {
            return false;
        };
        let edits_answered = self.drain_notices(ctx.signal());
        let generation = ctx.signal().generation();
        if generation == self.seen_generation && !edits_answered {
            return false;
        }
        self.seen_generation = generation;
        self.reload();
        true
    }

    fn markFeedRead(&mut self, row: i32) {
        let Some(ctx) = self.context() else { return };
        let Some(feed_id) = self.id_at(row) else {
            return;
        };
        let done = ctx
            .write(|db| worker::apply_local_mark_feed_read(db, feed_id))
            .transpose()
            .ok()
            .flatten()
            .is_some();
        if done {
            self.reload();
            ctx.signal().bump_seen(&mut self.seen_generation);
            ctx.send(Command::FlushOutbox);
        }
    }

    fn findFeeds(&mut self, address: QString) {
        let Some(ctx) = self.context() else { return };
        let typed = address.to_string();
        let typed = typed.trim();
        if typed.is_empty() {
            return;
        }
        let address = if typed.contains("://") {
            typed.to_owned()
        } else {
            format!("https://{typed}")
        };
        ctx.send(Command::FindFeeds { address });
    }

    fn show_found_feeds(&mut self, feeds: Vec<vuo_core::model::FoundFeed>) {
        self.foundFeeds = feeds
            .into_iter()
            .map(|feed| {
                let mut row = QVariantMap::default();
                row.insert("title".into(), QString::from(feed.title).into());
                row.insert("url".into(), QString::from(feed.url.as_str()).into());
                QVariant::from(row)
            })
            .collect();
        self.foundFeedsChanged();
    }

    fn foundFeedsShown(&mut self) {
        self.show_found_feeds(Vec::new());
    }

    fn subscribe(&mut self, feed_url: QString) {
        let Some(ctx) = self.context() else { return };
        let url = feed_url.to_string();
        if url.trim().is_empty() {
            return;
        }
        ctx.send(Command::Subscribe { feed_url: url });
    }

    fn unsubscribe(&mut self, feed_id: i64) {
        let Some(ctx) = self.context() else { return };
        let Some(at) = self.rows.iter().position(|r| r.id == feed_id) else {
            return;
        };
        self.renew_row(at);
        ctx.send(Command::Unsubscribe { feed_id });
    }

    fn renew_row(&mut self, at: usize) {
        let (Ok(index), Some(row)) = (i32::try_from(at), self.rows.get(at).cloned()) else {
            return;
        };
        QAbstractListModel::begin_remove_rows(self, index, index);
        self.rows.remove(at);
        QAbstractListModel::end_remove_rows(self);
        QAbstractListModel::begin_insert_rows(self, index, index);
        self.rows.insert(at, row);
        QAbstractListModel::end_insert_rows(self);
    }

    fn id_at(&self, row: i32) -> Option<i64> {
        usize::try_from(row)
            .ok()
            .and_then(|i| self.rows.get(i))
            .map(|r| r.id)
    }

    fn updateFeed(
        &mut self,
        feed_id: i64,
        title: QString,
        category_id: i64,
        crawler: bool,
        disabled: bool,
        hide_globally: bool,
    ) -> bool {
        let Some(ctx) = self.context() else {
            return false;
        };
        let underway = self.underway.get(&feed_id);
        let answers_due = underway.map_or(0, |edits| edits.answers_due);
        let Some(mut feed) = underway
            .map(|edits| &edits.as_sent)
            .or_else(|| self.rows.iter().find(|r| r.id == feed_id))
            .cloned()
        else {
            return false;
        };

        let title = title.to_string();
        let trimmed = title.trim();
        let mut update = vuo_core::api::client::FeedPatch::default();
        if !trimmed.is_empty() && trimmed != feed.title {
            trimmed.clone_into(&mut feed.title);
            update.title = Some(trimmed.to_owned());
        }
        if category_id > 0 && category_id != feed.category_id {
            feed.category_id = category_id;
            update.category_id = Some(category_id);
        }
        if crawler != feed.crawler {
            feed.crawler = crawler;
            update.crawler = Some(crawler);
        }
        if disabled != feed.disabled {
            feed.disabled = disabled;
            update.disabled = Some(disabled);
        }
        if hide_globally != feed.hide_globally {
            feed.hide_globally = hide_globally;
            update.hide_globally = Some(hide_globally);
        }
        if update.is_empty() {
            return false;
        }
        if !ctx.send(Command::UpdateFeed { feed_id, update }) {
            return false;
        }
        self.underway.insert(
            feed_id,
            EditsUnderway {
                answers_due: answers_due.saturating_add(1),
                as_sent: feed,
            },
        );
        true
    }

    fn edit_answered(&mut self, feed_id: i64) {
        if let Some(edits) = self.underway.get_mut(&feed_id) {
            edits.answers_due = edits.answers_due.saturating_sub(1);
            if edits.answers_due == 0 {
                self.underway.remove(&feed_id);
            }
        }
    }

    fn drain_notices(&mut self, signal: &crate::context::SyncSignal) -> bool {
        let mut edits_answered = false;
        let owned = |notice: &Notice| {
            matches!(
                notice,
                Notice::FeedUpdated { .. }
                    | Notice::FeedsFound { .. }
                    | Notice::Subscribed { .. }
                    | Notice::Unsubscribed { .. }
            )
        };
        while let Some(notice) = signal.take_notice(owned) {
            match notice {
                Notice::FeedUpdated {
                    feed_id,
                    ok,
                    message,
                } => {
                    edits_answered = true;
                    self.edit_answered(feed_id);
                    if !ok {
                        self.set_failure("save", message);
                    }
                }
                Notice::FeedsFound { address, feeds } if feeds.is_empty() => {
                    self.set_failure("find", address);
                }
                Notice::FeedsFound { feeds, .. } => self.show_found_feeds(feeds),
                Notice::Subscribed { ok: false, message } => {
                    self.set_failure("subscribe", message);
                }
                Notice::Unsubscribed { ok: false, message } => {
                    self.set_failure("unsubscribe", message);
                }
                _ => {}
            }
        }
        edits_answered
    }

    fn set_failure(&mut self, action: &str, reason: String) {
        self.failedAction = QString::from(action);
        self.failedReason = QString::from(reason);
        self.failureChanged();
    }

    fn failureShown(&mut self) {
        self.set_failure("", String::new());
    }

    fn refresh(&mut self) {
        self.reload();
    }

    fn feedIdAt(&self, row: i32) -> i64 {
        usize::try_from(row)
            .ok()
            .and_then(|i| self.rows.get(i))
            .map_or(0, |r| r.id)
    }

    /// Re-read feed list. True when model RESET (costs reader place); mirrors
    /// [`EntryModel::reload`].
    pub fn reload(&mut self) -> bool {
        let Some(ctx) = self.context() else {
            return false;
        };
        let chrome = ctx.feed_chrome();
        let rows: Vec<FeedRow> = ctx
            .read(|db| {
                let counts = store::unread_counts_by_feed(db.conn()).unwrap_or_default();
                store::feeds(db.conn())
                    .unwrap_or_default()
                    .iter()
                    .map(|f| FeedRow {
                        id: f.id.get(),
                        title: f.title.clone(),
                        unread: i32::try_from(counts.get(&f.id.get()).copied().unwrap_or(0))
                            .unwrap_or(i32::MAX),
                        error: f.parsing_error_message.clone(),
                        category_id: f.category_id.map_or(0, vuo_core::model::CategoryId::get),
                        crawler: f.crawler,
                        disabled: f.disabled,
                        hide_globally: f.hide_globally,
                        icon_uri: chrome
                            .get(&f.id.get())
                            .map(|c| c.icon_uri.clone())
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        publish_rows(self, rows)
    }

    /// The rows as they stand, in display order.
    #[must_use]
    pub fn rows(&self) -> &[FeedRow] {
        &self.rows
    }
}

impl RowList for FeedModel {
    type Row = FeedRow;

    fn rows_held(&self) -> &[FeedRow] {
        &self.rows
    }

    fn rows_held_mut(&mut self) -> &mut Vec<FeedRow> {
        &mut self.rows
    }

    fn row_id(row: &FeedRow) -> i64 {
        row.id
    }

    fn emit_count_changed(&mut self) {
        self.countChanged();
    }
}

impl QAbstractListModel for FeedModel {
    fn row_count(&self) -> i32 {
        i32::try_from(self.rows.len()).unwrap_or(i32::MAX)
    }

    fn data(&self, index: QModelIndex, role: i32) -> QVariant {
        let Ok(i) = usize::try_from(index.row()) else {
            return QVariant::default();
        };
        let Some(row) = self.rows.get(i) else {
            return QVariant::default();
        };
        match role {
            ROLE_ID => row.id.into(),
            ROLE_FEED_TITLE => QString::from(row.title.clone()).into(),
            ROLE_FEED_UNREAD => row.unread.into(),
            ROLE_FEED_ERROR => QString::from(row.error.clone()).into(),
            ROLE_FEED_CATEGORY => row.category_id.into(),
            ROLE_FEED_CRAWLER => row.crawler.into(),
            ROLE_FEED_DISABLED => row.disabled.into(),
            ROLE_FEED_HIDDEN => row.hide_globally.into(),
            ROLE_FEED_ICON_URI => row.icon_uri.clone().into(),
            _ => QVariant::default(),
        }
    }

    fn role_names(&self) -> HashMap<i32, QByteArray> {
        let mut names = HashMap::new();
        names.insert(ROLE_ID, "feedId".into());
        names.insert(ROLE_FEED_TITLE, "title".into());
        names.insert(ROLE_FEED_UNREAD, "unreadCount".into());
        names.insert(ROLE_FEED_ERROR, "errorMessage".into());
        names.insert(ROLE_FEED_CATEGORY, "categoryId".into());
        names.insert(ROLE_FEED_CRAWLER, "crawler".into());
        names.insert(ROLE_FEED_DISABLED, "feedDisabled".into());
        names.insert(ROLE_FEED_HIDDEN, "hideGlobally".into());
        names.insert(ROLE_FEED_ICON_URI, "feedIcon".into());
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::SyncSignal;

    fn attached() -> (tempfile::TempDir, std::rc::Rc<AppContext>, EntryModel) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = vuo_core::db::Database::open(&dir.path().join("m.sqlite")).expect("mirror");
        let ctx = crate::context::context_for_test(
            db,
            url::Url::parse("https://unreachable.invalid/").expect("url"),
        );
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        (dir, ctx, model)
    }

    #[test]
    fn a_failure_that_changed_nothing_still_repaints_and_still_speaks() {
        let (_dir, ctx, mut model) = attached();

        model.requestSync();
        assert!(model.seen_running, "the pull raised the spinner");

        let before = ctx.signal().generation();
        ctx.signal().set_running(false);
        ctx.signal().post(Notice::SyncFailed {
            auth: false,
            message: "could not reach the server".to_owned(),
        });
        assert_eq!(
            ctx.signal().generation(),
            before,
            "nothing changed the mirror"
        );

        assert!(
            !model.pollSync(),
            "the mirror did not move, so the lists have nothing to reload"
        );
        assert!(
            !model.seen_running,
            "but the poll must report the spinner stopping"
        );
        assert_eq!(model.syncError.to_string(), "could not reach the server");
        assert!(!model.syncErrorIsAuth);

        ctx.signal().post(Notice::SyncFailed {
            auth: true,
            message: String::new(),
        });
        assert!(!model.pollSync());
        assert!(model.syncErrorIsAuth);
        assert_eq!(model.syncError.to_string(), "");
    }

    #[test]
    fn a_refresh_that_no_account_can_serve_says_why() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = worker::AppPaths::under(dir.path());
        worker::save_account(
            &paths.account,
            &worker::Account {
                server_url: "ftp://h.example/".to_owned(),
                token: "k".to_owned(),
                ..worker::Account::default()
            },
        )
        .expect("account");
        let mut model = EntryModel::default();

        model.request_sync_with(crate::context::refresh(&paths));

        assert!(
            model.syncError.to_string().starts_with("address|"),
            "the list must name the reason: {:?}",
            model.syncError.to_string()
        );
        assert!(!model.syncErrorIsAuth);
        assert!(!model.is_syncing(), "nothing is under way");

        let first = model.syncErrorSerial;
        model.request_sync_with(crate::context::refresh(&paths));
        assert_ne!(model.syncErrorSerial, first, "refused again, told again");

        let (_dir, ctx, _) = attached();
        model.attach(ctx);
        model.pollSync();
        assert_eq!(model.syncError.to_string(), "", "the account works now");
    }

    #[test]
    fn the_spinner_stops_even_when_no_poll_lands_mid_sync() {
        let (_dir, ctx, mut model) = attached();

        model.requestSync();
        assert!(ctx.signal().is_running(), "the pull raised the spinner");

        ctx.signal().set_running(false);

        assert_ne!(
            model.seen_running,
            ctx.signal().is_running(),
            "the poll must see a transition it can report, or `syncing` keeps \
             the last value QML was told"
        );
        model.pollSync();
        assert!(!model.seen_running, "and it reports it");
    }

    fn failed(message: &str) -> Notice {
        Notice::SyncFailed {
            auth: false,
            message: message.to_owned(),
        }
    }

    #[test]
    fn every_list_hears_how_the_last_sync_ended() {
        let (_dir, ctx, mut unread) = attached();
        let mut all = EntryModel::default();
        all.attach(std::rc::Rc::clone(&ctx));

        ctx.signal().post(failed("no route"));
        for model in [&mut unread, &mut all] {
            model.pollSync();
            assert_eq!(model.syncError.to_string(), "no route");
        }
        let first = unread.syncErrorSerial;

        ctx.signal().post(failed("no route"));
        unread.pollSync();
        assert_ne!(
            unread.syncErrorSerial, first,
            "the same words again are another failure"
        );

        ctx.signal().clear_failure();
        for model in [&mut unread, &mut all] {
            model.pollSync();
            assert_eq!(model.syncError.to_string(), "", "a sync that worked");
        }
    }

    #[test]
    fn a_refresh_from_any_list_clears_the_failure_the_page_shows() {
        let (_dir, ctx, mut unread) = attached();
        let mut all = EntryModel::default();
        all.attach(std::rc::Rc::clone(&ctx));
        ctx.signal().post(Notice::SyncFailed {
            auth: true,
            message: String::new(),
        });
        unread.pollSync();
        assert!(unread.syncErrorIsAuth);

        all.requestSync();
        unread.pollSync();
        assert!(!unread.syncErrorIsAuth);
    }

    #[test]
    fn another_pages_notice_and_a_failed_sync_do_not_push_each_other_out() {
        let signal = SyncSignal::default();
        let tested = Notice::ConnectionTested {
            test: 1,
            ok: true,
            message: "alice".to_owned(),
            old_version: None,
        };
        signal.post(tested.clone());
        signal.post(failed("no route"));

        let mut model = EntryModel::default();
        model.read_last_sync(&signal);
        assert_eq!(model.syncError.to_string(), "no route");
        assert_eq!(signal.take_notice(|_| true), Some(tested));
    }
}

#[cfg(test)]
mod row_decoration_tests {
    use super::*;
    use vuo_core::model::{Entry, EntryStatus, Feed, FeedId, Icon, IconId, ImageFormat};

    fn seeded() -> (tempfile::TempDir, std::rc::Rc<AppContext>) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.sqlite");
        let mut db = vuo_core::db::Database::open(&path).expect("mirror");

        let png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52,
        ];

        db.with_tx(|tx| {
            store::upsert_icon(
                tx,
                &Icon {
                    id: IconId(5),
                    format: ImageFormat::Png,
                    bytes: png.clone(),
                    dimensions: Some((1, 1)),
                },
            )?;
            store::upsert_feed(
                tx,
                &Feed {
                    id: FeedId(1),
                    category_id: None,
                    title: "Tagesschau".to_owned(),
                    site_url: None,
                    feed_url: None,
                    icon_id: Some(IconId(5)),
                    checked_at: None,
                    parsing_error_message: String::new(),
                    parsing_error_count: 0,
                    disabled: false,
                    hide_globally: false,
                    crawler: true,
                },
                1,
            )?;
            store::upsert_entry(
                tx,
                &Entry {
                    id: EntryId(7),
                    feed_id: FeedId(1),
                    status: EntryStatus::Unread,
                    starred: false,
                    title: "Island".to_owned(),
                    url: None,
                    comments_url: None,
                    author: String::new(),
                    content: String::new(),
                    published_at: None,
                    created_at: None,
                    changed_at: None,
                    reading_time: 2,
                    tags: Vec::new(),
                    enclosures: Vec::new(),
                },
                1,
                store::Arrival::Quiet,
            )
        })
        .expect("seed");

        let instance = url::Url::parse("https://miniflux.example/").expect("url");
        let ctx = crate::context::context_for_test(db, instance);
        (dir, ctx)
    }

    fn feed_settings() -> (tempfile::TempDir, std::rc::Rc<AppContext>, FeedModel) {
        let (dir, ctx) = seeded();
        let mut feeds = FeedModel::default();
        feeds.attach(std::rc::Rc::clone(&ctx));
        (dir, ctx, feeds)
    }

    fn set_crawler(feeds: &mut FeedModel, on: bool) -> bool {
        feeds.updateFeed(1, QString::from("Tagesschau"), 0, on, false, false)
    }

    fn mirror_crawler_off(ctx: &AppContext) {
        ctx.write(|db| {
            db.with_tx(|tx| Ok(tx.execute("UPDATE feeds SET crawler = 0", [])?))
                .expect("the worker writes what the server took")
        });
    }

    fn answer(ctx: &AppContext, feeds: &mut FeedModel, ok: bool) {
        ctx.signal().post(Notice::FeedUpdated {
            feed_id: 1,
            ok,
            message: String::new(),
        });
        feeds.pollSync();
    }

    #[test]
    fn a_switch_flipped_back_before_the_server_answers_is_sent_too() {
        let (_dir, ctx, mut feeds) = feed_settings();
        assert!(set_crawler(&mut feeds, false), "off");
        assert!(!set_crawler(&mut feeds, false), "off is on its way");
        assert!(set_crawler(&mut feeds, true), "and back on");

        mirror_crawler_off(&ctx);
        answer(&ctx, &mut feeds, true);
        assert!(!set_crawler(&mut feeds, true), "on is still on its way");
        assert!(set_crawler(&mut feeds, false), "off once more");
    }

    #[test]
    fn every_feed_setting_flipped_back_early_is_sent_too() {
        let (_dir, _ctx, mut feeds) = feed_settings();
        let mut send = |title: &str, category, disabled, hidden| {
            feeds.updateFeed(1, QString::from(title), category, true, disabled, hidden)
        };
        assert!(send("News", 3, true, true));
        assert!(!send("News", 3, true, true));
        assert!(send("Tagesschau", 3, true, true));
        assert!(send("Tagesschau", 4, true, true));
        assert!(send("Tagesschau", 3, true, true));
        assert!(send("Tagesschau", 3, false, true));
        assert!(send("Tagesschau", 3, false, false));
    }

    #[test]
    fn an_answered_feed_edit_is_measured_against_the_mirror_again() {
        let (_dir, ctx, mut feeds) = feed_settings();
        assert!(set_crawler(&mut feeds, false));
        answer(&ctx, &mut feeds, false);
        assert!(set_crawler(&mut feeds, false), "refused, so sent again");

        mirror_crawler_off(&ctx);
        answer(&ctx, &mut feeds, true);
        assert!(!set_crawler(&mut feeds, false), "taken, so not sent again");
    }

    #[test]
    fn an_entry_row_carries_its_feed_name_and_icon() {
        let (_dir, ctx) = seeded();
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);

        assert_eq!(model.row_count(), 1, "the seeded entry is unread");

        let row = model.rows().first().expect("one row");
        let chrome = model.chrome_for(row.feed_id).cloned().unwrap_or_default();
        assert_eq!(
            chrome.name.to_string(),
            "Tagesschau",
            "the row must name the feed it came from"
        );
        let icon = chrome.icon_uri.to_string();
        assert!(
            icon.starts_with("data:image/png;base64,"),
            "and carry its icon as a data URI, got {icon:?}"
        );

        let names = <EntryModel as QAbstractListModel>::role_names(&model);
        for (role, name) in [(ROLE_FEED_NAME, "feedName"), (ROLE_FEED_ICON, "feedIcon")] {
            assert_eq!(
                names.get(&role).map(ToString::to_string),
                Some(name.to_owned()),
                "QML reaches this role by name"
            );
        }
    }

    #[test]
    fn every_list_draws_from_one_feed_chrome_map() {
        let (_dir, ctx) = seeded();

        let mut unread = EntryModel::default();
        unread.attach(std::rc::Rc::clone(&ctx));
        unread.setScope(0, 0);
        let mut all = EntryModel::default();
        all.attach(std::rc::Rc::clone(&ctx));
        all.setScope(2, 0);
        let mut feeds = FeedModel::default();
        feeds.attach(std::rc::Rc::clone(&ctx));

        let held = ctx.feed_chrome();
        assert!(
            std::rc::Rc::ptr_eq(&held, &ctx.feed_chrome()),
            "asking twice at the same generation must not build it twice"
        );
        assert!(
            std::rc::Rc::ptr_eq(&held, &unread.feed_chrome)
                && std::rc::Rc::ptr_eq(&held, &all.feed_chrome),
            "every entry list must hold the one map, not a copy of it"
        );
        let from_feed_list = feeds
            .rows()
            .first()
            .map(|r| r.icon_uri.clone())
            .unwrap_or_default();
        let from_chrome = held.get(&1).map(|c| c.icon_uri.clone()).unwrap_or_default();
        assert!(
            !from_chrome.to_slice().is_empty(),
            "the fixture must have an icon for this to say anything"
        );
        assert_eq!(
            from_feed_list.to_slice().as_ptr(),
            from_chrome.to_slice().as_ptr(),
            "the feed list must share the entry lists' icon, not copy it"
        );

        ctx.signal().bump();
        assert!(
            std::rc::Rc::ptr_eq(&held, &ctx.feed_chrome()),
            "a bump that did not change a feed must hand back the same map"
        );

        ctx.write(|db| {
            db.with_tx(|tx| {
                store::upsert_feed(
                    tx,
                    &Feed {
                        id: FeedId(1),
                        category_id: None,
                        title: "Tagesschau 24".to_owned(),
                        site_url: None,
                        feed_url: None,
                        icon_id: Some(IconId(5)),
                        checked_at: None,
                        parsing_error_message: String::new(),
                        parsing_error_count: 0,
                        disabled: false,
                        hide_globally: false,
                        crawler: true,
                    },
                    2,
                )
            })
        })
        .expect("borrow")
        .expect("rename");
        ctx.signal().bump();

        let after = ctx.feed_chrome();
        assert!(
            !std::rc::Rc::ptr_eq(&held, &after),
            "a renamed feed must move the map"
        );
        assert_eq!(
            after.get(&1).map(|c| c.name.to_string()),
            Some("Tagesschau 24".to_owned())
        );

        unread.reload();
        assert_eq!(
            unread.chrome_for(1).map(|c| c.name.to_string()),
            Some("Tagesschau 24".to_owned()),
            "the list must pick the new name up"
        );
    }

    #[test]
    fn a_feed_row_carries_the_settings_the_editor_edits() {
        let (_dir, ctx) = seeded();
        let mut model = FeedModel::default();
        model.attach(std::rc::Rc::clone(&ctx));

        assert_eq!(model.row_count(), 1);
        let row = model.rows().first().expect("one row");
        assert!(row.crawler, "the seeded feed has the crawler on");
        assert!(!row.disabled);
        assert!(!row.hide_globally);
        let icon = row.icon_uri.to_string();
        assert!(
            icon.starts_with("data:image/png;base64,"),
            "a feed row must carry its icon as a data URI, got {icon:?}"
        );
        let names = <FeedModel as QAbstractListModel>::role_names(&model);
        for (role, name) in [
            (ROLE_FEED_CRAWLER, "crawler"),
            (ROLE_FEED_DISABLED, "feedDisabled"),
            (ROLE_FEED_HIDDEN, "hideGlobally"),
            (ROLE_FEED_ICON_URI, "feedIcon"),
        ] {
            assert_eq!(
                names.get(&role).map(ToString::to_string),
                Some(name.to_owned()),
                "QML reaches this role by name, and the editor's push needs it"
            );
        }
    }

    fn unread_entry(id: i64) -> Entry {
        Entry {
            id: EntryId(id),
            feed_id: FeedId(1),
            status: EntryStatus::Unread,
            starred: false,
            title: format!("entry {id}"),
            url: None,
            comments_url: None,
            author: String::new(),
            content: String::new(),
            published_at: None,
            created_at: None,
            changed_at: None,
            reading_time: 1,
            tags: Vec::new(),
            enclosures: Vec::new(),
        }
    }

    fn put(ctx: &AppContext, entry: &Entry) {
        ctx.write(|db| db.with_tx(|tx| store::upsert_entry(tx, entry, 1, store::Arrival::Quiet)))
            .expect("the mirror")
            .expect("upsert");
    }

    fn ids(model: &EntryModel) -> Vec<i64> {
        model.rows().iter().map(|r| r.id).collect()
    }

    fn settle(model: &mut EntryModel) -> bool {
        let ticket = model.search_ticket.expect("a search is running");
        let ctx = model.context().expect("a context");
        assert!(
            ctx.searcher()
                .wait_found(ticket, std::time::Duration::from_secs(30)),
            "the search thread answers"
        );
        model
            .take_search()
            .expect("the answer lands on the next poll")
    }

    #[test]
    fn a_row_read_elsewhere_stays_listed_until_the_reader_refreshes() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));

        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        assert_eq!(ids(&model), vec![7, 5], "newest first");

        ctx.write(|db| worker::apply_local_status(db, EntryId(5), EntryStatus::Read))
            .expect("the mirror")
            .expect("mark read");
        ctx.signal().bump();
        assert!(model.pollSync(), "the poll must notice the bump");
        assert_eq!(
            ids(&model),
            vec![7, 5],
            "the row the reader has read must stay on the list"
        );
        assert!(
            !model.rows().get(1).expect("row 5").unread,
            "but it must show as read"
        );
        assert_eq!(model.unread_total(), 1, "the cover's count is the mirror's");

        put(&ctx, &unread_entry(3));
        ctx.signal().bump();
        assert!(model.pollSync());
        assert_eq!(
            ids(&model),
            vec![7, 5, 3],
            "new rows still arrive, and a kept row sits where it did"
        );

        ctx.signal().mark_refreshed();
        ctx.signal().bump();
        assert!(model.pollSync());
        assert_eq!(
            ids(&model),
            vec![7, 3],
            "a manual refresh is the one thing that takes a read row off Unread"
        );
    }

    #[test]
    fn a_refresh_that_brings_and_takes_rows_moves_only_those_rows() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        put(&ctx, &unread_entry(3));
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        assert_eq!(ids(&model), vec![7, 5, 3]);

        ctx.write(|db| worker::apply_local_status(db, EntryId(5), EntryStatus::Read))
            .expect("the mirror")
            .expect("mark read");
        let mut renamed = unread_entry(3);
        renamed.title = "entry 3, renamed".to_owned();
        put(&ctx, &renamed);
        put(&ctx, &unread_entry(9));
        put(&ctx, &unread_entry(8));
        put(&ctx, &unread_entry(4));
        ctx.signal().mark_refreshed();
        ctx.signal().bump();

        assert!(
            !model.reload(),
            "rows that stay hold still: no reset to throw the reader to the top"
        );
        assert_eq!(
            ids(&model),
            vec![9, 8, 7, 4, 3],
            "read row gone, arrivals in place"
        );
        assert_eq!(
            model.rows().last().expect("row 3").title,
            "entry 3, renamed",
            "a row that stayed shows what changed in it"
        );
    }

    #[test]
    fn a_bump_that_leaves_the_rows_alone_does_not_reset_the_list() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));

        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        assert_eq!(ids(&model), vec![7, 5], "newest first");

        model.setRead(1, true);
        assert!(
            !model.rows().get(1).expect("row 5").unread,
            "the tap itself shows immediately"
        );

        ctx.signal().bump();
        assert!(
            !model.reload(),
            "a reload that finds the same articles in the same places must not \
             reset the model: a reset takes the reader back to the top"
        );
        assert_eq!(ids(&model), vec![7, 5], "and it keeps the rows either way");

        ctx.write(|db| worker::apply_local_status(db, EntryId(7), EntryStatus::Read))
            .expect("the mirror")
            .expect("mark read");
        assert!(
            !model.reload(),
            "a row whose state changed is redrawn, not re-laid out"
        );
        assert!(
            !model.rows().first().expect("row 7").unread,
            "and it does show its new state"
        );

        put(&ctx, &unread_entry(3));
        assert!(
            !model.reload(),
            "an article arriving is inserted, not a reset: the reader stays where they are"
        );
        assert_eq!(ids(&model), vec![7, 5, 3]);
    }

    #[test]
    fn a_feed_whose_count_moved_is_redrawn_rather_than_re_laid_out() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        let mut feeds = FeedModel::default();
        feeds.attach(std::rc::Rc::clone(&ctx));
        let before = feeds.rows().first().expect("the seeded feed").unread;

        ctx.write(|db| worker::apply_local_status(db, EntryId(5), EntryStatus::Read))
            .expect("the mirror")
            .expect("mark read");
        assert!(
            !feeds.reload(),
            "the same feeds in the same places must not reset the list"
        );
        assert_eq!(
            feeds.rows().first().expect("the seeded feed").unread,
            before - 1,
            "but the count must be redrawn"
        );
    }

    #[test]
    fn a_scope_change_shows_only_what_matches_it() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);

        model.setRead(1, true);
        assert_eq!(ids(&model), vec![7, 5]);

        model.setScope(0, 0);
        assert_eq!(
            ids(&model),
            vec![7],
            "re-scoping must not carry the finished row over"
        );
    }

    #[test]
    fn a_kept_row_the_mirror_no_longer_has_is_dropped() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        model.setRead(1, true);
        assert_eq!(ids(&model), vec![7, 5]);

        ctx.write(|db| db.with_tx(|tx| store::delete_entry(tx, EntryId(5))))
            .expect("the mirror")
            .expect("delete");
        ctx.signal().bump();
        assert!(model.pollSync());
        assert_eq!(
            ids(&model),
            vec![7],
            "a row that is not in the mirror cannot be kept on a list of it"
        );
    }

    #[test]
    fn hiding_a_feed_takes_its_articles_off_unread_and_all_only() {
        let (_dir, ctx) = seeded();
        ctx.write(|db| {
            db.with_tx(|tx| {
                tx.execute("INSERT INTO feeds (id, title) VALUES (2, 'Stays')", [])?;
                Ok(())
            })
        })
        .expect("the mirror")
        .expect("a second feed");
        let mut other = unread_entry(5);
        other.feed_id = FeedId(2);
        put(&ctx, &other);

        let mut unread = EntryModel::default();
        let mut all = EntryModel::default();
        let mut starred = EntryModel::default();
        ctx.write(|db| worker::apply_local_starred(db, EntryId(7), true))
            .expect("the mirror")
            .expect("star");
        for (model, kind) in [(&mut unread, 0), (&mut all, 2), (&mut starred, 1)] {
            model.attach(std::rc::Rc::clone(&ctx));
            model.setScope(kind, 0);
        }
        unread.setRead(1, true);
        starred.setStarred(0, false);
        assert_eq!(ids(&unread), vec![7, 5]);
        assert_eq!(ids(&all), vec![7, 5]);

        let hide = vuo_core::api::client::FeedPatch {
            hide_globally: Some(true),
            ..Default::default()
        };
        ctx.write(|db| db.with_tx(|tx| worker::apply_feed_patch(tx, 1, &hide)))
            .expect("the mirror")
            .expect("hide");
        ctx.signal().bump();
        for model in [&mut unread, &mut all, &mut starred] {
            assert!(model.pollSync());
        }

        assert_eq!(
            ids(&unread),
            vec![5],
            "the hidden feed goes, a read article of another stays"
        );
        assert_eq!(ids(&all), vec![5]);
        assert_eq!(
            ids(&starred),
            vec![7],
            "Favourites shows hidden feeds, and keeps the star just taken off"
        );
    }

    #[test]
    fn a_manual_refresh_on_one_tab_starts_every_tab_over() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        let mut unread = EntryModel::default();
        unread.attach(std::rc::Rc::clone(&ctx));
        unread.setScope(0, 0);
        let mut all = EntryModel::default();
        all.attach(std::rc::Rc::clone(&ctx));
        all.setScope(2, 0);

        unread.setRead(1, true);
        assert_eq!(ids(&unread), vec![7, 5]);
        assert!(all.pollSync(), "the other tab hears about the change");
        assert_eq!(ids(&all), vec![7, 5], "and All lists everything anyway");

        ctx.signal().mark_refreshed();
        ctx.signal().bump();
        assert!(unread.pollSync());
        assert_eq!(
            ids(&unread),
            vec![7],
            "a refresh is asked of the app, not of a tab"
        );
    }

    #[test]
    fn marking_a_feed_read_reaches_the_other_lists() {
        let (_dir, ctx) = seeded();
        let mut unread = EntryModel::default();
        unread.attach(std::rc::Rc::clone(&ctx));
        unread.setScope(0, 0);
        unread.pollSync();
        let mut feeds = FeedModel::default();
        feeds.attach(std::rc::Rc::clone(&ctx));
        feeds.pollSync();

        feeds.markFeedRead(0);
        assert_eq!(feeds.rows().first().expect("the seeded feed").unread, 0);
        assert!(!feeds.pollSync(), "the feed list shows it already");

        assert!(unread.pollSync(), "the Unread tab hears of it at once");
        assert!(!unread.rows().first().expect("the seeded entry").unread);
    }

    #[test]
    fn a_tap_right_after_a_sync_still_lets_its_articles_in() {
        let (_dir, ctx) = seeded();
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);
        model.pollSync();
        put(&ctx, &unread_entry(9));
        ctx.signal().bump();

        model.setStarred(0, true);

        assert!(model.pollSync(), "the sync is still news to this list");
        assert_eq!(ids(&model), vec![9, 7]);

        model.setStarred(0, true);
        assert!(!model.pollSync(), "its own tap alone is not");
    }

    #[test]
    fn a_full_window_can_be_extended_until_the_mirror_runs_out() {
        let (_dir, ctx) = seeded();

        let extra = PAGE_SIZE + 10;
        ctx.write(|db| {
            db.with_tx(|tx| {
                for n in 0..extra {
                    store::upsert_entry(
                        tx,
                        &Entry {
                            id: EntryId(1000 + n),
                            feed_id: FeedId(1),
                            status: EntryStatus::Unread,
                            starred: false,
                            title: format!("Entry {n}"),
                            url: None,
                            comments_url: None,
                            author: String::new(),
                            content: String::new(),
                            published_at: None,
                            created_at: None,
                            changed_at: None,
                            reading_time: 1,
                            tags: Vec::new(),
                            enclosures: Vec::new(),
                        },
                        1,
                        store::Arrival::Quiet,
                    )?;
                }
                Ok(())
            })
        })
        .transpose()
        .expect("seed a page and a bit")
        .expect("seed a page and a bit");

        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);

        assert_eq!(
            i64::from(model.row_count()),
            PAGE_SIZE,
            "the list must open on ONE page, not on the whole mirror"
        );
        assert!(
            model.hasMore,
            "a window the mirror filled completely may have more behind it, \
             and a list that says otherwise strands every row past the first \
             page"
        );

        model.loadMore();
        assert_eq!(
            i64::from(model.row_count()),
            extra + 1,
            "the second page must bring the rest in"
        );
        assert!(
            !model.hasMore,
            "a window the mirror could not fill is proof there is nothing \
             behind it; saying otherwise leaves the list asking forever"
        );

        let before = model.row_count();
        model.loadMore();
        assert_eq!(model.row_count(), before);
    }

    #[test]
    fn a_new_scope_goes_back_to_one_page() {
        let (_dir, ctx) = seeded();
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(0, 0);

        model.limit = PAGE_SIZE * 4;
        model.setScope(2, 0);

        assert_eq!(
            model.limit, PAGE_SIZE,
            "a new scope is a new list, and it opens at one page"
        );
    }

    #[test]
    fn a_search_filter_narrows_the_results_and_searches_again_when_it_changes() {
        let (_dir, ctx) = seeded();
        let mut unread = unread_entry(5);
        unread.title = "Harbour at dusk".to_owned();
        put(&ctx, &unread);
        let mut starred = unread_entry(6);
        starred.title = "Harbour lights".to_owned();
        starred.status = EntryStatus::Read;
        starred.starred = true;
        starred.feed_id = FeedId(2);
        put(&ctx, &starred);
        ctx.write(|db| {
            db.conn()
                .execute("UPDATE entries SET published_at = 5000 WHERE id = 6", [])
        })
        .expect("the mirror")
        .expect("dated");

        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);
        assert_eq!(ids(&model), vec![6, 5], "no filter: both");

        model.setSearchFilter(0, true, false, 0);
        settle(&mut model);
        assert_eq!(ids(&model), vec![5], "unread only");

        model.setSearchFilter(0, false, true, 0);
        settle(&mut model);
        assert_eq!(ids(&model), vec![6], "favourites only");

        model.setSearchFilter(1, false, false, 0);
        settle(&mut model);
        assert_eq!(ids(&model), vec![5], "one feed only");

        model.setSearchFilter(0, false, false, 5000);
        settle(&mut model);
        assert_eq!(ids(&model), vec![6], "from a date on");

        model.setSearchFilter(0, false, false, 5000);
        assert!(
            model.search_ticket.is_none(),
            "the same filter again starts no search"
        );

        model.setSearchFilter(0, false, false, 0);
        settle(&mut model);
        assert_eq!(ids(&model), vec![6, 5], "filters off: both again");
    }

    fn harbour_context() -> (tempfile::TempDir, std::rc::Rc<AppContext>) {
        let (dir, ctx) = seeded();
        let mut harbour = unread_entry(5);
        harbour.title = "Harbour at dusk".to_owned();
        put(&ctx, &harbour);
        let mut walk = unread_entry(6);
        walk.content = "<p>A walk by the <b>harbour</b></p>".to_owned();
        put(&ctx, &walk);
        (dir, ctx)
    }

    #[test]
    fn a_search_model_lists_what_its_text_matches() {
        let (_dir, ctx) = harbour_context();
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        assert!(model.is_ready(), "a search with no text is still a list");
        assert_eq!(ids(&model), Vec::<i64>::new(), "no text, no results");

        model.setSearch("HARBOUR".into());
        settle(&mut model);
        assert_eq!(
            ids(&model),
            vec![5, 6],
            "title hits before body hits, whatever their dates"
        );
        assert_eq!(
            (
                model.title_matches(),
                model.feed_matches(),
                model.text_matches()
            ),
            (1, 0, 1)
        );
        let found = model.rows();
        assert_eq!(found[0].match_kind, "title");
        assert_eq!(found[0].title_styled, "<b>Harbour</b> at dusk");
        assert_eq!(
            found[0].excerpt, "",
            "a title hit shows its match in the title"
        );
        assert_eq!(found[1].match_kind, "text");
        assert_eq!(found[1].title_styled, "entry 6");
        assert_eq!(
            found[1].excerpt, "A walk by the <b>harbour</b>",
            "a body hit shows the text around the match, the match in bold"
        );
        assert_eq!(found[1].feed_styled, "Tagesschau");

        model.setSearch("harbour walk".into());
        settle(&mut model);
        assert_eq!(ids(&model), vec![6], "every term must match");
        assert_eq!(
            (
                model.title_matches(),
                model.feed_matches(),
                model.text_matches()
            ),
            (0, 0, 1),
            "and the counts follow the search"
        );
    }

    #[test]
    fn a_search_model_lists_a_feed_its_text_names() {
        let (_dir, ctx) = harbour_context();
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("tagesschau".into());
        settle(&mut model);
        assert_eq!(ids(&model), vec![-1], "the feed, not its three articles");
        let feed = &model.rows()[0];
        assert_eq!(feed.match_kind, "feed");
        assert_eq!(feed.feed_id, 1, "what the row opens");
        assert_eq!(feed.title, "Tagesschau");
        assert_eq!(feed.title_styled, "<b>Tagesschau</b>");
        assert_eq!(feed.unread_count, 3, "as the feed list counts it");
        assert!(feed.unread, "drawn at full strength, as the feed list does");
        assert_eq!(
            (
                model.title_matches(),
                model.feed_matches(),
                model.text_matches()
            ),
            (0, 1, 0)
        );
        model.setSearch("tagesschau island".into());
        settle(&mut model);
        assert_eq!(
            ids(&model),
            Vec::<i64>::new(),
            "a feed's name and an article's title do not add up to a match"
        );

        model.setSearch("a".into());
        settle(&mut model);
        assert_eq!(
            model
                .rows()
                .iter()
                .map(|r| (r.match_kind, r.id < 0))
                .collect::<Vec<_>>(),
            vec![
                ("title", false),
                ("title", false),
                ("feed", true),
                ("text", false)
            ]
        );
    }

    #[test]
    fn a_search_set_before_its_scope_runs_and_other_lists_ignore_it() {
        let (_dir, ctx) = harbour_context();
        let mut early = EntryModel::default();
        early.attach(std::rc::Rc::clone(&ctx));
        early.setSearch("dusk".into());
        early.setScope(5, 0);
        settle(&mut early);
        assert_eq!(ids(&early), vec![5]);
        early.setScope(5, 0);
        settle(&mut early);
        assert_eq!(ids(&early), vec![5]);

        let mut unread = EntryModel::default();
        unread.attach(std::rc::Rc::clone(&ctx));
        unread.setSearch("dusk".into());
        unread.setScope(0, 0);
        assert_eq!(ids(&unread), vec![7, 6, 5]);
        assert!(
            unread.rows().iter().all(|r| r.match_kind.is_empty()
                && r.title_styled.is_empty()
                && r.excerpt.is_empty()),
            "and draws no search marks"
        );
        assert_eq!(unread.title_matches(), 0);
    }

    #[test]
    fn a_search_shows_a_page_of_each_group_and_more_on_request() {
        let (_dir, ctx) = seeded();
        for id in 100..145 {
            let mut entry = unread_entry(id);
            entry.title = format!("Harbour {id}");
            put(&ctx, &entry);
        }
        for id in 200..203 {
            let mut entry = unread_entry(id);
            entry.content = "<p>by the harbour</p>".to_owned();
            put(&ctx, &entry);
        }

        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);
        let shown = |m: &EntryModel| (m.title_shown(), m.feed_shown(), m.text_shown());

        assert_eq!(
            model.title_matches(),
            45,
            "the header counts the whole group"
        );
        assert_eq!(shown(&model), (5, 0, 3), "and the list shows five of it");
        assert_eq!(
            ids(&model),
            (140..145).rev().chain([202, 201, 200]).collect::<Vec<_>>(),
            "the newest five titles, then the body hits"
        );
        assert!(!model.hasMore, "a search does not page as a whole");
        assert_eq!(model.title_next_load(), 10, "the button offers ten more");

        model.loadMoreIn("title".into());
        assert_eq!(shown(&model), (15, 0, 3));
        assert_eq!(model.rows()[14].id, 130, "the next ten, under the first");
        assert_eq!(model.rows()[15].id, 202, "and the next group after them");
        assert_eq!(model.title_next_load(), 20, "then twenty more");
        assert_eq!(model.text_next_load(), 10, "in that group only");

        model.loadMoreIn("title".into());
        assert_eq!(shown(&model), (35, 0, 3));
        assert_eq!(model.title_next_load(), 0, "then the rest");

        model.reload();
        settle(&mut model);
        assert_eq!(shown(&model), (35, 0, 3));

        model.loadMoreIn("title".into());
        assert_eq!(shown(&model), (45, 0, 3));
        assert_eq!(model.row_count(), 48);

        model.loadMoreIn("author".into());
        assert_eq!(model.row_count(), 48);

        model.search = "harbour 12".to_owned();
        model.reload_fresh();
        assert!(!settle(&mut model), "a new search is rows out and rows in");
        assert_eq!(model.title_matches(), 11, "112 and 120 to 129");
        assert_eq!(model.title_shown(), 5, "a new search starts over");
        model.reload();
        assert!(!settle(&mut model), "and so is a re-read");

        model.loadMoreIn("title".into());
        model.setSearch("harbour 1".into());
        settle(&mut model);
        assert_eq!(model.title_matches(), 46);
        assert_eq!(shown(&model), (5, 0, 0));
        assert_eq!(model.title_next_load(), 10);

        let mut unread = EntryModel::default();
        unread.attach(std::rc::Rc::clone(&ctx));
        unread.setScope(0, 0);
        let before = unread.row_count();
        unread.loadMoreIn("title".into());
        assert_eq!(unread.row_count(), before);
    }

    #[test]
    fn coming_back_to_a_feed_keeps_the_pages_already_loaded() {
        let (_dir, ctx) = seeded();
        for id in 0..PAGE_SIZE * 2 {
            put(&ctx, &unread_entry(1000 + id));
        }
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(3, 1);
        model.loadMore();
        let loaded = ids(&model);
        assert_eq!(loaded.len(), 300);

        ctx.write(|db| worker::apply_local_status(db, EntryId(1001), EntryStatus::Read))
            .expect("the mirror")
            .expect("mark read");
        model.setScope(3, 1);
        assert_eq!(ids(&model), loaded, "the reader goes on where they were");
        assert!(
            model.rows().iter().any(|r| r.id == 1001 && !r.unread),
            "and the article they opened shows as read at once"
        );

        model.setScope(3, 2);
        model.setScope(3, 1);
        assert_eq!(
            i64::from(model.row_count()),
            PAGE_SIZE,
            "another feed in between makes it a new list"
        );
    }

    #[test]
    fn coming_back_to_a_search_keeps_the_rows_load_more_brought() {
        let (_dir, ctx) = seeded();
        for id in 100..140 {
            put(&ctx, &unread_entry(id));
        }
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("entry".into());
        settle(&mut model);
        model.loadMoreIn("title".into());
        let loaded = ids(&model);
        assert_eq!(loaded.len(), 15);

        model.setScope(5, 0);
        assert!(!model.searchBusy, "no spinner over the results");
        settle(&mut model);
        assert_eq!(ids(&model), loaded, "all fifteen, not the first five");
    }

    #[test]
    fn a_search_pages_through_the_feeds_it_found() {
        let (_dir, ctx) = seeded();
        for id in 300..312 {
            let feed = Feed {
                id: FeedId(id),
                category_id: None,
                title: format!("Harbour {id}"),
                site_url: None,
                feed_url: None,
                icon_id: None,
                checked_at: None,
                parsing_error_message: String::new(),
                parsing_error_count: 0,
                disabled: false,
                hide_globally: id == 300,
                crawler: false,
            };
            ctx.write(|db| db.with_tx(|tx| store::upsert_feed(tx, &feed, 1)))
                .expect("the mirror")
                .expect("upsert");
        }
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);

        assert_eq!(model.feed_matches(), 12, "hidden ones too");
        assert_eq!(model.feed_shown(), 5);
        assert_eq!(ids(&model), vec![-300, -301, -302, -303, -304]);
        assert_eq!(model.feed_next_load(), 10);

        model.loadMoreIn("feed".into());
        assert_eq!(model.feed_shown(), 12, "no more than there are");
        assert_eq!(ids(&model), (300..312).map(|id| -id).collect::<Vec<_>>());
        assert_eq!(model.feed_next_load(), 20);

        model.setSearch("harbour 30".into());
        settle(&mut model);
        assert_eq!(model.feed_matches(), 10);
        assert_eq!(model.feed_shown(), 5);
    }

    fn replay(held: &[i64], fresh: &[i64], steps: &[Step]) -> Vec<i64> {
        let mut rows = held.to_vec();
        for step in steps {
            match *step {
                Step::Remove(first, last) => {
                    assert!(first <= last && last < rows.len(), "{step:?} on {rows:?}");
                    rows.drain(first..=last);
                }
                Step::Insert(first, last) => {
                    assert!(first <= last && first <= rows.len(), "{step:?} on {rows:?}");
                    rows.splice(first..first, fresh[first..=last].iter().copied());
                }
            }
        }
        rows
    }

    #[test]
    fn rows_that_left_and_arrived_are_all_the_steps_turning_held_into_fresh() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for _ in 0..2000 {
            let held: Vec<i64> = (0..40_i64).rev().filter(|_| next(3) > 0).collect();
            let fresh: Vec<i64> = (0..48_i64)
                .rev()
                .filter(|id| {
                    if held.contains(id) {
                        next(4) > 0
                    } else {
                        next(5) == 0
                    }
                })
                .collect();
            let steps = ordered_steps(&held, &fresh).expect("same order, unique ids");
            assert_eq!(
                replay(&held, &fresh, &steps),
                fresh,
                "{held:?} -> {fresh:?}"
            );
            let moved = steps.iter().map(|step| match *step {
                Step::Remove(first, last) | Step::Insert(first, last) => last - first + 1,
            });
            let kept = held.iter().filter(|id| fresh.contains(id)).count();
            assert_eq!(
                moved.sum::<usize>(),
                held.len() - kept + fresh.len() - kept,
                "rows that stay are never removed and put back"
            );
        }
    }

    #[test]
    fn rows_that_swapped_places_or_repeat_are_left_to_a_reset() {
        assert_eq!(ordered_steps(&[3, 2, 1], &[3, 1, 2]), None, "moved");
        assert_eq!(ordered_steps(&[3, 3], &[3]), None, "held twice");
        assert_eq!(ordered_steps(&[3], &[4, 4, 3]), None, "fresh twice");
        assert_eq!(
            ordered_steps(&[2, 1], &[2, 1]),
            Some(Vec::new()),
            "nothing to do"
        );
        assert_eq!(
            ordered_steps(&[5, 4, 3, 2, 1], &[7, 6, 4, 2, 0]),
            Some(vec![
                Step::Remove(4, 4),
                Step::Remove(2, 2),
                Step::Remove(0, 0),
                Step::Insert(0, 1),
                Step::Insert(4, 4),
            ]),
            "removals bottom up, then arrivals top down: each index holds when it runs"
        );
    }

    #[test]
    fn an_added_run_of_rows_is_found_and_nothing_else_is() {
        assert_eq!(inserted_run(&[1, 2, 9], &[1, 2, 3, 4, 9]), Some((2, 2)));
        assert_eq!(
            inserted_run(&[1, 2], &[1, 2, 3]),
            Some((2, 1)),
            "at the end"
        );
        assert_eq!(
            inserted_run(&[2, 3], &[1, 2, 3]),
            Some((0, 1)),
            "at the top"
        );
        assert_eq!(inserted_run(&[], &[1, 2]), Some((0, 2)), "into nothing");
        assert_eq!(inserted_run(&[1, 2], &[1, 2]), None, "no change");
        assert_eq!(inserted_run(&[1, 2, 3], &[1, 3]), None, "a row left");
        assert_eq!(inserted_run(&[1, 2], &[2, 1, 3]), None, "rows moved");
        assert_eq!(inserted_run(&[1, 3], &[0, 1, 2, 3]), None, "two runs");
        assert_eq!(inserted_run(&[1, 1], &[1, 1, 1]), Some((2, 1)));
    }

    fn harbour_and_walk(ctx: &AppContext) {
        let mut harbour = unread_entry(5);
        harbour.title = "Harbour at dusk".to_owned();
        put(ctx, &harbour);
        let mut walk = unread_entry(6);
        walk.content = "<p>A walk by the harbour</p>".to_owned();
        put(ctx, &walk);
    }

    #[test]
    fn a_search_answers_on_a_later_poll_not_inside_the_call() {
        let (_dir, ctx) = seeded();
        harbour_and_walk(&ctx);
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("dusk".into());
        settle(&mut model);
        assert_eq!(ids(&model), vec![5]);

        model.setSearch("harbour".into());
        assert_eq!(
            ids(&model),
            vec![5],
            "typing returns at once; last answer stays until the new one lands"
        );
        assert!(model.searchBusy, "the list shows the search is running");
        assert!(model.searchPending, "and QML polls for its answer");

        let ticket = model.search_ticket.expect("a search is running");
        assert!(ctx
            .searcher()
            .wait_found(ticket, std::time::Duration::from_secs(30)));
        assert!(model.pollSearch(), "the poll picks the answer up");
        assert_eq!(ids(&model), vec![5, 6]);
        assert!(!model.searchBusy && !model.searchPending);
        assert!(!model.pollSearch(), "and takes it once");
    }

    #[test]
    fn an_older_answer_that_lands_late_is_never_shown() {
        let (_dir, ctx) = seeded();
        harbour_and_walk(&ctx);
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);

        model.setSearch("dusk".into());
        let older = model.search_ticket.expect("a search is running");
        assert!(
            ctx.searcher()
                .wait_found(older, std::time::Duration::from_secs(30)),
            "the older answer is in, not yet polled"
        );
        model.setSearch("walk".into());

        assert!(
            matches!(ctx.searcher().poll(older), SearchPoll::Superseded),
            "a newer search takes the older one's place"
        );
        model.pollSearch();
        assert_ne!(ids(&model), vec![5], "the older answer is not drawn");
        if model.searchPending {
            settle(&mut model);
        }
        assert_eq!(ids(&model), vec![6], "the newer one is");
    }

    #[test]
    fn a_re_read_runs_quietly_and_waits_for_the_scan_in_flight() {
        let (_dir, ctx) = seeded();
        harbour_and_walk(&ctx);
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);

        model.reload();
        assert!(model.searchPending, "a mirror change searches again");
        assert!(
            !model.searchBusy,
            "behind the answer on screen, no spinner over it"
        );
        settle(&mut model);

        model.setSearch("walk".into());
        let typed = model.search_ticket.expect("a search is running");
        model.reload();
        model.reload();
        assert_eq!(
            model.search_ticket,
            Some(typed),
            "mirror changes do not stop the scan in flight and start it over"
        );
        assert!(
            model.searchBusy,
            "a re-read does not hide that typed text is still being searched"
        );
        settle(&mut model);
        assert_eq!(ids(&model), vec![6]);
        assert!(
            model.searchPending && !model.searchBusy,
            "the changes it missed get one quiet search after it"
        );
        settle(&mut model);
        assert_eq!(ids(&model), vec![6]);
        assert!(!model.searchPending, "and no more");
    }

    #[test]
    fn results_that_swap_places_on_a_re_read_do_not_reset_the_list() {
        let (_dir, ctx) = seeded();
        harbour_and_walk(&ctx);
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);
        assert_eq!(ids(&model), vec![5, 6], "title match, then text match");

        let mut renamed = unread_entry(5);
        renamed.content = "<p>Dusk in the harbour</p>".to_owned();
        put(&ctx, &renamed);
        model.reload();
        assert!(!settle(&mut model), "rows out and rows in, no reset");
        assert_eq!(ids(&model), vec![6, 5], "both text matches, newest first");
    }

    #[test]
    fn clearing_the_text_or_leaving_search_stops_the_scan() {
        let (_dir, ctx) = seeded();
        harbour_and_walk(&ctx);
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("harbour".into());
        settle(&mut model);

        model.setSearch("walk".into());
        let running = model.search_ticket.expect("a search is running");
        model.setSearch(" ".into());
        assert_eq!(ids(&model), Vec::<i64>::new(), "empty at once");
        assert!(!model.searchBusy && !model.searchPending);
        assert!(
            matches!(ctx.searcher().poll(running), SearchPoll::Superseded),
            "and the scan for the old text is called off"
        );

        model.setSearch("walk".into());
        let running = model.search_ticket.expect("a search is running");
        model.setScope(0, 0);
        assert!(!model.searchPending);
        assert!(
            matches!(ctx.searcher().poll(running), SearchPoll::Superseded),
            "a list that is no longer a search wants no answer"
        );
        assert_eq!(ids(&model), vec![7, 6, 5], "and draws its own rows");
    }

    #[test]
    fn mark_all_read_in_a_search_marks_nothing() {
        let (_dir, ctx) = seeded();
        put(&ctx, &unread_entry(5));
        let mut model = EntryModel::default();
        model.attach(std::rc::Rc::clone(&ctx));
        model.setScope(5, 0);
        model.setSearch("entry".into());

        model.markAllReadIn(5, 0);

        let unread = ctx
            .read(|db| store::unread_count(db.conn()).expect("count"))
            .expect("the mirror");
        assert_eq!(unread, 2, "nothing was marked");
    }
}
