//! What QML-facing models share.
//!
//! Every model needs: mirror (read, write local mutations), and way to ask
//! worker for few network-only operations.
//!
//! `Rc`, not `Arc`: handed only to `QObject`s, all on Qt thread. Atomic
//! refcount implies sharing that mustn't happen; makes thread-affinity bug
//! compile quietly.

use std::cell::RefCell;
use std::rc::Rc;

use vuo_core::db::Database;

use crate::worker::{Account, AppPaths, Command, Event, Worker};

/// Mirror and worker command channel, shared by every QML-facing object; see
/// module docs.
pub struct AppContext {
    db: Rc<RefCell<Database>>,
    commands: std::sync::mpsc::Sender<Command>,
    instance: url::Url,
    media_policy: std::cell::Cell<i32>,
    mark_read_delay_index: std::cell::Cell<i32>,
    signal: std::sync::Arc<SyncSignal>,
    fingerprint: u64,
    chrome: RefCell<Option<CachedChrome>>,
    searcher: Rc<crate::search::Searcher>,
    database: Option<std::path::PathBuf>,
}

struct CachedChrome {
    generation: u64,
    feeds: Rc<std::collections::HashMap<i64, FeedChrome>>,
}

/// Feed's name and icon as entry list row needs.
///
/// `PartialEq`: rebuild finding same feeds hands back held map (see
/// [`AppContext::feed_chrome`]).
///
/// `QString`, not `String`: whole point of shape. `QString` implicitly shared,
/// clone = refcount bump; `data()` runs per visible row per repaint. As
/// `String` each call re-converts icon (up to 683 KB base64 per call per row;
/// icon ≤ 512 KiB raw). As `QString` every row, list, delegate points at ONE
/// buffer per feed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedChrome {
    /// FOREIGN TEXT: feed's own name, or user's.
    pub name: qmetaobject::QString,
    /// Icon as `data:` URI; empty when mirror has none.
    pub icon_uri: qmetaobject::QString,
}

struct SharedWorker {
    worker: Worker,
    signal: std::sync::Arc<SyncSignal>,
    searcher: Rc<crate::search::Searcher>,
}

impl std::fmt::Debug for AppContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppContext { .. }")
    }
}

