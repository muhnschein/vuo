//! Background sync worker.
//!
//! # Why worker thread, not futures on Qt event loop
//!
//! `qmetaobject` exposes `execute_async` (polls future from Qt event loop),
//! which looks like §5's "async runtime driven from the Qt event loop". Doesn't
//! work for Vuo's sync; recorded so nobody retries.
//!
//! `reqwest` async client needs Tokio *reactor* (IO driver waking futures on
//! socket readiness). Polling reqwest future from Qt loop with no Tokio runtime
//! entered panics at first socket registration: no reactor.
//!
//! So network and database work runs on dedicated thread with own
//! current-thread Tokio runtime; nothing it produces touches `QObject`
//! directly. Rule that matters, kept structurally: results reach UI via
//! [`crate::context::SyncSignal`], polled by Qt thread; every `QObject` touch
//! on owning thread.
//!
//! `on_event` = log sink only. Not wrapped in `queued_callback`: would tie
//! building worker to live Qt event loop (start-up has one; settings screen
//! rebuilding after save can't promise).
//!
//! Division follows §5 "models observe SQLite": worker writes mirror, signals;
//! models re-read on Qt thread. Sync results never passed through channel as
//! data.

use crate::context::{FetchOutcome, Notice};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use vuo_core::api::{MinifluxClient, Transport, TransportConfig};
use vuo_core::db::outbox::{self, DesiredValue};
use vuo_core::db::{store, Database};
use vuo_core::model::{EntryId, EntryStatus};
use vuo_core::redact::ApiToken;
use vuo_core::sync::{self, SyncOptions};

/// How long mark-read or star waits before worker sends it.
///
/// Outbox batches WITHIN flush (`replay::flush` groups by desired value:
/// thousand marks = handful of requests). This batches flushes themselves: UI
/// fires [`Command::FlushOutbox`] per tap; acting on each = thirty requests for
/// thirty marks.
///
/// On phone that's the expensive part: each request re-arms radio connected
/// state, on cellular holds it for tail timer. Thirty over a few minutes keeps
/// modem out of idle most of that time.
///
/// Window = MAXIMUM AGE, not idle timeout: first request arms it, later ones
/// don't push back; intent never delayed more than this however steadily reader
/// taps. Forty-five seconds collapses normal session into one or two requests,
/// short enough that marking then checking another device shows it.
///
/// Nothing lost if window doesn't elapse: intent already in durable, idempotent
/// outbox surviving kill; [`FLUSH_AFTER_START`] picks it up next time.
pub const FLUSH_DEBOUNCE: std::time::Duration = std::time::Duration::from_secs(45);

/// How soon after account configured leftover outbox is sent.
///
/// Debounce means closing Vuo mid-session leaves intents. Next interval could
/// be an hour: start-up checks outbox, arms flush if non-empty. One request per
/// launch, only when something to send.
///
/// Not flush on [`Command::Shutdown`]: `Worker::drop` sends that then JOINS on
/// dropping thread (Qt thread when settings rebuilds context). Network request
/// there freezes UI up to transport's whole 120-second budget.
pub const FLUSH_AFTER_START: std::time::Duration = std::time::Duration::from_secs(10);

/// Longest wait before automatic work the network refused is looked at again.
///
/// Equals shortest sync interval: four wakeups an hour at most, only while
/// something waits.
pub const REFUSED_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Wait before looking again after `refusals` refusals in a row.
///
/// One minute first: phone just woken has Wi-Fi back soon. Doubles up to
/// [`REFUSED_RETRY_MAX`]: a day out of reach costs few wakeups.
#[must_use]
pub fn refused_retry_after(refusals: u32) -> std::time::Duration {
    std::time::Duration::from_secs(60 << refusals.min(4)).min(REFUSED_RETRY_MAX)
}

/// Deadlines `(next_sync, flush_due)` after the network refused `work`.
///
/// Refused work stays due, looked at again after `retry`. Work not due yet
/// keeps its deadline; nothing gets one it didn't have.
#[must_use]
pub fn after_refusal(
    work: Option<DueWork>,
    next_sync: Option<std::time::Instant>,
    flush_due: Option<std::time::Instant>,
    now: std::time::Instant,
    retry: std::time::Duration,
) -> (Option<std::time::Instant>, Option<std::time::Instant>) {
    let again = now.checked_add(retry);
    let next_sync = match work {
        Some(DueWork::Sync) => again,
        _ => next_sync,
    };
    (next_sync, flush_due.and(again))
}

/// What worker does when wait ends with no command arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueWork {
    /// The interval sync is due.
    Sync,
    /// The debounced outbox flush is due; see [`FLUSH_DEBOUNCE`].
    Flush,
}

/// Nearer of two deadlines, if any.
#[must_use]
pub fn earliest(
    a: Option<std::time::Instant>,
    b: Option<std::time::Instant>,
) -> Option<std::time::Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Flush deadline after the UI asks for a flush at `now`.
///
/// Window = MAXIMUM AGE, not idle timeout: first request sets deadline, later
/// ones leave it. Re-arming per request = steady tapper never flushed. Deadline
/// further off than window (flush was refused) comes forward.
#[must_use]
pub fn arm_flush(
    flush_due: Option<std::time::Instant>,
    now: std::time::Instant,
) -> Option<std::time::Instant> {
    earliest(flush_due, now.checked_add(FLUSH_DEBOUNCE))
}

/// Next interval sync after `now`, or `None` for "Manual only".
///
/// One-minute floor not policy: `interval` from stored index; corrupt or
/// hand-edited account file could hold zero → tight sync loop.
#[must_use]
pub fn next_interval_after(
    interval_minutes: Option<i64>,
    now: std::time::Instant,
) -> Option<std::time::Instant> {
    interval_minutes
        .and_then(|minutes| minutes.max(1).unsigned_abs().checked_mul(60))
        .and_then(|secs| now.checked_add(std::time::Duration::from_secs(secs)))
}

/// Which scheduled work fell due at `now`.
///
/// Sync replays outbox first: both deadlines passed → run sync, waiting flush
/// subsumed, not sent separately moment earlier.
#[must_use]
pub fn due_work(
    next_sync: Option<std::time::Instant>,
    flush_due: Option<std::time::Instant>,
    now: std::time::Instant,
) -> Option<DueWork> {
    if next_sync.is_some_and(|at| at <= now) {
        Some(DueWork::Sync)
    } else if flush_due.is_some_and(|at| at <= now) {
        Some(DueWork::Flush)
    } else {
        None
    }
}

/// Everything worker needs to serve one account.
///
/// Via [`Command::Configure`], not captured at thread start: thread starts
/// before any account exists.
pub struct WorkerAccount {
    /// Mirror. Worker opens own connection; Qt thread has second; WAL makes
    /// that safe.
    pub database: PathBuf,
    /// The Miniflux instance to talk to.
    pub server: url::Url,
    /// The API key, which redacts itself in logs.
    pub token: ApiToken,
    /// TLS settings, including a custom CA when one is configured.
    pub transport: TransportConfig,
}

impl std::fmt::Debug for WorkerAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WorkerAccount { .. }")
    }
}

/// What UI can ask worker to do.
///
/// Only network-needing operations. Local mutations (mark read, star) applied
/// inline on Qt thread ([`apply_local_status`]): channel hop between tap and UI
/// update buys nothing.
#[derive(Debug)]
pub enum Command {
    /// Run a full sync pass.
    Sync,
    /// Ask for outbox flush, no pull.
    ///
    /// REQUEST, not order. Every mark-read and star sends one; each as own
    /// HTTPS round trip would re-arm radio per tap. Worker coalesces: see
    /// [`FLUSH_DEBOUNCE`].
    FlushOutbox,
    /// Subscribe to the feed at an address, or offer the choice when a site has
    /// several. *Server* discovers and fetches; §3: local feed fetching =
    /// project's most important boundary.
    FindFeeds {
        /// Address of a site or a feed, with scheme.
        address: String,
    },
    /// Subscribe to one feed.
    Subscribe {
        /// The feed's own address.
        feed_url: String,
    },
    /// Unsubscribe from a feed on the server.
    Unsubscribe {
        /// The server's id for the feed.
        feed_id: i64,
    },
    /// Change a feed's settings on the server, then mirror the result.
    UpdateFeed {
        /// The server's id for the feed.
        feed_id: i64,
        /// The settings to change; fields left `None` are not touched.
        update: vuo_core::api::client::FeedPatch,
    },
    /// Ask server to scrape original article (§3: server endpoint, never local
    /// Readability port).
    FetchOriginal {
        /// The server's id for the entry.
        entry_id: i64,
    },
    /// Fetch open article anew: corrected text, re-signed image URLs. Skipped
    /// once reader left it.
    RefreshEntry {
        /// The server's id for the entry.
        entry_id: i64,
    },
    /// Verify the configured credentials, for the settings screen.
    TestConnection {
        /// Which test; comes back in [`Notice::ConnectionTested`].
        test: u64,
    },
    /// Serve this account from now on, replacing previous.
    ///
    /// Boxed: much largest `Command` payload; else every variant padded to its
    /// size in channel.
    Configure(Box<WorkerAccount>),
    /// How often worker syncs alone, minutes; `None` = "Manual only". Sent when
    /// context built and on each Settings save. Worker schedules next sync from
    /// last known one (stamp beside mirror): restart with fresh mirror doesn't
    /// sync at once.
    SetSyncInterval {
        /// Minutes between automatic syncs, or `None` for "Manual only".
        minutes: Option<i64>,
    },
    /// How long read, unfavourited articles kept in mirror, seconds; `None` =
    /// keep everything. Sent beside [`Command::SetSyncInterval`], applied at
    /// end of next pass.
    SetRetention {
        /// The retention window in seconds, or `None` to keep everything.
        seconds: Option<i64>,
    },
    /// Whether user asked Vuo to sync only over Wi-Fi.
    ///
    /// Only AUTOMATIC work consults it (interval sync, coalesced outbox flush).
    /// Anything user started goes out whatever network: pulled refresh,
    /// subscription, connection test. Setting is about what Vuo does
    /// unprompted.
    SetWifiOnly {
        /// True to sync automatically only over Wi-Fi.
        enabled: bool,
    },
    /// The app came to the front.
    ///
    /// Deadlines are `Instant`s, which stand still while phone sleeps: worker
    /// works out next sync again from wall clock. Work the network refused is
    /// looked at again soon.
    CameToFront,
    /// Stop the worker thread. Sent by `Worker`'s `Drop`.
    Shutdown,
}