impl AppContext {
    #[must_use]
    fn new(db: Database, instance: url::Url, worker: &SharedWorker, fingerprint: u64) -> Rc<Self> {
        let database = db
            .conn()
            .path()
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from);
        Rc::new(AppContext {
            db: Rc::new(RefCell::new(db)),
            commands: worker.worker.sender(),
            instance,
            media_policy: std::cell::Cell::new(crate::settings::MEDIA_ASK),
            mark_read_delay_index: std::cell::Cell::new(crate::settings::MARK_READ_DEFAULT_INDEX),
            signal: std::sync::Arc::clone(&worker.signal),
            fingerprint,
            chrome: RefCell::new(None),
            searcher: Rc::clone(&worker.searcher),
            database,
        })
    }

    /// Which stored account this context was built for.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        self.fingerprint
    }

    /// The worker's change counter and result slots.
    #[must_use]
    pub fn signal(&self) -> &SyncSignal {
        &self.signal
    }

    /// The shared handle, for code that needs to hold on to it.
    #[must_use]
    pub fn signal_handle(&self) -> &std::sync::Arc<SyncSignal> {
        &self.signal
    }

    /// The configured Miniflux origin.
    #[must_use]
    pub fn instance(&self) -> &url::Url {
        &self.instance
    }

    /// The user's Images setting (`settings::MEDIA_*`).
    #[must_use]
    pub fn media_policy(&self) -> i32 {
        self.media_policy.get()
    }

    /// Record Images setting. On start-up and each save.
    pub fn set_media_policy(&self, policy: i32) {
        self.media_policy.set(policy);
    }

    /// The user's "mark read when opened" setting.
    #[must_use]
    pub fn mark_read_delay_index(&self) -> i32 {
        self.mark_read_delay_index.get()
    }

    /// Record it. On start-up and each Settings save.
    pub fn set_mark_read_delay_index(&self, index: i32) {
        self.mark_read_delay_index.set(index);
    }

    /// Borrow mirror for read.
    ///
    /// `None`, not panic, if borrow outstanding. `RefCell` double-borrow
    /// panics; §9.5: panic unwinding into Qt C++ = UB. Every borrow here
    /// fallible; callers degrade.
    pub fn read<T>(&self, f: impl FnOnce(&Database) -> T) -> Option<T> {
        self.db.try_borrow().ok().map(|db| f(&db))
    }

    /// Borrow mirror for write. Same fallibility rule as [`read`](Self::read).
    pub fn write<T>(&self, f: impl FnOnce(&mut Database) -> T) -> Option<T> {
        self.db.try_borrow_mut().ok().map(|mut db| f(&mut db))
    }

    /// The search thread.
    #[must_use]
    pub fn searcher(&self) -> &crate::search::Searcher {
        &self.searcher
    }

    /// Mirror file; `None` for in-memory mirror.
    #[must_use]
    pub fn database(&self) -> Option<&std::path::Path> {
        self.database.as_deref()
    }

    /// Ask worker to do something. `false` if worker stopped.
    pub fn send(&self, command: Command) -> bool {
        self.commands.send(command).is_ok()
    }

    /// Feed names and icons, built once per generation, shared.
    ///
    /// Keyed on SYNC GENERATION, bumped by any mirror change (incl. mark-read,
    /// which can't change name or icon): rebuilds slightly too eagerly.
    /// Deliberate: generation = counter every model agrees on; narrower key
    /// needs own invalidation path through worker, untestable without device.
    /// Cost was per model per bump; now once per bump.
    ///
    /// `Rc` matters as much as cache: callers hold map, don't copy strings;
    /// `Rc::ptr_eq` tells list whether its chrome is still mirror's.
    ///
    /// Hence rebuild finding SAME feeds returns held map, not equal copy. List
    /// redraws every row when map moves (renamed feed changes no row), delegate
    /// rebuilds detail line from font metrics per redraw. Mark-read bumps
    /// generation: without this, cheapest reader action repaints whole list.
    pub fn feed_chrome(&self) -> Rc<std::collections::HashMap<i64, FeedChrome>> {
        let generation = self.signal.generation();
        if let Ok(held) = self.chrome.try_borrow() {
            if let Some(cached) = held.as_ref() {
                if cached.generation == generation {
                    return Rc::clone(&cached.feeds);
                }
            }
        }

        let built: std::collections::HashMap<i64, FeedChrome> = self
            .read(|db| vuo_core::db::store::feed_chrome(db.conn()).unwrap_or_default())
            .unwrap_or_default()
            .into_iter()
            .map(|feed| {
                let icon_uri = feed
                    .icon
                    .map(|(mime, bytes)| data_uri(&mime, &bytes))
                    .unwrap_or_default();
                (
                    feed.feed_id,
                    FeedChrome {
                        name: qmetaobject::QString::from(feed.title),
                        icon_uri,
                    },
                )
            })
            .collect();
        let Ok(mut slot) = self.chrome.try_borrow_mut() else {
            return Rc::new(built);
        };
        let feeds = match slot.take() {
            Some(held) if *held.feeds == built => held.feeds,
            _ => Rc::new(built),
        };
        *slot = Some(CachedChrome {
            generation,
            feeds: Rc::clone(&feeds),
        });
        feeds
    }
}