impl Command {
    /// Fixed name, for logs.
    ///
    /// Never `{:?}` a `Command` into log: `Configure` carries account;
    /// `WorkerAccount` opaque, a later variant might not be. Logged thing =
    /// which command arrived: a word, not payload.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Command::Sync => "Sync",
            Command::FlushOutbox => "FlushOutbox",
            Command::FindFeeds { .. } => "FindFeeds",
            Command::Subscribe { .. } => "Subscribe",
            Command::Unsubscribe { .. } => "Unsubscribe",
            Command::UpdateFeed { .. } => "UpdateFeed",
            Command::FetchOriginal { .. } => "FetchOriginal",
            Command::RefreshEntry { .. } => "RefreshEntry",
            Command::TestConnection { .. } => "TestConnection",
            Command::Configure(_) => "Configure",
            Command::SetSyncInterval { .. } => "SetSyncInterval",
            Command::SetRetention { .. } => "SetRetention",
            Command::SetWifiOnly { .. } => "SetWifiOnly",
            Command::CameToFront => "CameToFront",
            Command::Shutdown => "Shutdown",
        }
    }
}

/// What the worker reports back.
#[derive(Debug, Clone)]
pub enum Event {
    /// Next sync is worked out again; see [`Command::CameToFront`].
    CameToFront {
        /// Wait before next automatic sync; `None` = "Manual only".
        next_sync_in: Option<std::time::Duration>,
        /// Wait before marks are sent; `None` when none are waiting.
        flush_in: Option<std::time::Duration>,
    },
    /// Automatic work fell due, network didn't allow it; it stays due.
    AutomaticWorkRefused {
        /// The work that fell due.
        work: Option<DueWork>,
        /// Whether marks are waiting to be sent.
        marks_waiting: bool,
        /// Wait before worker looks again.
        retry_in: std::time::Duration,
    },
    /// A sync pass has begun.
    SyncStarted,
    /// A sync pass, or an outbox flush, completed.
    SyncFinished {
        /// The mirror's unread count afterwards.
        unread: i64,
        /// Whether the mirror was written to.
        changed: bool,
    },
    /// Already-redacted, user-presentable text. Rendered as plain text (§9.3).
    SyncFailed {
        /// What went wrong.
        message: String,
    },
    /// The API key was rejected; the UI should send the user to settings.
    AuthFailed,
    /// A subscribe or unsubscribe finished. `message` is empty on success.
    SubscriptionChanged {
        /// Whether the server accepted the change.
        ok: bool,
        /// The server's error text on failure (foreign text).
        message: String,
    },
    /// A feed's settings were changed. `message` is empty on success.
    FeedUpdated {
        /// The server's id for the feed.
        feed_id: i64,
        /// Whether the server accepted the change.
        ok: bool,
        /// The server's error text on failure (foreign text).
        message: String,
    },
    /// The server returned scraped content for an entry.
    OriginalContentFetched {
        /// The server's id for the entry.
        entry_id: i64,
        /// Whether the scraped content was stored.
        ok: bool,
    },
    /// Result of a settings-screen connection test.
    ConnectionTested {
        /// Whether the server accepted the credentials.
        ok: bool,
        /// The username on success, the error text otherwise.
        message: String,
        /// Server's version when too old to take favourites.
        old_version: Option<String>,
    },
}

struct CommandGuard<'a> {
    signal: &'a crate::context::SyncSignal,
    changed: bool,
    clears_spinner: bool,
    trims_allocator: bool,
}

impl Drop for CommandGuard<'_> {
    fn drop(&mut self) {
        if self.trims_allocator {
            crate::memory::release_free_memory();
        }
        if self.clears_spinner {
            self.signal.set_running(false);
        }
        if self.changed {
            self.signal.bump();
        }
    }
}

/// Write accepted feed update into mirror.
///
/// Only fields update carried: `None` = user didn't touch; writing default
/// would revert value set from web UI.
///
/// # Errors
///
/// [`vuo_core::Error::Db`] if any update fails.
pub fn apply_feed_patch(
    tx: &rusqlite::Transaction<'_>,
    feed_id: i64,
    update: &vuo_core::api::client::FeedPatch,
) -> vuo_core::Result<()> {
    if let Some(title) = &update.title {
        tx.execute(
            "UPDATE feeds SET title = ?2 WHERE id = ?1",
            rusqlite::params![feed_id, title],
        )?;
    }
    if let Some(category_id) = update.category_id {
        tx.execute(
            "INSERT INTO categories (id, title) VALUES (?1, \'\') \
             ON CONFLICT(id) DO NOTHING",
            [category_id],
        )?;
        tx.execute(
            "UPDATE feeds SET category_id = ?2 WHERE id = ?1",
            rusqlite::params![feed_id, category_id],
        )?;
    }
    if let Some(crawler) = update.crawler {
        tx.execute(
            "UPDATE feeds SET crawler = ?2 WHERE id = ?1",
            rusqlite::params![feed_id, i64::from(crawler)],
        )?;
    }
    if let Some(disabled) = update.disabled {
        tx.execute(
            "UPDATE feeds SET disabled = ?2 WHERE id = ?1",
            rusqlite::params![feed_id, i64::from(disabled)],
        )?;
    }
    if let Some(hide_globally) = update.hide_globally {
        tx.execute(
            "UPDATE feeds SET hide_globally = ?2 WHERE id = ?1",
            rusqlite::params![feed_id, i64::from(hide_globally)],
        )?;
    }
    Ok(())
}

/// Longest worker waits for open article fetched anew. Everything else queued
/// (refresh user pulled) waits behind it.
pub const REFRESH_ENTRY_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// What to do with a body the server scraped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrapeVerdict {
    /// Worth storing over what the feed gave us.
    Store,
    /// Server answered with nothing. Miniflux returns 200 with empty `content`
    /// when scraper rules match nothing (paywalls, JS-rendered articles,
    /// routinely).
    Empty,
    /// Byte-for-byte what's stored: nothing to show for tap. Not `Empty`: not
    /// failure, feed already carried full article.
    Unchanged,
}

/// Whether scraped body replaces stored one.
///
/// Pure, separate from command handler: interesting cases all about *what
/// server returned*; none need database, runtime, network.
#[must_use]
pub fn classify_scrape(previous: &str, scraped: &str) -> ScrapeVerdict {
    if scraped.trim().is_empty() {
        ScrapeVerdict::Empty
    } else if scraped == previous {
        ScrapeVerdict::Unchanged
    } else {
        ScrapeVerdict::Store
    }
}

/// How long a feed change under way may go on once Vuo is closed.
///
/// Tap made just before must reach a server that answers: nothing sends it
/// again. All else is broken off at once, next start picks it up; process
/// living on = second Vuo beside it when reopened.
pub const CLOSING_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

type ClosedAt = Option<tokio::time::Instant>;

struct Requests {
    runtime: tokio::runtime::Runtime,
    closed: tokio::sync::watch::Receiver<ClosedAt>,
    grace: std::time::Duration,
}

impl Requests {
    fn block_on<T>(
        &self,
        request: impl std::future::Future<Output = vuo_core::Result<T>>,
    ) -> vuo_core::Result<T> {
        let mut closed = self.closed.clone();
        let time_is_up = async move {
            let closed_at = closed
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|at| *at);
            if let Some(deadline) = closed_at.and_then(|at| at.checked_add(self.grace)) {
                tokio::time::sleep_until(deadline).await;
            }
        };
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                () = time_is_up => Err(vuo_core::Error::Cancelled),
                answer = request => answer,
            }
        })
    }
}

/// Handle to worker thread.
///
/// Drop breaks off the running request (see [`CLOSING_GRACE`]), sends
/// [`Command::Shutdown`], joins thread. Every write = one transaction, none open
/// across a request: breaking off leaves mirror whole.
pub struct Worker {
    tx: mpsc::Sender<Command>,
    closed: tokio::sync::watch::Sender<ClosedAt>,
    handle: Option<thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker { .. }")
    }
}

async fn subscribe(
    db: &mut Database,
    client: &MinifluxClient,
    retention: Option<i64>,
    feed_url: &str,
) -> vuo_core::Result<()> {
    client.create_feed(feed_url, None).await?;
    let options = SyncOptions {
        retention_secs: retention,
        ..SyncOptions::default()
    };
    if let Err(e) = sync::sync(db, client, options).await {
        tracing::warn!(error = %e, "the sync after subscribing failed");
    }
    Ok(())
}

fn tell_subscribed(
    outcome: vuo_core::Result<()>,
    signal: &crate::context::SyncSignal,
    on_event: &impl Fn(Event),
) {
    let ok = outcome.is_ok();
    let message = outcome.err().map(|e| e.reason()).unwrap_or_default();
    signal.post(Notice::Subscribed {
        ok,
        message: message.clone(),
    });
    on_event(Event::SubscriptionChanged { ok, message });
}