fn data_uri(mime: &str, bytes: &[u8]) -> qmetaobject::QString {
    use base64::Engine as _;
    if mime == "image/svg+xml" {
        return qmetaobject::QString::default();
    }
    qmetaobject::QString::from(format!(
        "data:{};base64,{}",
        mime,
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<AppContext>>> = const { RefCell::new(None) };
}

thread_local! {
    static WORKER: RefCell<Option<Rc<SharedWorker>>> = const { RefCell::new(None) };
}

/// Start worker and search threads. Called from `main`, before UI.
///
/// Timing is the point, hence separate call. Creating thread from Qt thread
/// after Wayland and GPU stack dlopened kills process on Jolla Phone 2026 (no
/// panic, no Rust diagnostic, just signal); first run reaches that from QML tap
/// (no account until user types one). Created here: costs nothing waiting;
/// account arrives later as channel send. See [`Worker::spawn`] and
/// doc/PROJECT.md §5.
pub fn start_worker() {
    let _ = shared_worker();
}

fn shared_worker() -> Option<Rc<SharedWorker>> {
    let existing = WORKER.with(|w| w.try_borrow().ok().and_then(|slot| slot.clone()));
    if existing.is_some() {
        return existing;
    }

    let signal = std::sync::Arc::new(SyncSignal::default());
    let worker = Worker::spawn(std::sync::Arc::clone(&signal), |event| log_event(&event));
    let searcher = Rc::new(crate::search::Searcher::spawn());
    let shared = Rc::new(SharedWorker {
        worker,
        signal,
        searcher,
    });
    WORKER.with(|w| {
        if let Ok(mut slot) = w.try_borrow_mut() {
            *slot = Some(Rc::clone(&shared));
        }
    });
    Some(shared)
}

/// Install application context, replacing any installed.
///
/// Qt thread only. Prefer [`refresh`] (decides whether replacement warranted);
/// this is raw store behind it.
pub fn install(ctx: Rc<AppContext>) {
    CURRENT.with(|c| {
        if let Ok(mut slot) = c.try_borrow_mut() {
            *slot = Some(ctx);
        }
    });
}

/// Installed context, if any.
///
/// `None` before start-up finishes and in tests: every caller handles absence;
/// unattached QML-constructed model degrades to empty list, no crash.
#[must_use]
pub fn current() -> Option<Rc<AppContext>> {
    CURRENT.with(|c| c.try_borrow().ok().and_then(|slot| slot.clone()))
}

fn fingerprint(paths: &AppPaths, account: &Account) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    account.server_url.hash(&mut hasher);
    account.token.hash(&mut hasher);
    account.use_custom_ca.hash(&mut hasher);
    if account.use_custom_ca {
        std::fs::read(&paths.ca_certificate).ok().hash(&mut hasher);
    }
    hasher.finish()
}

fn log_event(event: &Event) {
    match event {
        Event::SyncFinished { unread, .. } => tracing::info!(unread, "sync finished"),
        Event::CameToFront {
            next_sync_in,
            flush_in,
        } => {
            tracing::info!(?next_sync_in, ?flush_in, "the app came to the front");
        }
        Event::AutomaticWorkRefused { work, retry_in, .. } => tracing::info!(
            ?work,
            ?retry_in,
            "the network does not allow automatic work; it stays due"
        ),
        Event::AuthFailed => tracing::warn!("the server rejected the API key"),
        Event::SyncFailed { message } => tracing::warn!(error = %message, "sync failed"),
        other => tracing::debug!(?other, "sync event"),
    }
}

fn build_from(paths: &AppPaths, account: Account) -> vuo_core::Result<Rc<AppContext>> {
    let server = vuo_core::api::server_address(&account.server_url)?;
    let config = crate::worker::transport_config_for(paths, &account)?;
    tracing::info!("opening the mirror");
    let db = Database::open(&paths.database)?;
    let fingerprint = fingerprint(paths, &account);
    let sync_interval = crate::settings::sync_interval_minutes_for(account.sync_interval_index);
    let retention = crate::settings::retention_seconds_for(account.retention_index);

    let worker = shared_worker().ok_or_else(|| {
        vuo_core::Error::Config("the sync worker thread is not running".to_owned())
    })?;
    tracing::info!("handing the account to the sync worker");
    let configured =
        worker
            .worker
            .send(Command::Configure(Box::new(crate::worker::WorkerAccount {
                database: paths.database.clone(),
                server: server.clone(),
                token: vuo_core::redact::ApiToken::new(account.token),
                transport: config,
            })));
    if !configured {
        return Err(vuo_core::Error::Config(
            "the sync worker thread stopped before it took the account".to_owned(),
        ));
    }

    let ctx = AppContext::new(db, server, &worker, fingerprint);
    ctx.set_media_policy(account.media_policy);
    ctx.set_mark_read_delay_index(account.mark_read_delay_index);
    ctx.send(Command::SetSyncInterval {
        minutes: sync_interval,
    });
    ctx.send(Command::SetRetention { seconds: retention });
    ctx.send(Command::SetWifiOnly {
        enabled: account.wifi_only,
    });
    tracing::info!("the application context is built");
    Ok(ctx)
}

/// Make installed context match account stored at `paths`.
///
/// Installs one when none: the case this exists for. Account file **doesn't
/// exist until user saves one**; building only once at start-up leaves first
/// run with no worker: "Test connection" and pulley Refresh silently do nothing
/// until restart.
///
/// Rebuilds when stored server, key or custom CA certificate changed (worker
/// captures them at spawn); else testing connection after editing address
/// reports on *previous* account.
///
/// Idempotent, cheap when unchanged: account and certificate read and hashed.
///
/// # Errors
///
/// - [`vuo_core::Error::Config`] if account file can't be read or parsed
///   (ordinary before first save), stored server address unusable, configured
///   custom CA unreadable, or worker thread not running / stopped before taking
///   account.
/// - [`vuo_core::Error::Db`] or [`vuo_core::Error::Migration`] if mirror can't
///   open, as for [`Database::open`].
pub fn refresh(paths: &AppPaths) -> vuo_core::Result<Rc<AppContext>> {
    let account = crate::worker::load_account(&paths.account)?;
    let wanted = fingerprint(paths, &account);

    if let Some(existing) = current() {
        if existing.fingerprint() == wanted {
            return Ok(existing);
        }
        tracing::info!("the stored account changed");
    }

    let ctx = build_from(paths, account)?;
    install(Rc::clone(&ctx));
    tracing::info!("the application context is installed");
    Ok(ctx)
}

#[cfg(test)]
pub(crate) fn context_for_test(db: Database, instance: url::Url) -> Rc<AppContext> {
    let worker = shared_worker().expect("the worker thread starts");
    AppContext::new(db, instance, &worker, 0)
}

/// [`refresh`] against standard locations.
///
/// # Errors
///
/// As [`refresh`], and [`vuo_core::Error::Config`] when no data directory.
pub fn refresh_current() -> vuo_core::Result<Rc<AppContext>> {
    let paths = AppPaths::resolve()
        .ok_or_else(|| vuo_core::Error::Config("no data directory".to_owned()))?;
    refresh(&paths)
}

/// Counter worker bumps whenever it changes mirror.
///
/// Not callback registry. QML owns models: Rust has no live list; `QPointer`
/// list means cross-thread lifetime rules untestable without device. Polled
/// atomic avoids both: worker only increments integer, every `QObject` touch
/// stays on Qt thread where poll runs.
#[derive(Debug, Default)]
pub struct SyncSignal {
    generation: std::sync::atomic::AtomicU64,
    running: std::sync::atomic::AtomicBool,
    refresh_epoch: std::sync::atomic::AtomicU64,
    tests: std::sync::atomic::AtomicU64,
    notices: std::sync::Mutex<std::collections::VecDeque<Notice>>,
    last_sync: std::sync::Mutex<SyncOutcome>,
    fetch_outcome: std::sync::Mutex<Option<FetchOutcome>>,
    open_entry: std::sync::atomic::AtomicI64,
    entry_refreshed: std::sync::Mutex<Option<(i64, bool)>>,
}

/// How the last sync ended, as every list and the cover show it.
///
/// State, not one-shot like [`Notice`]: read by several lists, true until next
/// sync ends or user asks for one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncOutcome {
    /// Moves with every change: same failure twice = two failures.
    pub serial: i32,
    /// What went wrong; `None` after a sync that worked, or while the user
    /// waits for the one they asked for.
    pub failure: Option<SyncFailure>,
}