impl Worker {
    /// Start worker thread, no account yet.
    ///
    /// **Called once at start-up, before UI exists**
    /// ([`crate::context::start_worker`]). Creating thread from QML tap
    /// (first-run path) killed process on Jolla Phone 2026: last log line was
    /// the one before `thread::Builder::spawn`; neither parent's next nor
    /// thread's first arrived. Same call from `main` works every launch. Thread
    /// created while process small; account arrives later as
    /// [`Command::Configure`] (channel send, can't fail that way).
    ///
    /// One thread serves each account in turn: no churn, no retired thread left
    /// detached mid-request.
    ///
    /// `on_event` runs **on worker thread**. Must not touch `QObject`:
    /// UI-visible results travel via [`crate::context::SyncSignal`], polled by
    /// Qt thread. Caller needing a `QObject` here wraps with
    /// `qmetaobject::queued_callback` first, and owes that primitive its event
    /// loop.
    pub fn spawn(
        signal: std::sync::Arc<crate::context::SyncSignal>,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Self {
        Self::spawn_on(signal, on_event, vuo_core::net::probe)
    }

    /// [`Worker::spawn`] on a network the caller answers for. Tests only.
    pub fn spawn_on(
        signal: std::sync::Arc<crate::context::SyncSignal>,
        on_event: impl Fn(Event) + Send + 'static,
        network: impl Fn() -> vuo_core::net::Network + Send + 'static,
    ) -> Self {
        let (tx, rx) = mpsc::channel::<Command>();
        let (closed, watcher) = tokio::sync::watch::channel(None);

        let handle = thread::Builder::new()
            .name("vuo-sync".to_owned())
            .spawn(move || {
                tracing::info!("the sync worker thread is running");
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        on_event(Event::SyncFailed {
                            message: format!("could not start the sync runtime: {e}"),
                        });
                        return;
                    }
                };
                let mut runtime = Requests {
                    runtime,
                    closed: watcher,
                    grace: std::time::Duration::ZERO,
                };
                tracing::info!("the sync runtime is up");

                let mut db: Option<Database> = None;
                let mut client: Option<MinifluxClient> = None;
                let mut last_sync = PathBuf::new();
                let mut last_attempt: Option<i64> = None;

                let mut interval: Option<i64> = None;
                let mut next_sync: Option<std::time::Instant> = None;
                let mut retention: Option<i64> = None;
                let mut flush_due: Option<std::time::Instant> = None;
                let mut wifi_only = false;
                let mut account_confirmed = false;
                let mut refusals: u32 = 0;
                let mut account_error: Option<String> = None;
                loop {
                    let due = earliest(next_sync, flush_due).filter(|_| client.is_some());
                    let mut flush_fell_due = false;
                    let command = match due {
                        Some(at) => {
                            let wait = at.saturating_duration_since(std::time::Instant::now());
                            match rx.recv_timeout(wait) {
                                Ok(command) => command,
                                Err(mpsc::RecvTimeoutError::Timeout) => {
                                    let now = std::time::Instant::now();
                                    let work = due_work(next_sync, flush_due, now);
                                    if !network().allows(wifi_only) {
                                        let retry = refused_retry_after(refusals);
                                        refusals = refusals.saturating_add(1);
                                        (next_sync, flush_due) =
                                            after_refusal(work, next_sync, flush_due, now, retry);
                                        on_event(Event::AutomaticWorkRefused {
                                            work,
                                            marks_waiting: flush_due.is_some(),
                                            retry_in: retry,
                                        });
                                        continue;
                                    }
                                    refusals = 0;
                                    if let Some(DueWork::Flush) = work {
                                        flush_due = None;
                                        flush_fell_due = true;
                                        Command::FlushOutbox
                                    } else {
                                        signal.set_running(true);
                                        Command::Sync
                                    }
                                }
                                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                        None => match rx.recv() {
                            Ok(command) => command,
                            Err(_) => break,
                        },
                    };

                    if matches!(command, Command::FlushOutbox) && !flush_fell_due {
                        flush_due = arm_flush(flush_due, std::time::Instant::now());
                        continue;
                    }
                    if matches!(command, Command::Shutdown) {
                        while rx.try_recv().is_ok() {}
                        signal.set_running(false);
                        break;
                    }

                    match command {
                        Command::Configure(account) => {
                            last_sync = account.database.with_file_name("last-sync");
                            account_confirmed = false;
                            if client.is_some() {
                                forget_sync_time(&last_sync);
                            }
                            (db, client, account_error) = match open_account(*account) {
                                Ok((db, client)) => (Some(db), Some(client), None),
                                Err(e) => {
                                    let message = e.reason();
                                    on_event(Event::SyncFailed {
                                        message: message.clone(),
                                    });
                                    (None, None, Some(message))
                                }
                            };
                            next_sync =
                                next_sync_delay(interval, read_sync_time(&last_sync), chrono_now())
                                    .and_then(|delay| std::time::Instant::now().checked_add(delay));
                            flush_due = db
                                .as_ref()
                                .and_then(|db| outbox::len(db.conn()).ok())
                                .filter(|pending| *pending > 0)
                                .and_then(|_| {
                                    std::time::Instant::now().checked_add(FLUSH_AFTER_START)
                                });
                            continue;
                        }
                        Command::SetSyncInterval { minutes } => {
                            interval = minutes;
                            next_sync =
                                next_sync_delay(interval, read_sync_time(&last_sync), chrono_now())
                                    .and_then(|delay| std::time::Instant::now().checked_add(delay));
                            continue;
                        }
                        Command::SetRetention { seconds } => {
                            retention = seconds;
                            continue;
                        }
                        Command::SetWifiOnly { enabled } => {
                            wifi_only = enabled;
                            continue;
                        }
                        Command::CameToFront => {
                            let last = read_sync_time(&last_sync).max(last_attempt);
                            let due = next_sync_delay(interval, last, chrono_now())
                                .and_then(|delay| std::time::Instant::now().checked_add(delay));
                            next_sync = earliest(next_sync, due);
                            let now = std::time::Instant::now();
                            if refusals > 0 {
                                refusals = 0;
                                flush_due = flush_due.and(now.checked_add(FLUSH_AFTER_START));
                            }
                            on_event(Event::CameToFront {
                                next_sync_in: next_sync.map(|at| at.saturating_duration_since(now)),
                                flush_in: flush_due.map(|at| at.saturating_duration_since(now)),
                            });
                            continue;
                        }
                        _ => {}
                    }

                    let (Some(db), Some(client)) = (db.as_mut(), client.as_ref()) else {
                        if let Command::RefreshEntry { entry_id } = command {
                            signal.post_entry_refreshed(entry_id, false);
                        }
                        tracing::warn!(
                            command = command.name(),
                            "no account is configured; dropping the command"
                        );
                        if let Some(message) = &account_error {
                            refuse(&command, message, &signal);
                        }
                        continue;
                    };

                    let mut guard = CommandGuard {
                        signal: &signal,
                        changed: false,
                        clears_spinner: matches!(command, Command::Sync),
                        trims_allocator: matches!(
                            command,
                            Command::Sync | Command::FetchOriginal { .. }
                        ),
                    };
                    runtime.grace = match command {
                        Command::FindFeeds { .. }
                        | Command::Subscribe { .. }
                        | Command::Unsubscribe { .. }
                        | Command::UpdateFeed { .. } => CLOSING_GRACE,
                        _ => std::time::Duration::ZERO,
                    };
                    match command {
                        Command::Shutdown
                        | Command::Configure(_)
                        | Command::SetSyncInterval { .. }
                        | Command::SetRetention { .. }
                        | Command::SetWifiOnly { .. }
                        | Command::CameToFront => {}
                        Command::Sync => {
                            flush_due = None;
                            on_event(Event::SyncStarted);
                            let options = SyncOptions {
                                retention_secs: retention,
                                ..SyncOptions::default()
                            };
                            let pass = sync::sync_announcing(db, client, options, || {
                                signal.bump();
                            });
                            match runtime.block_on(pass) {
                                Ok(report) if report.replay.auth_failed => {
                                    account_confirmed = true;
                                    guard.changed = true;
                                    signal.post(Notice::SyncFailed {
                                        auth: true,
                                        message: String::new(),
                                    });
                                    on_event(Event::AuthFailed);
                                }
                                Ok(report) => {
                                    account_confirmed = true;
                                    record_sync_time(&last_sync);
                                    signal.clear_failure();
                                    let unread = store::unread_count(db.conn()).unwrap_or(0);
                                    let changed = report.taxonomy_changed
                                        || report.pull.upserted > 0
                                        || report.pull.removed > 0
                                        || report.entries_deleted > 0
                                        || report.replay.confirmed > 0
                                        || report.icons_fetched > 0;
                                    guard.changed = changed;
                                    on_event(Event::SyncFinished { unread, changed });
                                }
                                Err(e) if e.is_auth_failure() => {
                                    guard.changed = true;
                                    signal.post(Notice::SyncFailed {
                                        auth: true,
                                        message: String::new(),
                                    });
                                    on_event(Event::AuthFailed);
                                }
                                Err(e) => {
                                    guard.changed = true;
                                    let message = e.reason();
                                    signal.post(Notice::SyncFailed {
                                        auth: false,
                                        message: message.clone(),
                                    });
                                    on_event(Event::SyncFailed { message });
                                }
                            }
                            last_attempt = Some(chrono_now());
                            next_sync = next_interval_after(interval, std::time::Instant::now());
                        }
                        Command::FindFeeds { address } => {
                            let found = runtime.block_on(client.discover_feeds(&address));
                            let outcome = match found.as_deref() {
                                Ok([only]) => runtime.block_on(subscribe(
                                    db,
                                    client,
                                    retention,
                                    only.url.as_str(),
                                )),
                                Ok(_) => {
                                    signal.post(Notice::FeedsFound {
                                        address,
                                        feeds: found.unwrap_or_default(),
                                    });
                                    continue;
                                }
                                Err(_) => found.map(drop),
                            };
                            guard.changed = outcome.is_ok();
                            tell_subscribed(outcome, &signal, &on_event);
                        }
                        Command::Subscribe { feed_url } => {
                            let outcome =
                                runtime.block_on(subscribe(db, client, retention, &feed_url));
                            guard.changed = outcome.is_ok();
                            tell_subscribed(outcome, &signal, &on_event);
                        }
                        Command::Unsubscribe { feed_id } => {
                            let deleted = runtime.block_on(async {
                                own_account_only(db, client, &mut account_confirmed).await?;
                                client.delete_feed(feed_id).await
                            });
                            let outcome = match deleted {
                                Ok(()) => {
                                    let removed = db.with_tx(|tx| {
                                        store::delete_feed(tx, vuo_core::model::FeedId(feed_id))
                                    });
                                    guard.changed = removed.is_ok();
                                    removed
                                }
                                Err(e) => Err(e),
                            };
                            let ok = outcome.is_ok();
                            let message = outcome.err().map(|e| e.reason()).unwrap_or_default();
                            signal.post(Notice::Unsubscribed {
                                ok,
                                message: message.clone(),
                            });
                            on_event(Event::SubscriptionChanged { ok, message });
                        }
                        Command::UpdateFeed { feed_id, update } => {
                            let updated = runtime.block_on(async {
                                own_account_only(db, client, &mut account_confirmed).await?;
                                client.update_feed(feed_id, &update).await
                            });
                            match updated {
                                Ok(()) => {
                                    let patched =
                                        db.with_tx(|tx| apply_feed_patch(tx, feed_id, &update));
                                    guard.changed = patched.is_ok();
                                    signal.post(Notice::FeedUpdated {
                                        feed_id,
                                        ok: patched.is_ok(),
                                        message: String::new(),
                                    });
                                    on_event(Event::FeedUpdated {
                                        feed_id,
                                        ok: patched.is_ok(),
                                        message: String::new(),
                                    });
                                }
                                Err(e) => {
                                    signal.post(Notice::FeedUpdated {
                                        feed_id,
                                        ok: false,
                                        message: e.reason(),
                                    });
                                    on_event(Event::FeedUpdated {
                                        feed_id,
                                        ok: false,
                                        message: e.reason(),
                                    });
                                }
                            }
                        }
                        Command::FetchOriginal { entry_id } => {
                            let id = EntryId(entry_id);
                            let fetched = runtime.block_on(async {
                                own_account_only(db, client, &mut account_confirmed).await?;
                                client.fetch_original_content(id).await
                            });
                            match fetched {
                                Ok(content) => {
                                    let previous = db
                                        .with_tx(|tx| {
                                            tx.query_row(
                                                "SELECT content FROM entries WHERE id = ?1",
                                                rusqlite::params![id.get()],
                                                |row| row.get::<_, String>(0),
                                            )
                                            .map_err(vuo_core::Error::from)
                                        })
                                        .unwrap_or_default();
                                    match classify_scrape(&previous, &content.content) {
                                        ScrapeVerdict::Store => {
                                            let stored = db.with_tx(|tx| {
                                                tx.execute(
                                                    "UPDATE entries \
                                                     SET content = ?2, \
                                                         content_scraped = 1 \
                                                     WHERE id = ?1",
                                                    rusqlite::params![id.get(), content.content],
                                                )
                                                .map_err(vuo_core::Error::from)
                                            });
                                            guard.changed = stored.is_ok();
                                            signal.post_fetch_outcome(FetchOutcome {
                                                entry_id,
                                                status: if stored.is_ok() {
                                                    crate::article::FETCH_OK
                                                } else {
                                                    crate::article::FETCH_FAILED
                                                },
                                                message: String::new(),
                                            });
                                            on_event(Event::OriginalContentFetched {
                                                entry_id,
                                                ok: stored.is_ok(),
                                            });
                                        }
                                        verdict => {
                                            signal.post_fetch_outcome(FetchOutcome {
                                                entry_id,
                                                status: match verdict {
                                                    ScrapeVerdict::Empty => {
                                                        crate::article::FETCH_EMPTY
                                                    }
                                                    _ => crate::article::FETCH_UNCHANGED,
                                                },
                                                message: String::new(),
                                            });
                                            on_event(Event::OriginalContentFetched {
                                                entry_id,
                                                ok: false,
                                            });
                                        }
                                    }
                                }
                                Err(e) => {
                                    signal.post_fetch_outcome(FetchOutcome {
                                        entry_id,
                                        status: if e.is_auth_failure() {
                                            crate::article::FETCH_AUTH
                                        } else {
                                            crate::article::FETCH_FAILED
                                        },
                                        message: if e.is_auth_failure() {
                                            String::new()
                                        } else {
                                            e.reason()
                                        },
                                    });
                                    on_event(Event::OriginalContentFetched {
                                        entry_id,
                                        ok: false,
                                    });
                                }
                            }
                        }
                        Command::RefreshEntry { entry_id } => {
                            if signal.open_entry() == entry_id {
                                let fetch = async {
                                    own_account_only(db, client, &mut account_confirmed).await?;
                                    sync::pull::entry(db, client, EntryId(entry_id)).await
                                };
                                let fetched = runtime.block_on(async {
                                    tokio::time::timeout(REFRESH_ENTRY_LIMIT, fetch)
                                        .await
                                        .unwrap_or(Err(vuo_core::Error::Cancelled))
                                });
                                guard.changed = match fetched {
                                    Ok(changed) => changed,
                                    Err(e) => {
                                        tracing::info!(error = %e, "keeping the article as held");
                                        false
                                    }
                                };
                            }
                            signal.post_entry_refreshed(entry_id, guard.changed);
                        }
                        Command::TestConnection { test } => {
                            tracing::info!("asking the server who we are");
                            match runtime.block_on(client.me()) {
                                Ok(user) => {
                                    let old_version = runtime
                                        .block_on(client.version())
                                        .ok()
                                        .filter(|version| !version.supports_starred_writes())
                                        .map(|version| version.raw);
                                    signal.post(Notice::ConnectionTested {
                                        test,
                                        ok: true,
                                        message: user.username.clone(),
                                        old_version: old_version.clone(),
                                    });
                                    on_event(Event::ConnectionTested {
                                        ok: true,
                                        message: user.username,
                                        old_version,
                                    });
                                }
                                Err(e) => {
                                    signal.post(Notice::ConnectionTested {
                                        test,
                                        ok: false,
                                        message: e.reason(),
                                        old_version: None,
                                    });
                                    on_event(Event::ConnectionTested {
                                        ok: false,
                                        message: e.reason(),
                                        old_version: None,
                                    });
                                }
                            }
                        }
                        Command::FlushOutbox => {
                            flush_due = None;
                            let flush = flush_to_own_account(db, client, &mut account_confirmed);
                            match runtime.block_on(flush) {
                                Ok(outcome) if outcome.auth_failed => {
                                    signal.post(Notice::SyncFailed {
                                        auth: true,
                                        message: String::new(),
                                    });
                                    on_event(Event::AuthFailed);
                                }
                                Ok(outcome) => {
                                    guard.changed = outcome.confirmed > 0 || outcome.dropped > 0;
                                    let unread = store::unread_count(db.conn()).unwrap_or(0);
                                    on_event(Event::SyncFinished {
                                        unread,
                                        changed: guard.changed,
                                    });
                                }
                                Err(e) => {
                                    let message = e.reason();
                                    if !e.is_transient() {
                                        signal.post(Notice::SyncFailed {
                                            auth: false,
                                            message: message.clone(),
                                        });
                                    }
                                    on_event(Event::SyncFailed { message });
                                }
                            }
                        }
                    }
                }
                runtime.runtime.shutdown_background();
            })
            .ok();
        if handle.is_some() {
            tracing::info!("the sync worker thread is spawned");
        } else {
            tracing::warn!("the sync worker thread could not be created");
        }

        Worker { tx, closed, handle }
    }

    /// Ask the worker to do something. Returns `false` if it has stopped.
    #[must_use]
    pub fn send(&self, command: Command) -> bool {
        self.tx.send(command).is_ok()
    }

    /// A sender for the context to hold.
    #[must_use]
    pub fn sender(&self) -> mpsc::Sender<Command> {
        self.tx.clone()
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.closed.send_replace(Some(tokio::time::Instant::now()));
        self.tx.send(Command::Shutdown).ok();
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                tracing::error!("the sync worker panicked");
            }
        }
    }
}