/// See [`Notice::SyncFailed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFailure {
    /// Whether the server rejected the API key.
    pub auth: bool,
    /// What went wrong; empty when `auth` is set. Foreign: plain text.
    pub message: String,
}

/// How a server-side scrape ended, and for which entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchOutcome {
    /// The entry the scrape was asked for.
    pub entry_id: i64,
    /// One of the `FETCH_*` constants in `crate::article`.
    pub status: i32,
    /// Foreign text when server explained failure; else empty. Plain text
    /// (§9.3).
    pub message: String,
}

/// Something the worker produced that a page must display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// `GET /v1/me` answered. `message` is the username, or the error.
    ConnectionTested {
        /// Which test this answers; see [`SyncSignal::next_test`].
        test: u64,
        /// Whether the server accepted the credentials.
        ok: bool,
        /// The username, or the error text.
        message: String,
        /// Server's version when too old to take favourites.
        old_version: Option<String>,
    },
    /// Server looked for feeds at an address and found none, or several to
    /// choose from.
    FeedsFound {
        /// The address asked about.
        address: String,
        /// What it found there. Foreign text.
        feeds: Vec<vuo_core::model::FoundFeed>,
    },
    /// Subscribe finished. `message` = server's error text on failure: foreign,
    /// plain text.
    Subscribed {
        /// Whether the server took the feed.
        ok: bool,
        /// The server's error text on failure; empty on success.
        message: String,
    },
    /// Unsubscribe finished. `message` = server's error text on failure:
    /// foreign, plain text.
    Unsubscribed {
        /// Whether the server accepted the change.
        ok: bool,
        /// The server's error text on failure; empty on success.
        message: String,
    },
    /// Feed settings saved, or not. `message` = server's error text: foreign,
    /// plain text.
    FeedUpdated {
        /// The feed whose settings were sent.
        feed_id: i64,
        /// Whether the server accepted the change.
        ok: bool,
        /// The server's error text on failure; empty on success.
        message: String,
    },
    /// Refresh failed. `message` foreign; plain text.
    ///
    /// `auth` separates "server rejected key" from rest: different asks of user
    /// (fix key vs retry later).
    ///
    /// On `auth` message EMPTY: server's text for rejected key not actionable;
    /// page supplies fixed translated line.
    SyncFailed {
        /// Whether the server rejected the API key.
        auth: bool,
        /// What went wrong; empty when `auth` is set.
        message: String,
    },
}