fn open_account(account: WorkerAccount) -> vuo_core::Result<(Database, MinifluxClient)> {
    let db = Database::open(&account.database)?;
    tracing::info!("the worker has opened the mirror");
    let transport = Transport::new(account.server, account.token, &account.transport)?;
    tracing::info!("the sync worker is ready");
    Ok((db, MinifluxClient::new(transport)))
}

fn refuse(command: &Command, reason: &str, signal: &crate::context::SyncSignal) {
    let message = reason.to_owned();
    match command {
        Command::Sync => {
            signal.post(Notice::SyncFailed {
                auth: false,
                message,
            });
            signal.set_running(false);
        }
        Command::TestConnection { test } => {
            signal.post(Notice::ConnectionTested {
                test: *test,
                ok: false,
                message,
                old_version: None,
            });
        }
        Command::FindFeeds { .. } | Command::Subscribe { .. } => {
            signal.post(Notice::Subscribed { ok: false, message });
        }
        Command::Unsubscribe { .. } => {
            signal.post(Notice::Unsubscribed { ok: false, message });
        }
        Command::UpdateFeed { feed_id, .. } => {
            signal.post(Notice::FeedUpdated {
                feed_id: *feed_id,
                ok: false,
                message,
            });
        }
        Command::FetchOriginal { entry_id } => {
            signal.post_fetch_outcome(FetchOutcome {
                entry_id: *entry_id,
                status: crate::article::FETCH_FAILED,
                message,
            });
        }
        Command::FlushOutbox
        | Command::RefreshEntry { .. }
        | Command::Configure(_)
        | Command::SetSyncInterval { .. }
        | Command::SetRetention { .. }
        | Command::SetWifiOnly { .. }
        | Command::CameToFront
        | Command::Shutdown => {}
    }
}

/// Apply local mutation now, on calling (Qt) thread.
///
/// Synchronous, not via worker: fast local transaction; inline lets UI update
/// same frame as tap. Server hears on next flush: outbox's point.
///
/// # Errors
///
/// [`vuo_core::Error::Db`] if transaction can't open or commit, or outbox or
/// entry write fails.
pub fn apply_local_status(
    db: &mut Database,
    id: EntryId,
    status: EntryStatus,
) -> vuo_core::Result<()> {
    let now = chrono_now();
    db.with_tx(|tx| outbox::queue(tx, id, DesiredValue::Status(status), now))
}

/// As [`apply_local_status`], for the starred flag.
///
/// # Errors
///
/// Returns [`vuo_core::Error::Db`] if the transaction cannot be opened or
/// committed, or the outbox or entry write fails.
pub fn apply_local_starred(db: &mut Database, id: EntryId, starred: bool) -> vuo_core::Result<()> {
    let now = chrono_now();
    db.with_tx(|tx| outbox::queue(tx, id, DesiredValue::Starred(starred), now))
}

/// Apply same status to many entries at once, one transaction.
///
/// "Mark all read" in scope without server-side equivalent (unread, starred,
/// all): intent expanded over concrete entries user sees.
///
/// Entries that have the status already are left out: nothing to tell the
/// server. Returns count queued.
///
/// # Errors
///
/// [`vuo_core::Error::Db`] if any read or write fails. One transaction: failure
/// applies none.
pub fn apply_local_status_bulk(
    db: &mut Database,
    ids: &[EntryId],
    status: EntryStatus,
) -> vuo_core::Result<usize> {
    let now = chrono_now();
    db.with_tx(|tx| {
        let mut queued = 0_usize;
        for id in ids {
            if store::entry_status(tx, *id)? == Some(status) {
                continue;
            }
            outbox::queue(tx, *id, DesiredValue::Status(status), now)?;
            queued = queued.saturating_add(1);
        }
        Ok(queued)
    })
}

/// Mark every unread entry in feed read, locally and in outbox.
///
/// Expands to concrete unread entries in mirror, one outbox row each; returns
/// count.
///
/// # Errors
///
/// [`vuo_core::Error::Db`] if reading unread entries or queueing fails;
/// transaction applies none.
pub fn apply_local_mark_feed_read(db: &mut Database, feed_id: i64) -> vuo_core::Result<usize> {
    let now = chrono_now();
    db.with_tx(|tx| outbox::queue_mark_feed_read(tx, feed_id, now))
}

/// As [`apply_local_mark_feed_read`], for every feed in category.
///
/// # Errors
///
/// [`vuo_core::Error::Db`] if reading unread entries or queueing fails;
/// transaction applies none.
pub fn apply_local_mark_category_read(
    db: &mut Database,
    category_id: i64,
) -> vuo_core::Result<usize> {
    let now = chrono_now();
    db.with_tx(|tx| outbox::queue_mark_category_read(tx, category_id, now))
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Where Vuo keeps data and credentials on device.
///
/// §7: *the API key is stored under the app's data directory with restrictive
/// permissions, relying on Sailfish's home encryption. No custom keyring, no
/// `SQLCipher`, unless a concrete threat model justifies it.*
///
/// Token **not** in SQLite mirror on purpose: mirror = cache deleted, copied
/// for debugging, handed to developer with bug report; credential would travel
/// along.
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// The SQLite mirror.
    pub database: PathBuf,
    /// The account file: server, API key and settings, as JSON.
    pub account: PathBuf,
    /// Expected location of user-supplied CA certificate, for self-hosted
    /// instance with private CA (§9.1). Fixed path, no file picker: rare
    /// deliberate act; user-chosen path = one more thing to validate.
    pub ca_certificate: PathBuf,
    /// When mirror last synced, Unix seconds in file.
    ///
    /// Written after each successful sync, read at worker start: session's
    /// first automatic sync scheduled from last one, not run on open. File
    /// beside database, not row: one small read, no query.
    pub last_sync: PathBuf,
}

impl AppPaths {
    /// Standard layout under explicit base directory.
    ///
    /// Split from [`AppPaths::resolve`]: layout and configured-or-not decision
    /// testable without mutating process-wide env (unsafe in threaded runner).
    #[must_use]
    pub fn under(base: impl Into<PathBuf>) -> Self {
        let base = base.into();
        AppPaths {
            database: base.join("vuo.sqlite"),
            account: base.join("account.json"),
            ca_certificate: base.join("ca.pem"),
            last_sync: base.join("last-sync"),
        }
    }

    /// Resolve standard locations, honouring `XDG_DATA_HOME`.
    ///
    /// `<data>/harbour-vuo/harbour-vuo`, two levels: only directory sandbox
    /// lets app write. Sailjail whitelists
    /// `$HOME/.local/share/<OrganizationName>/<ApplicationName>` from desktop
    /// entry's `[X-Sailjail]` section; both names `harbour-vuo` there.
    #[must_use]
    pub fn resolve() -> Option<Self> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?
            .join("harbour-vuo/harbour-vuo");
        Some(Self::under(base))
    }

    /// `Some` only once account written.
    ///
    /// `None` when never set up: not error, what first run looks like.
    #[must_use]
    pub fn configured(self) -> Option<Self> {
        self.account.exists().then_some(self)
    }

    /// Resolve paths and confirm an account has been configured.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        Self::resolve()?.configured()
    }
}

/// Wait before next automatic sync, given interval and last sync (Unix
/// seconds), at `now`.
///
/// `None` interval = "Manual only": never. Never synced or overdue → due almost
/// at once (short pause: freshly opened app draws list before touching
/// network). Else remainder of interval.
#[must_use]
pub fn next_sync_delay(
    interval_minutes: Option<i64>,
    last_sync: Option<i64>,
    now: i64,
) -> Option<std::time::Duration> {
    const SOON: u64 = 10;
    let minutes = interval_minutes?;
    let Some(last) = last_sync else {
        return Some(std::time::Duration::from_secs(SOON));
    };
    let due_at = last.saturating_add(minutes.saturating_mul(60));
    let remaining = due_at.saturating_sub(now);
    Some(std::time::Duration::from_secs(
        remaining.max(0).unsigned_abs().max(SOON),
    ))
}

/// The last-sync stamp, if there is one.
#[must_use]
pub fn read_sync_time(stamp: &std::path::Path) -> Option<i64> {
    std::fs::read_to_string(stamp)
        .ok()
        .and_then(|text| text.trim().parse::<i64>().ok())
}

/// Note mirror just synced. Best-effort: unwritten stamp costs one extra
/// background run, not data.
pub fn record_sync_time(stamp: &std::path::Path) {
    if let Err(e) = std::fs::write(stamp, format!("{}\n", chrono_now())) {
        tracing::info!(error = %e, path = %stamp.display(), "could not record the sync time");
    }
}

/// Refuse to name a mirrored feed or article to a server mirror wasn't filled
/// from: same number, something else there. `confirmed` as in
/// [`flush_to_own_account`].
///
/// # Errors
///
/// - [`vuo_core::Error::AnotherAccount`] when server is another account's.
/// - Transport, HTTP or protocol error when feed list can't be fetched.
/// - [`vuo_core::Error::Db`] when mirror read fails.
pub async fn own_account_only(
    db: &Database,
    client: &MinifluxClient,
    confirmed: &mut bool,
) -> vuo_core::Result<()> {
    if !*confirmed {
        *confirmed = sync::pull::serves_the_mirrored_account(db, client).await?;
    }
    if *confirmed {
        Ok(())
    } else {
        Err(vuo_core::Error::AnotherAccount)
    }
}

/// Send queue, unless server isn't the one mirror was filled from. `confirmed`
/// remembers a yes, so feed list is asked for once per account handed over.
///
/// Another account: nothing sent, queue kept; next sync starts mirror over.
///
/// # Errors
///
/// - Transport, HTTP or protocol error when feed list can't be fetched.
/// - [`vuo_core::Error::Db`] when mirror or outbox read/write fails.
pub async fn flush_to_own_account(
    db: &mut Database,
    client: &MinifluxClient,
    confirmed: &mut bool,
) -> vuo_core::Result<sync::replay::ReplayOutcome> {
    if !*confirmed {
        *confirmed = sync::pull::serves_the_mirrored_account(db, client).await?;
    }
    if *confirmed {
        return sync::replay::flush(db, client).await;
    }
    tracing::warn!("queued actions belong to another account; the next sync starts over");
    Ok(sync::replay::ReplayOutcome::default())
}

/// Drop the last-sync stamp: account changed, next automatic sync is due soon.
pub fn forget_sync_time(stamp: &std::path::Path) {
    if let Err(e) = std::fs::remove_file(stamp) {
        tracing::debug!(error = %e, path = %stamp.display(), "no sync time to forget");
    }
}

/// The stored account. Written with owner-only permissions.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Account {
    /// The Miniflux instance's address, as the user entered it.
    pub server_url: String,
    /// The API key.
    pub token: String,
    /// Whether to trust CA certificate at [`AppPaths::ca_certificate`].
    ///
    /// Off unless user enables *and* file exists. §9.1 offers per-host CA so
    /// nobody needs "ignore certificate errors" switch; none exists, this isn't
    /// one.
    #[serde(default)]
    pub use_custom_ca: bool,
    /// 0 strict, 1 ask, 2 allow. See `settings::MEDIA_*`.
    #[serde(default = "default_media_policy")]
    pub media_policy: i32,
    /// Index into `settings::SYNC_INTERVALS_MINUTES`.
    #[serde(default = "default_sync_interval_index")]
    pub sync_interval_index: i32,
    #[serde(default)]
    /// Whether automatic syncs are limited to Wi-Fi; see [`Command::SetWifiOnly`].
    pub wifi_only: bool,
    /// When an opened article is marked read. See `settings::MARK_READ_*`.
    #[serde(default = "default_mark_read_delay_index")]
    pub mark_read_delay_index: i32,
    /// How long read, unfavourited articles kept locally. Index into
    /// `settings::RETENTION_DAYS`; 0 keeps everything.
    #[serde(default)]
    pub retention_index: i32,
    /// Whether to notify when sync brings new articles while Vuo on cover.
    ///
    /// Off unless asked, and off for account predating setting: update starting
    /// to interrupt reader because author thought so = surprise, not setting
    /// (same reasoning as `settings::RETENTION_DEFAULT_INDEX`, other
    /// direction).
    #[serde(default)]
    pub notify_new_articles: bool,
}