impl SyncSignal {
    /// The mirror changed. Called from the worker thread, and from the Qt
    /// thread for local changes. Returns the generation this made.
    pub fn bump(&self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel)
            .wrapping_add(1)
    }

    /// [`bump`](Self::bump) by a model that already shows its own change:
    /// moves `seen` along, unless another change it hasn't read came first.
    pub fn bump_seen(&self, seen: &mut u64) {
        let generation = self.bump();
        if seen.wrapping_add(1) == generation {
            *seen = generation;
        }
    }

    /// Leave result for UI. Called from worker thread. A failed sync goes to
    /// [`last_sync_after`](Self::last_sync_after), the rest to
    /// [`take_notice`](Self::take_notice).
    ///
    /// Every subscription or feed change keeps its own notice until taken.
    /// Connection test: only latest counts, replaces its predecessor.
    ///
    /// Poisoned lock ignored, not unwrapped: §9.5 forbids panic unwinding into
    /// Qt frames; dropped notice costs status line, not data.
    pub fn post(&self, notice: Notice) {
        if let Notice::SyncFailed { auth, message } = notice {
            self.set_failure(Some(SyncFailure { auth, message }));
        } else if let Ok(mut held) = self.notices.lock() {
            let tested = |notice: &Notice| matches!(notice, Notice::ConnectionTested { .. });
            if tested(&notice) {
                held.retain(|other| !tested(other));
            }
            held.push_back(notice);
        }
    }

    /// Last sync's failure no longer holds: a sync worked, or user asked for
    /// another.
    pub fn clear_failure(&self) {
        self.set_failure(None);
    }

    fn set_failure(&self, failure: Option<SyncFailure>) {
        if let Ok(mut last) = self.last_sync.lock() {
            if failure.is_some() || last.failure.is_some() {
                last.serial = last.serial.wrapping_add(1);
                last.failure = failure;
            }
        }
    }

    /// How the last sync ended, if that changed since `seen` (a
    /// [`SyncOutcome::serial`]).
    #[must_use]
    pub fn last_sync_after(&self, seen: i32) -> Option<SyncOutcome> {
        let last = self.last_sync.lock().ok()?;
        (last.serial != seen).then(|| last.clone())
    }

    /// Number for a new connection test, never 0.
    ///
    /// Counted here, not per page: two pages test connections, and an answer
    /// may outlive the page that asked.
    #[must_use]
    pub fn next_test(&self) -> u64 {
        self.tests
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1)
    }

    /// Leave a scrape result for the open article. Called from the worker.
    pub fn post_fetch_outcome(&self, outcome: FetchOutcome) {
        if let Ok(mut slot) = self.fetch_outcome.lock() {
            *slot = Some(outcome);
        }
    }

    /// Take scrape result IF addressed to `entry_id`.
    ///
    /// Result for other entry left in place: user may open second article while
    /// first scraping; going back still shows what happened.
    #[must_use]
    pub fn take_fetch_outcome(&self, entry_id: i64) -> Option<FetchOutcome> {
        let mut slot = self.fetch_outcome.lock().ok()?;
        if slot.as_ref().is_some_and(|o| o.entry_id == entry_id) {
            slot.take()
        } else {
            None
        }
    }

    /// Entry whose article is on screen; 0 = none.
    #[must_use]
    pub fn open_entry(&self) -> i64 {
        self.open_entry.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Record that article opened; answer left from an earlier opening is
    /// dropped. Called from Qt thread.
    pub fn set_open_entry(&self, entry_id: i64) {
        if let Ok(mut slot) = self.entry_refreshed.lock() {
            *slot = None;
        }
        self.open_entry
            .store(entry_id, std::sync::atomic::Ordering::Release);
    }

    /// Record that article closed. No-op when another opened since: old page
    /// goes only after its successor is up.
    pub fn close_entry(&self, entry_id: i64) {
        self.open_entry
            .compare_exchange(
                entry_id,
                0,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .ok();
    }

    /// Say that [`Command::RefreshEntry`] is done and whether mirror changed.
    /// Called from worker thread.
    pub fn post_entry_refreshed(&self, entry_id: i64, changed: bool) {
        if let Ok(mut slot) = self.entry_refreshed.lock() {
            *slot = Some((entry_id, changed));
        }
    }

    /// Take that answer IF about `entry_id`: `Some(changed)`.
    #[must_use]
    pub fn take_entry_refreshed(&self, entry_id: i64) -> Option<bool> {
        let mut slot = self.entry_refreshed.lock().ok()?;
        slot.take_if(|(id, _)| *id == entry_id)
            .map(|(_, changed)| changed)
    }

    /// Take oldest pending notice caller owns; the rest stay for their pages.
    /// Called from the Qt thread.
    #[must_use]
    pub fn take_notice(&self, owned: impl Fn(&Notice) -> bool) -> Option<Notice> {
        let mut held = self.notices.lock().ok()?;
        let at = held.iter().position(owned)?;
        held.remove(at)
    }

    /// Raise or lower sync spinner. Raised on Qt thread for user-initiated
    /// sync; lowered by worker when command ends.
    pub fn set_running(&self, running: bool) {
        self.running
            .store(running, std::sync::atomic::Ordering::Release);
    }

    /// Record that the user asked for a fresh list. Called from the Qt thread.
    pub fn mark_refreshed(&self) {
        self.refresh_epoch
            .fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// How many times the user has asked for a fresh list; see `refresh_epoch`.
    #[must_use]
    pub fn refresh_epoch(&self) -> u64 {
        self.refresh_epoch
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// The mirror's change counter, bumped by [`SyncSignal::bump`].
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Whether the sync spinner is up.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_an_article_does_not_close_the_one_opened_after_it() {
        let signal = SyncSignal::default();
        signal.set_open_entry(7);
        signal.set_open_entry(8);
        signal.close_entry(7);
        assert_eq!(signal.open_entry(), 8);
        signal.close_entry(8);
        assert_eq!(signal.open_entry(), 0);
    }

    #[test]
    fn an_answer_nobody_took_is_not_given_to_the_next_opening() {
        let signal = SyncSignal::default();
        signal.set_open_entry(7);
        signal.post_entry_refreshed(7, true);
        signal.close_entry(7);
        signal.set_open_entry(7);
        assert_eq!(signal.take_entry_refreshed(7), None);
    }

    #[test]
    fn a_refreshed_article_is_reported_once_and_to_its_own_page_only() {
        let signal = SyncSignal::default();
        signal.post_entry_refreshed(7, true);
        assert_eq!(signal.take_entry_refreshed(8), None);
        assert_eq!(signal.take_entry_refreshed(7), Some(true));
        assert_eq!(signal.take_entry_refreshed(7), None);
    }

    #[test]
    fn a_notice_waits_for_its_page_whatever_else_is_posted() {
        let refused = |message: &str| Notice::Unsubscribed {
            ok: false,
            message: message.to_owned(),
        };
        let tested = |message: &str| Notice::ConnectionTested {
            test: 1,
            ok: false,
            message: message.to_owned(),
            old_version: None,
        };
        let signal = SyncSignal::default();
        signal.post(refused("first"));
        signal.post(tested("old"));
        signal.post(refused("second"));
        signal.post(tested("new"));

        let test = |notice: &Notice| matches!(notice, Notice::ConnectionTested { .. });
        assert_eq!(signal.take_notice(test), Some(tested("new")));
        assert_eq!(signal.take_notice(test), None, "only the latest counts");
        assert_eq!(signal.take_notice(|_| true), Some(refused("first")));
        assert_eq!(signal.take_notice(|_| true), Some(refused("second")));
        assert_eq!(signal.take_notice(|_| true), None);
    }

    #[test]
    fn there_is_no_context_before_startup() {
        assert!(current().is_none());
    }

    fn test_context(dir: &tempfile::TempDir) -> Rc<AppContext> {
        let db = Database::open(&dir.path().join("mirror.sqlite")).expect("mirror");
        context_for_test(
            db,
            url::Url::parse("https://unreachable.invalid/").expect("url"),
        )
    }

    #[test]
    fn a_reentrant_borrow_returns_none_rather_than_panicking() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ctx = test_context(&dir);

        assert!(ctx.read(|_| ()).is_some());
        assert!(ctx.write(|_| ()).is_some());

        let nested_write = ctx.read(|_| ctx.write(|_| ()));
        assert_eq!(
            nested_write,
            Some(None),
            "a write inside a read must be refused, not panic"
        );
        let nested_read = ctx.write(|_| ctx.read(|_| ()));
        assert_eq!(
            nested_read,
            Some(None),
            "a read inside a write must be refused, not panic"
        );

        assert!(ctx.write(|_| ()).is_some());
    }

    fn account_at(dir: &tempfile::TempDir, server: &str) -> AppPaths {
        let paths = AppPaths::under(dir.path().join("harbour-vuo"));
        crate::worker::save_account(
            &paths.account,
            &Account {
                server_url: server.to_owned(),
                token: "k".to_owned(),
                sync_interval_index: 0,
                ..Account::default()
            },
        )
        .expect("write the account");
        paths
    }

    #[test]
    fn refresh_installs_a_context_for_a_stored_account() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = account_at(&dir, "http://127.0.0.1:9/");
        assert!(current().is_none());

        let ctx = refresh(&paths).expect("a stored account must yield a context");
        assert_eq!(ctx.instance().as_str(), "http://127.0.0.1:9/");
        assert!(
            ctx.send(Command::TestConnection { test: 1 }),
            "the worker must be alive"
        );

        let installed = current().expect("and it must be installed, not just returned");
        assert!(Rc::ptr_eq(&ctx, &installed));

        let again = refresh(&paths).expect("a context");
        assert!(Rc::ptr_eq(&ctx, &again));
    }

    #[test]
    fn refresh_reports_an_address_that_is_not_a_url_rather_than_swallowing_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = account_at(&dir, "ftp://10.77.0.1/");

        let e = refresh(&paths).expect_err("no Miniflux answers there");
        assert!(
            e.to_string().contains("https://"),
            "the message has to show what an address looks like: {e}"
        );
        assert!(current().is_none(), "and nothing half-built is installed");
    }

    #[test]
    fn a_replaced_ca_certificate_takes_effect_without_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::under(dir.path());
        let mut account = Account {
            server_url: "https://vuo-test.invalid/".to_owned(),
            token: "k".to_owned(),
            use_custom_ca: true,
            ..Account::default()
        };
        crate::worker::save_account(&paths.account, &account).expect("account");
        std::fs::write(&paths.ca_certificate, "expired").expect("certificate");
        let before = refresh(&paths).expect("a context");
        let unchanged = refresh(&paths).expect("a context");
        assert!(Rc::ptr_eq(&before, &unchanged), "nothing changed");

        std::fs::write(&paths.ca_certificate, "renewed").expect("certificate");
        let after = refresh(&paths).expect("a context");
        assert!(
            !Rc::ptr_eq(&before, &after),
            "the worker still holds the old certificate"
        );

        account.use_custom_ca = false;
        crate::worker::save_account(&paths.account, &account).expect("account");
        let without = refresh(&paths).expect("a context");
        std::fs::write(&paths.ca_certificate, "unused").expect("certificate");
        let still_without = refresh(&paths).expect("a context");
        assert!(
            Rc::ptr_eq(&without, &still_without),
            "a certificate nobody uses must not restart the worker"
        );
    }

    #[test]
    fn changing_the_account_does_not_start_a_second_worker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = refresh(&account_at(&dir, "http://127.0.0.1:9/")).expect("a context");
        let worker = shared_worker().expect("a worker");

        let second = refresh(&account_at(&dir, "http://127.0.0.2:9/")).expect("a context");
        assert!(
            !Rc::ptr_eq(&first, &second),
            "a changed account is a different context"
        );
        assert!(
            Rc::ptr_eq(&worker, &shared_worker().expect("a worker")),
            "but the same worker thread, handed the new account"
        );
        assert!(
            second.send(Command::TestConnection { test: 1 }),
            "and it is still listening"
        );
    }

    #[test]
    fn a_scrape_result_is_only_taken_by_the_article_that_asked_for_it() {
        let signal = SyncSignal::default();
        signal.post_fetch_outcome(FetchOutcome {
            entry_id: 7,
            status: crate::article::FETCH_OK,
            message: String::new(),
        });

        assert!(
            signal.take_fetch_outcome(9).is_none(),
            "an article that did not ask for this result must not consume it"
        );
        let taken = signal
            .take_fetch_outcome(7)
            .expect("the article it is addressed to takes it");
        assert_eq!(taken.entry_id, 7);
        assert_eq!(taken.status, crate::article::FETCH_OK);

        assert!(
            signal.take_fetch_outcome(7).is_none(),
            "the slot is one-shot; a stale result must not survive to the next poll"
        );
    }

    #[test]
    fn the_sync_signal_counts_generations() {
        let signal = SyncSignal::default();
        assert_eq!(signal.generation(), 0);
        signal.bump();
        assert_eq!(signal.generation(), 1);
        signal.bump();
        assert_eq!(signal.generation(), 2, "two bumps must advance by two");

        let shared = std::sync::Arc::new(SyncSignal::default());
        let writer = std::sync::Arc::clone(&shared);
        std::thread::spawn(move || {
            for _ in 0..100 {
                writer.bump();
            }
        })
        .join()
        .expect("worker thread");
        assert_eq!(shared.generation(), 100);

        assert!(!shared.is_running());
        shared.set_running(true);
        assert!(shared.is_running());
        shared.set_running(false);
        assert!(!shared.is_running());
    }
}