fn default_media_policy() -> i32 {
    crate::settings::MEDIA_ASK
}

fn default_sync_interval_index() -> i32 {
    crate::settings::SYNC_INTERVAL_DEFAULT_INDEX
}

fn default_mark_read_delay_index() -> i32 {
    crate::settings::MARK_READ_DEFAULT_INDEX
}

impl Default for Account {
    fn default() -> Self {
        Account {
            server_url: String::new(),
            token: String::new(),
            use_custom_ca: false,
            media_policy: default_media_policy(),
            sync_interval_index: default_sync_interval_index(),
            wifi_only: false,
            mark_read_delay_index: default_mark_read_delay_index(),
            retention_index: crate::settings::RETENTION_DEFAULT_INDEX,
            notify_new_articles: false,
        }
    }
}

/// Read account file.
///
/// # Errors
///
/// [`vuo_core::Error::Config`] if file unreadable (incl. not existing yet) or
/// not valid account. Message never quotes file contents.
pub fn load_account(path: &std::path::Path) -> vuo_core::Result<Account> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| vuo_core::Error::Config(format!("could not read the account file: {e}")))?;
    serde_json::from_str(&raw).map_err(|e| {
        vuo_core::Error::Config(format!(
            "the account file is malformed ({:?} at line {}, column {})",
            e.classify(),
            e.line(),
            e.column()
        ))
    })
}

/// Write account file with mode 0600.
///
/// Permissions set *before* writing credential: created world-readable then
/// chmod'ed = readable window; enough on shared device.
///
/// `OpenOptions::mode` applies only at CREATION: does nothing for existing file
/// (older build, restored backup, hand-written). Covered by tightening mode
/// explicitly after open; `truncate(true)` already emptied file, so narrowed
/// before anything sensitive goes in.
///
/// # Errors
///
/// [`vuo_core::Error::Config`] if data directory can't be created, file can't
/// open or be restricted to 0600, or account can't be encoded or written.
pub fn save_account(path: &std::path::Path, account: &Account) -> vuo_core::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            vuo_core::Error::Config(format!("could not create the data directory: {e}"))
        })?;
    }

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }

    let mut file = options
        .open(path)
        .map_err(|e| vuo_core::Error::Config(format!("could not write the account file: {e}")))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| {
                vuo_core::Error::Config(format!("could not secure the account file: {e}"))
            })?;
    }

    let json = serde_json::to_vec_pretty(account)
        .map_err(|e| vuo_core::Error::Config(format!("could not encode the account: {e}")))?;
    file.write_all(&json)
        .map_err(|e| vuo_core::Error::Config(format!("could not write the account file: {e}")))?;
    Ok(())
}

/// Transport config for account, incl. CA if configured.
///
/// CA read only for `https` server. Private CA = statement about TLS;
/// plain-`http` instance (over VPN, tunnel = encryption) has no handshake for
/// it. Demanding file anyway lets setting break unrelated config: switch on, no
/// `ca.pem`, `http://` server → "custom CA certificate ... could not be read",
/// naming file user has no reason to have.
///
/// # Errors
///
/// [`vuo_core::Error::CustomCa`] if account uses custom CA with `https` server
/// and certificate unreadable.
pub fn transport_config_for(
    paths: &AppPaths,
    account: &Account,
) -> vuo_core::Result<TransportConfig> {
    let mut config = TransportConfig::default();
    let uses_tls =
        vuo_core::api::server_address(&account.server_url).is_ok_and(|url| url.scheme() == "https");
    if account.use_custom_ca && uses_tls {
        let pem = std::fs::read(&paths.ca_certificate).map_err(|e| {
            vuo_core::Error::CustomCa(format!(
                "the custom CA certificate at {} could not be read: {e}",
                paths.ca_certificate.display()
            ))
        })?;
        config.extra_ca_pem = Some(pem);
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_never_prints_the_account_it_carries() {
        let account = WorkerAccount {
            database: PathBuf::from("/home/defaultuser/.local/share/harbour-vuo/vuo.sqlite"),
            server: url::Url::parse("https://alice:hunter2@miniflux.example/").expect("url"),
            token: ApiToken::new("s3cr3t-key"),
            transport: TransportConfig::default(),
        };
        let printed = format!("{:?}", Command::Configure(Box::new(account)));
        for probe in [
            "hunter2",
            "alice",
            "miniflux.example",
            "s3cr3t-key",
            "defaultuser",
        ] {
            assert!(
                !printed.contains(probe),
                "{probe:?} survived the redaction: {printed}"
            );
        }
        assert_eq!(Command::TestConnection { test: 1 }.name(), "TestConnection");
    }

    #[test]
    fn the_next_sync_is_scheduled_from_the_last_one() {
        let now = 1_000_000;
        let secs = |d: Option<std::time::Duration>| d.map(|d| d.as_secs());
        assert_eq!(next_sync_delay(None, Some(now), now), None, "manual only");
        assert_eq!(
            secs(next_sync_delay(Some(30), None, now)),
            Some(10),
            "never synced: soon, after the list has been drawn"
        );
        assert_eq!(
            secs(next_sync_delay(Some(30), Some(now - 3600), now)),
            Some(10),
            "overdue: soon"
        );
        assert_eq!(
            secs(next_sync_delay(Some(30), Some(now - 10 * 60), now)),
            Some(20 * 60),
            "ten minutes into a half hour: twenty to go"
        );
        assert_eq!(
            secs(next_sync_delay(Some(30), Some(now - 30 * 60 + 5), now)),
            Some(10),
            "five seconds to go still waits the short pause, never less"
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let stamp = dir.path().join("last-sync");
        assert_eq!(read_sync_time(&stamp), None, "no stamp yet");
        let before = chrono_now();
        record_sync_time(&stamp);
        let after = chrono_now();
        let recorded = read_sync_time(&stamp).expect("a stamp");
        assert!(
            (before..=after).contains(&recorded),
            "the stamp is the time it was written: {before} <= {recorded} <= {after}"
        );
    }

    #[test]
    fn a_missing_custom_ca_fails_loudly_rather_than_falling_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths {
            database: dir.path().join("db.sqlite"),
            account: dir.path().join("account.json"),
            ca_certificate: dir.path().join("absent.pem"),
            last_sync: dir.path().join("last-sync"),
        };
        let account = Account {
            server_url: "https://h.example/".into(),
            token: "t".into(),
            use_custom_ca: true,
            ..Account::default()
        };
        let err = transport_config_for(&paths, &account).expect_err("should refuse");
        assert!(err.to_string().contains("could not be read"), "{err}");
    }

    const TEST_CA_PEM: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIDDzCCAfegAwIBAgIUdRtsISsyGOb74MwXRLNVZV3gzOkwDQYJKoZIhvcNAQEL\n\
BQAwFjEUMBIGA1UEAwwLVnVvIFRlc3QgQ0EwIBcNMjYwODI4MTgyNjU5WhgPMjEy\n\
NjA4MDQxODI2NTlaMBYxFDASBgNVBAMMC1Z1byBUZXN0IENBMIIBIjANBgkqhkiG\n\
9w0BAQEFAAOCAQ8AMIIBCgKCAQEAsw3RlnIknfUGFlQnR2Nz21l9//UnOCboAvZV\n\
iOaXzQYaFjepYSTTdYcrNjuvxh5SmThKr8LyT2RygxkjI/jo6TFT/PeaqD4NkMsH\n\
4lLxRFGHnsBtq8pGUJOYsG9DdRGvLaCQti5spfkNiElD0QxzH6ZPwGWRKJYi1szG\n\
KNrIe6lYInC1tfI7Twxhte1vMTEeITrZR1FnNkV24Fki4dPZeYr3IAHDJCkYzBqQ\n\
Z5MGjwCB1AJ3gB3oeFbgVmy0Lh8mIz7erGEMD8VfOQ1M2gaglymCRy2dpps/OMa9\n\
iy1zXnGT8xdmI0H3DCg8JQR2DBSP7k/KZH+q3WZOky6FZiU1wwIDAQABo1MwUTAd\n\
BgNVHQ4EFgQUDg3uic6vnPmu8XcrbFHI0vZ+HfowHwYDVR0jBBgwFoAUDg3uic6v\n\
nPmu8XcrbFHI0vZ+HfowDwYDVR0TAQH/BAUwAwEB/zANBgkqhkiG9w0BAQsFAAOC\n\
AQEAIAHzIceTVXtzNzAb66/mU3q51jv7luE9P13FbC76NM9+GbUWoQckroKvd3lt\n\
XZ+Diiv3gxfRbgOjMa1SaJcBMyWi5iEkM2/Ljc1zYAPR3RhfhDUdUPukwmcPy74u\n\
gL0usN+U5YUBGaFwvRgvO/9Vrxhgw4o5QI1AwXMq49e0B3S9F502etJUpbCaXfND\n\
1HvfrW3DQouGqouD0RbbTyEjBpsoI2HZKN2irYq81VBhgDX/NKs1lySVYoz9/JPM\n\
B/ICqFxm4tqVyVqqaxdhkS/DJcUPIyEhhwLStjHyLGh364xT06vcDdcRmGyuCSlb\n\
EQBBQIobIy41+aQiMsM0XBYH3Q==\n\
-----END CERTIFICATE-----\n";

    #[test]
    fn the_command_guard_clears_the_spinner_however_the_arm_ends() {
        use crate::context::SyncSignal;

        let signal = SyncSignal::default();

        signal.set_running(true);
        {
            let _guard = CommandGuard {
                signal: &signal,
                changed: false,
                clears_spinner: true,
                trims_allocator: false,
            };
        }
        assert!(
            !signal.is_running(),
            "an arm that did nothing must still leave the spinner cleared"
        );
        assert_eq!(
            signal.generation(),
            0,
            "and must not move the mirror generation it did not change"
        );

        signal.set_running(true);
        {
            let mut guard = CommandGuard {
                signal: &signal,
                changed: true,
                clears_spinner: false,
                trims_allocator: false,
            };
            guard.changed = true;
        }
        assert!(
            signal.is_running(),
            "a flush must not switch off a refresh's spinner"
        );
        assert_eq!(signal.generation(), 1, "but it did change the mirror");

        signal.set_running(true);
        fn arm_that_returns_early(signal: &SyncSignal) {
            let _guard = CommandGuard {
                signal,
                changed: false,
                clears_spinner: true,
                trims_allocator: false,
            };
            #[allow(clippy::needless_return)]
            return;
        }
        arm_that_returns_early(&signal);
        assert!(!signal.is_running(), "an early return must still clear");
    }

    fn server_answering(status: u16, body: &'static str) -> url::Url {
        use std::io::{BufRead as _, BufReader, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}/", listener.local_addr().expect("address"));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("reply");
            }
        });
        url::Url::parse(&base).expect("url")
    }

    fn answers_from(server: url::Url, commands: Vec<Command>) -> Vec<Notice> {
        let dir = tempfile::tempdir().expect("tempdir");
        let signal = std::sync::Arc::new(crate::context::SyncSignal::default());
        let (seen, events) = mpsc::channel();
        let worker = Worker::spawn(std::sync::Arc::clone(&signal), move |event| {
            if !matches!(event, Event::SyncStarted) {
                seen.send(event).ok();
            }
        });
        assert!(worker.send(Command::Configure(Box::new(WorkerAccount {
            database: dir.path().join("vuo.sqlite"),
            server,
            token: ApiToken::new("t"),
            transport: TransportConfig::default(),
        }))));
        commands
            .into_iter()
            .map(|command| {
                let syncs = matches!(command, Command::Sync);
                assert!(worker.send(command));
                events
                    .recv_timeout(std::time::Duration::from_secs(20))
                    .expect("the command ends");
                if syncs {
                    let last = signal.last_sync_after(0).expect("the sync ended");
                    let failure = last.failure.expect("a failure");
                    Notice::SyncFailed {
                        auth: failure.auth,
                        message: failure.message,
                    }
                } else {
                    signal.take_notice(|_| true).expect("an answer")
                }
            })
            .collect()
    }

    fn message_of(notice: &Notice) -> &str {
        match notice {
            Notice::ConnectionTested { message, .. }
            | Notice::Unsubscribed { message, .. }
            | Notice::Subscribed { message, .. }
            | Notice::FeedUpdated { message, .. }
            | Notice::SyncFailed { message, .. } => message,
            Notice::FeedsFound { .. } => "",
        }
    }

    #[test]
    fn every_page_gets_a_reason_it_has_words_for() {
        let commands = vec![
            Command::Sync,
            Command::TestConnection { test: 1 },
            Command::FindFeeds {
                address: "https://blog.example".to_owned(),
            },
            Command::Subscribe {
                feed_url: "https://blog.example/feed.xml".to_owned(),
            },
            Command::Unsubscribe { feed_id: 1 },
            Command::UpdateFeed {
                feed_id: 1,
                update: vuo_core::api::client::FeedPatch::default(),
            },
        ];
        let answers = answers_from(server_answering(502, ""), commands);
        assert_eq!(answers.len(), 6);
        for answer in answers {
            assert_eq!(message_of(&answer), "status|502", "{answer:?}");
        }
    }

    #[test]
    fn a_failed_full_text_fetch_gives_a_reason_the_page_has_words_for() {
        let dir = tempfile::tempdir().expect("tempdir");
        let signal = std::sync::Arc::new(crate::context::SyncSignal::default());
        let (seen, events) = mpsc::channel();
        let worker = Worker::spawn(std::sync::Arc::clone(&signal), move |event| {
            seen.send(event).ok();
        });
        assert!(worker.send(Command::Configure(Box::new(WorkerAccount {
            database: dir.path().join("vuo.sqlite"),
            server: server_answering(502, ""),
            token: ApiToken::new("t"),
            transport: TransportConfig::default(),
        }))));
        assert!(worker.send(Command::FetchOriginal { entry_id: 7 }));
        events
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the fetch ends");
        let outcome = signal.take_fetch_outcome(7).expect("an answer");
        assert_eq!(outcome.message, "status|502");
    }

    #[test]
    fn the_connection_test_hands_over_the_reason() {
        for (body, reason) in [
            (r#"{"error_message":"access unauthorized"}"#, "key|"),
            ("<html><body>Sign in</body></html>", "proxy|"),
        ] {
            let test = vec![Command::TestConnection { test: 1 }];
            let answers = answers_from(server_answering(401, body), test);
            assert!(
                matches!(&answers[..], [Notice::ConnectionTested { ok: false, message, .. }]
                    if message.starts_with(reason)),
                "{body}: {answers:?}"
            );
        }
    }

    struct RefusedWorker {
        worker: Worker,
        signal: std::sync::Arc<crate::context::SyncSignal>,
        refusals: mpsc::Receiver<()>,
        dir: tempfile::TempDir,
    }

    impl RefusedWorker {
        fn new() -> Self {
            let signal = std::sync::Arc::new(crate::context::SyncSignal::default());
            let (refused, refusals) = mpsc::channel();
            let worker = Worker::spawn(std::sync::Arc::clone(&signal), move |event| {
                if matches!(event, Event::SyncFailed { .. }) {
                    refused.send(()).ok();
                }
            });
            let rig = RefusedWorker {
                worker,
                signal,
                refusals,
                dir: tempfile::tempdir().expect("tempdir"),
            };
            rig.configure();
            rig
        }

        fn configure(&self) {
            assert!(self.worker.send(Command::Configure(Box::new(WorkerAccount {
                database: self.dir.path().join("vuo.sqlite"),
                server: url::Url::parse("https://h.example/").expect("url"),
                token: ApiToken::new("t"),
                transport: TransportConfig {
                    extra_ca_pem: Some(b"not a certificate".to_vec()),
                    ..TransportConfig::default()
                },
            }))));
            self.refusals
                .recv_timeout(std::time::Duration::from_secs(20))
                .expect("the worker refuses the account");
        }

        fn handle(&self, command: Command) {
            assert!(self.worker.send(command));
            self.configure();
        }

        fn answer_to(&self, command: Command) -> Option<Notice> {
            self.handle(command);
            self.signal.take_notice(|_| true)
        }
    }

    #[test]
    fn a_refresh_for_an_account_the_worker_cannot_use_ends_and_says_why() {
        let refused = RefusedWorker::new();
        refused.signal.set_running(true);
        refused.handle(Command::Sync);

        assert!(!refused.signal.is_running(), "the spinner runs forever");
        let last = refused.signal.last_sync_after(0).expect("an answer");
        let failure = last.failure.expect("a failure");
        assert!(!failure.auth);
        assert!(failure.message.starts_with("certificate|"), "{failure:?}");
    }

    #[test]
    fn a_connection_test_for_an_account_the_worker_cannot_use_says_why() {
        let answer = RefusedWorker::new().answer_to(Command::TestConnection { test: 3 });
        assert!(
            matches!(&answer, Some(Notice::ConnectionTested { test: 3, ok: false, message, .. })
                if message.starts_with("certificate|")),
            "{answer:?}"
        );
    }

    #[test]
    fn a_feed_change_for_an_account_the_worker_cannot_use_says_why() {
        let refused = RefusedWorker::new();
        for command in [
            Command::FindFeeds {
                address: "https://h.example/".to_owned(),
            },
            Command::Subscribe {
                feed_url: "https://h.example/feed".to_owned(),
            },
        ] {
            let name = command.name();
            let answer = refused.answer_to(command);
            assert!(
                matches!(&answer, Some(Notice::Subscribed { ok: false, message })
                    if message.starts_with("certificate|")),
                "{name}: {answer:?}"
            );
        }

        let answer = refused.answer_to(Command::Unsubscribe { feed_id: 1 });
        assert!(
            matches!(&answer, Some(Notice::Unsubscribed { ok: false, message })
                if message.contains("certificate")),
            "{answer:?}"
        );

        let answer = refused.answer_to(Command::UpdateFeed {
            feed_id: 5,
            update: vuo_core::api::client::FeedPatch::default(),
        });
        assert!(
            matches!(&answer, Some(Notice::FeedUpdated { feed_id: 5, ok: false, message })
                if message.starts_with("certificate|")),
            "{answer:?}"
        );
    }

    #[test]
    fn a_full_text_fetch_for_an_account_the_worker_cannot_use_says_why() {
        let refused = RefusedWorker::new();
        refused.handle(Command::FetchOriginal { entry_id: 7 });
        let outcome = refused.signal.take_fetch_outcome(7).expect("an answer");
        assert_eq!(outcome.status, crate::article::FETCH_FAILED);
        assert!(outcome.message.starts_with("certificate|"), "{outcome:?}");
    }

    #[test]
    fn an_opened_article_gets_its_answer_from_a_worker_without_an_account() {
        let signal = std::sync::Arc::new(crate::context::SyncSignal::default());
        let worker = Worker::spawn(std::sync::Arc::clone(&signal), |_| {});
        assert!(worker.send(Command::RefreshEntry { entry_id: 7 }));
        drop(worker);
        assert_eq!(signal.take_entry_refreshed(7), Some(false));
    }

    #[test]
    fn a_plain_http_server_never_needs_a_ca_certificate() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths {
            database: dir.path().join("db.sqlite"),
            account: dir.path().join("account.json"),
            ca_certificate: dir.path().join("absent.pem"),
            last_sync: dir.path().join("last-sync"),
        };
        let account = Account {
            server_url: "http://10.77.0.1:8083/".into(),
            token: "t".into(),
            use_custom_ca: true,
            ..Account::default()
        };
        let config = transport_config_for(&paths, &account)
            .expect("an http server must not require a CA file");
        assert!(config.extra_ca_pem.is_none());

        let https = Account {
            server_url: "https://10.77.0.1:8083/".into(),
            ..account
        };
        transport_config_for(&paths, &https).unwrap_err();
    }

    #[test]
    fn an_address_without_a_scheme_still_gets_the_custom_ca() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::under(dir.path());
        std::fs::write(&paths.ca_certificate, TEST_CA_PEM).expect("write");
        let account = Account {
            server_url: "h.example".into(),
            token: "t".into(),
            use_custom_ca: true,
            ..Account::default()
        };
        let config = transport_config_for(&paths, &account).expect("config");
        assert!(config.extra_ca_pem.is_some(), "the address means https");
    }

    #[test]
    fn a_configured_ca_reaches_the_transport() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ca = dir.path().join("ca.pem");
        std::fs::write(&ca, TEST_CA_PEM).expect("write");
        let paths = AppPaths {
            database: dir.path().join("db.sqlite"),
            account: dir.path().join("account.json"),
            ca_certificate: ca,
            last_sync: dir.path().join("last-sync"),
        };
        let account = Account {
            server_url: "https://h.example/".into(),
            token: "t".into(),
            use_custom_ca: true,
            ..Account::default()
        };
        let config = transport_config_for(&paths, &account).expect("config");
        assert!(
            config.extra_ca_pem.is_some(),
            "the CA setting must actually reach the client"
        );

        Transport::new(
            url::Url::parse("https://h.example/").expect("url"),
            ApiToken::new("t"),
            &config,
        )
        .expect("a configured CA must produce a usable transport");

        let off = Account {
            use_custom_ca: false,
            ..account
        };
        assert!(transport_config_for(&paths, &off)
            .expect("config")
            .extra_ca_pem
            .is_none());
    }

    #[test]
    fn the_account_file_is_not_world_readable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("account.json");
        save_account(
            &path,
            &Account {
                server_url: "https://h.example/".into(),
                token: "secret".into(),
                use_custom_ca: false,
                ..Account::default()
            },
        )
        .expect("write");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "the API key must not be readable by other users"
            );
        }

        let read_back = load_account(&path).expect("read");
        assert_eq!(read_back.token, "secret");
    }

    #[test]
    #[cfg(unix)]
    fn overwriting_an_existing_account_file_still_secures_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("account.json");
        std::fs::write(&path, "{}").expect("pre-create");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod");

        save_account(
            &path,
            &Account {
                server_url: "https://h.example/".into(),
                token: "secret".into(),
                use_custom_ca: false,
                ..Account::default()
            },
        )
        .expect("write");

        let mode = std::fs::metadata(&path).expect("stat").permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "overwriting an existing account file must tighten its permissions, \
             not inherit whatever was there"
        );
    }

    #[test]
    fn a_malformed_account_file_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("account.json");
        std::fs::write(&path, "not json at all").expect("write");
        load_account(&path).unwrap_err();
    }

    #[test]
    fn an_unconfigured_device_reports_no_paths_rather_than_failing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let base = dir.path().join("harbour-vuo");
        std::fs::create_dir_all(&base).expect("mkdir");

        assert!(
            AppPaths::under(&base).configured().is_none(),
            "with no account file a background sync must not start"
        );

        std::fs::write(base.join("account.json"), "{}").expect("write");
        let paths = AppPaths::under(&base)
            .configured()
            .expect("an account file means configured");
        assert_eq!(paths.database, base.join("vuo.sqlite"));
        assert_eq!(paths.ca_certificate, base.join("ca.pem"));
    }

    #[test]
    fn a_second_flush_request_does_not_push_the_deadline_back() {
        let started = std::time::Instant::now();

        let armed = arm_flush(None, started).expect("the first request arms the window");
        assert_eq!(armed, started + FLUSH_DEBOUNCE);

        assert_eq!(
            arm_flush(Some(armed), started + FLUSH_DEBOUNCE / 2),
            Some(armed),
            "re-arming on each request would make this an idle timeout, and a \
             reader marking an article every few seconds would never be flushed"
        );
    }

    #[test]
    fn a_sync_subsumes_a_flush_that_falls_due_with_it() {
        let now = std::time::Instant::now();
        let past = now.checked_sub(std::time::Duration::from_secs(1)).unwrap();

        assert_eq!(
            due_work(Some(past), Some(past), now),
            Some(DueWork::Sync),
            "a sync replays the outbox, so it takes precedence over a flush"
        );
        assert_eq!(due_work(None, Some(past), now), Some(DueWork::Flush));
        assert_eq!(due_work(Some(past), None, now), Some(DueWork::Sync));
    }

    #[test]
    fn nothing_is_due_before_its_deadline() {
        let now = std::time::Instant::now();
        let soon = now + std::time::Duration::from_secs(30);

        assert_eq!(due_work(Some(soon), Some(soon), now), None);
        assert_eq!(due_work(None, None, now), None);
    }

    #[test]
    fn the_wait_ends_on_the_nearer_of_the_two_deadlines() {
        let now = std::time::Instant::now();
        let sync_at = now + std::time::Duration::from_secs(3600);
        let flush_at = now + FLUSH_DEBOUNCE;

        assert_eq!(earliest(Some(sync_at), Some(flush_at)), Some(flush_at));
        assert_eq!(earliest(Some(flush_at), Some(sync_at)), Some(flush_at));
        assert_eq!(earliest(None, Some(flush_at)), Some(flush_at));
        assert_eq!(earliest(Some(sync_at), None), Some(sync_at));
        assert_eq!(earliest(None, None), None);
    }

    #[test]
    fn the_flush_window_stays_within_a_reading_session() {
        assert!(
            FLUSH_DEBOUNCE >= std::time::Duration::from_secs(20),
            "shorter than this and a normal reading pace outruns the window"
        );
        assert!(
            FLUSH_DEBOUNCE <= std::time::Duration::from_secs(120),
            "longer than this and the server is visibly behind the phone"
        );
        assert!(
            FLUSH_AFTER_START < FLUSH_DEBOUNCE,
            "an outbox carried over from last time has already waited; it \
             should not wait a whole window again"
        );
    }

    #[test]
    fn only_automatic_work_consults_the_network() {
        const SOURCE: &str = include_str!("worker.rs");
        let production = SOURCE
            .split_once("#[cfg(test)]")
            .map_or(SOURCE, |(before, _)| before);

        assert_eq!(
            production.matches("net::probe").count(),
            1,
            "the network is read in exactly one place. A second reading is \
             either a command path that should not be gated at all, or two \
             answers for one decision."
        );

        assert_eq!(
            production.matches("network()").count(),
            1,
            "and that reading is used in one place"
        );
        let probe_at = production
            .find("network()")
            .unwrap_or_else(|| panic!("the network is not read at all"));
        let handles_commands_at = production
            .find("match command {")
            .unwrap_or_else(|| panic!("the worker no longer dispatches on a command"));
        assert!(
            probe_at < handles_commands_at,
            "the network is read while a command is being HANDLED. Everything \
             below `match command` includes the commands the user sent, and \
             gating those would mean a pulled refresh doing nothing on a \
             mobile connection, with no way for the reader to tell why."
        );
    }

    #[test]
    fn a_sync_that_ran_is_followed_by_one_an_interval_later() {
        let now = std::time::Instant::now();

        let next = next_interval_after(Some(60), now).expect("an hourly account reschedules");
        assert_eq!(next - now, std::time::Duration::from_secs(3600));

        assert_eq!(
            next_interval_after(None, now),
            None,
            "Manual only has no next sync to go back on"
        );
        assert!(
            next_interval_after(Some(0), now).is_some_and(|at| at > now),
            "a stored zero must not resolve to a deadline that is already past"
        );
    }

    #[test]
    fn refused_work_stays_due_and_is_looked_at_again() {
        let now = std::time::Instant::now();
        let retry = std::time::Duration::from_secs(60);
        let again = Some(now + retry);
        let later = Some(now + FLUSH_AFTER_START);

        assert_eq!(
            after_refusal(Some(DueWork::Sync), Some(now), Some(now), now, retry),
            (again, again),
            "a sync and the marks waiting with it"
        );
        assert_eq!(
            after_refusal(Some(DueWork::Flush), None, Some(now), now, retry),
            (None, again),
            "marks stay due with Manual only as well, and bring no sync with them"
        );
        assert_eq!(
            after_refusal(Some(DueWork::Flush), later, Some(now), now, retry),
            (later, again),
            "a sync that was not refused keeps its time"
        );
        assert_eq!(
            after_refusal(Some(DueWork::Sync), Some(now), None, now, retry),
            (again, None),
            "no marks, no flush"
        );
    }

    #[test]
    fn looks_at_a_missing_network_get_rarer_up_to_a_quarter_of_an_hour() {
        let minutes: Vec<u64> = [0, 1, 2, 3, 4, 5, u32::MAX]
            .into_iter()
            .map(|refusals| refused_retry_after(refusals).as_secs() / 60)
            .collect();
        assert_eq!(minutes, [1, 2, 4, 8, 15, 15, 15]);
    }

    #[test]
    fn a_new_mark_brings_a_refused_flush_forward() {
        let now = std::time::Instant::now();
        assert_eq!(
            arm_flush(Some(now + REFUSED_RETRY_MAX), now),
            Some(now + FLUSH_DEBOUNCE),
            "the network may be back by now"
        );
    }
}
