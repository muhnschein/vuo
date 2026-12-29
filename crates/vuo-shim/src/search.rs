//! Search scan on own thread, own read-only connection: scan reads every
//! article body, seconds on slow phone. Qt thread submits, polls, never waits.
//! Newer request stops running scan, discards its result. Thread created at
//! start-up, as [`crate::worker::Worker::spawn`].

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

use vuo_core::db::{store, Database};

/// What the scan asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    /// Mirror file to open read-only.
    pub database: PathBuf,
    /// Search text, as typed.
    pub query: String,
    /// Which articles to look at.
    pub filter: store::SearchFilter,
}

/// What the scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Matching articles, as [`store::search_matches`] orders them.
    pub matches: Vec<store::SearchMatch>,
    /// Matching feeds, as [`store::search_feeds`] orders them.
    pub feeds: Vec<store::FeedMatch>,
}

/// Where a submitted search stands.
#[derive(Debug, PartialEq, Eq)]
pub enum SearchPoll {
    /// Still scanning.
    Pending,
    /// Done; result handed over once.
    Ready(Found),
    /// Newer search or cancel took its place: no result coming.
    Superseded,
}

#[derive(Default)]
struct State {
    latest: u64,
    pending: Option<(u64, SearchRequest)>,
    running: Option<Arc<AtomicBool>>,
    found: Option<(u64, Found)>,
    stopping: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    done: Condvar,
}

/// Handle to search thread. Drop stops running scan, joins thread.
pub struct Searcher {
    shared: Arc<Shared>,
    handle: Option<thread::JoinHandle<()>>,
}

impl std::fmt::Debug for Searcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Searcher { .. }")
    }
}

impl Searcher {
    /// Start search thread running [`scan_mirror`].
    #[must_use]
    pub fn spawn() -> Self {
        Self::spawn_with(scan_mirror)
    }

    /// Start search thread running `scan`. `scan` gets stop flag; set when
    /// newer request arrives.
    pub fn spawn_with(
        mut scan: impl FnMut(&SearchRequest, &AtomicBool) -> Found + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("vuo-search".to_owned())
            .spawn(move || {
                tracing::info!("the search thread is running");
                while let Some((ticket, request, stop)) = next_request(&theirs) {
                    let found = scan(&request, &stop);
                    let Ok(mut state) = theirs.state.lock() else {
                        return;
                    };
                    state.running = None;
                    if state.latest == ticket && !stop.load(Ordering::Relaxed) {
                        state.found = Some((ticket, found));
                        theirs.done.notify_all();
                    }
                }
            })
            .ok();
        if handle.is_some() {
            tracing::info!("the search thread is spawned");
        } else {
            tracing::warn!("the search thread could not be created");
        }
        Self { shared, handle }
    }

    /// Queue search; returns its ticket, `None` if thread not running. Stops
    /// scan in progress, drops any result not yet taken.
    #[must_use]
    pub fn submit(&self, request: SearchRequest) -> Option<u64> {
        self.handle.as_ref()?;
        let mut state = self.shared.state.lock().ok()?;
        let ticket = supersede(&mut state);
        state.pending = Some((ticket, request));
        drop(state);
        self.shared.wake.notify_one();
        Some(ticket)
    }

    /// Stop search `ticket` if still latest: scan in progress, queued request,
    /// untaken result.
    pub fn cancel(&self, ticket: u64) {
        if let Ok(mut state) = self.shared.state.lock() {
            if state.latest == ticket {
                supersede(&mut state);
            }
        }
    }

    /// Where search `ticket` stands; [`SearchPoll::Ready`] takes result.
    #[must_use]
    pub fn poll(&self, ticket: u64) -> SearchPoll {
        let Ok(mut state) = self.shared.state.lock() else {
            return SearchPoll::Superseded;
        };
        if state.latest != ticket {
            return SearchPoll::Superseded;
        }
        state
            .found
            .take()
            .map_or(SearchPoll::Pending, |(_, found)| SearchPoll::Ready(found))
    }
}

fn supersede(state: &mut State) -> u64 {
    state.latest = state.latest.wrapping_add(1);
    state.pending = None;
    state.found = None;
    if let Some(stop) = &state.running {
        stop.store(true, Ordering::Relaxed);
    }
    state.latest
}

fn next_request(shared: &Shared) -> Option<(u64, SearchRequest, Arc<AtomicBool>)> {
    let state = shared.state.lock().ok()?;
    let mut state = shared
        .wake
        .wait_while(state, |s| s.pending.is_none() && !s.stopping)
        .ok()?;
    if state.stopping {
        return None;
    }
    let (ticket, request) = state.pending.take()?;
    let stop = Arc::new(AtomicBool::new(false));
    state.running = Some(Arc::clone(&stop));
    drop(state);
    Some((ticket, request, stop))
}

impl Drop for Searcher {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            supersede(&mut state);
            state.stopping = true;
            self.shared.wake.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            handle.join().ok();
        }
    }
}

/// Scan mirror for `request` on fresh read-only connection, closed after: no
/// page cache held between searches. Failure or stop = nothing found.
#[must_use]
pub fn scan_mirror(request: &SearchRequest, stop: &AtomicBool) -> Found {
    let db = match Database::open_read_only(&request.database) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(error = %e, "the search could not open the mirror");
            return Found::default();
        }
    };
    let matches = match store::search_matches(db.conn(), &request.query, &request.filter, stop) {
        Ok(matches) => matches,
        Err(vuo_core::Error::Cancelled) => return Found::default(),
        Err(e) => {
            tracing::warn!(error = %e, "the search failed");
            Vec::new()
        }
    };
    let feeds = store::search_feeds(db.conn(), &request.query, &request.filter).unwrap_or_default();
    Found { matches, feeds }
}

#[cfg(test)]
impl Searcher {
    /// Block until result for `ticket` is there or `timeout` passes; true if
    /// there. Tests only: Qt thread never waits.
    #[must_use]
    pub fn wait_found(&self, ticket: u64, timeout: std::time::Duration) -> bool {
        let Ok(state) = self.shared.state.lock() else {
            return false;
        };
        self.shared
            .done
            .wait_timeout_while(
                state,
                timeout,
                |s| !matches!(&s.found, Some((done, _)) if *done == ticket),
            )
            .is_ok_and(|(state, _)| {
                state
                    .found
                    .as_ref()
                    .is_some_and(|(done, _)| *done == ticket)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const HANG_GUARD: Duration = Duration::from_secs(30);

    fn request(query: &str) -> SearchRequest {
        SearchRequest {
            database: PathBuf::from("unused"),
            query: query.to_owned(),
            filter: store::SearchFilter::default(),
        }
    }

    fn found(query: &str) -> Found {
        Found {
            matches: Vec::new(),
            feeds: vec![store::FeedMatch {
                id: vuo_core::model::FeedId(1),
                title: query.to_owned(),
                unread: 0,
            }],
        }
    }

    #[test]
    fn a_newer_search_stops_the_running_one_and_only_its_answer_lands() {
        let (started_tx, started) = mpsc::channel();
        let (stopped_tx, stopped) = mpsc::channel();
        let (release_tx, release) = mpsc::channel::<()>();
        let searcher = Searcher::spawn_with(move |request, stop| {
            started_tx.send(request.query.clone()).ok();
            if request.query == "slow" {
                let deadline = Instant::now() + HANG_GUARD;
                while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                    thread::yield_now();
                }
                stopped_tx.send(stop.load(Ordering::Relaxed)).ok();
            } else {
                release.recv_timeout(HANG_GUARD).ok();
            }
            found(&request.query)
        });

        let slow = searcher.submit(request("slow")).expect("thread running");
        assert_eq!(started.recv_timeout(HANG_GUARD).as_deref(), Ok("slow"));
        assert_eq!(searcher.poll(slow), SearchPoll::Pending);

        let fast = searcher.submit(request("fast")).expect("thread running");
        assert_eq!(
            stopped.recv_timeout(HANG_GUARD),
            Ok(true),
            "the running scan is told to stop"
        );
        assert_eq!(started.recv_timeout(HANG_GUARD).as_deref(), Ok("fast"));
        assert_eq!(
            searcher.poll(fast),
            SearchPoll::Pending,
            "the stopped scan's answer is not handed over as the newer one's"
        );
        release_tx.send(()).ok();
        assert!(searcher.wait_found(fast, HANG_GUARD));
        assert_eq!(searcher.poll(slow), SearchPoll::Superseded);
        assert_eq!(searcher.poll(fast), SearchPoll::Ready(found("fast")));
        assert_eq!(
            searcher.poll(fast),
            SearchPoll::Pending,
            "an answer is handed over once"
        );
    }

    #[test]
    fn requests_queued_behind_a_scan_collapse_to_the_newest() {
        let (started_tx, started) = mpsc::channel();
        let (release_tx, release) = mpsc::channel::<()>();
        let searcher = Searcher::spawn_with(move |request, _stop| {
            started_tx.send(request.query.clone()).ok();
            if request.query == "first" {
                release.recv_timeout(HANG_GUARD).ok();
            }
            found(&request.query)
        });

        searcher.submit(request("first")).expect("thread running");
        assert_eq!(started.recv_timeout(HANG_GUARD).as_deref(), Ok("first"));
        let second = searcher.submit(request("second")).expect("thread running");
        let third = searcher.submit(request("third")).expect("thread running");
        release_tx.send(()).ok();

        assert!(searcher.wait_found(third, HANG_GUARD));
        assert_eq!(searcher.poll(second), SearchPoll::Superseded);
        assert_eq!(searcher.poll(third), SearchPoll::Ready(found("third")));
        assert_eq!(
            started.try_recv().ok(),
            Some("third".to_owned()),
            "the scan after the first is for the newest text"
        );
        assert!(
            started.try_recv().is_err(),
            "and \"second\" is never scanned"
        );
    }

    #[test]
    fn the_scan_runs_on_the_search_thread() {
        let (name_tx, name) = mpsc::channel();
        let searcher = Searcher::spawn_with(move |request, _stop| {
            name_tx
                .send(thread::current().name().map(str::to_owned))
                .ok();
            found(&request.query)
        });
        let ticket = searcher.submit(request("x")).expect("thread running");
        assert!(searcher.wait_found(ticket, HANG_GUARD));
        assert_eq!(
            name.recv_timeout(HANG_GUARD),
            Ok(Some("vuo-search".to_owned()))
        );
        assert_ne!(thread::current().name(), Some("vuo-search"));
    }

    #[test]
    fn cancel_only_calls_off_the_search_it_names() {
        let searcher = Searcher::spawn_with(|request, _stop| found(&request.query));
        let first = searcher.submit(request("a")).expect("thread running");
        let second = searcher.submit(request("b")).expect("thread running");
        searcher.cancel(first);
        assert!(searcher.wait_found(second, HANG_GUARD));
        assert_eq!(searcher.poll(second), SearchPoll::Ready(found("b")));
    }

    #[test]
    fn a_called_off_queued_search_is_never_scanned_waits_for_nothing() {
        let (started_tx, started) = mpsc::channel();
        let (finished_tx, finished) = mpsc::channel();
        let (release_tx, release) = mpsc::channel::<()>();
        let searcher = Searcher::spawn_with(move |request, _stop| {
            started_tx.send(request.query.clone()).ok();
            if request.query == "a" {
                release.recv_timeout(HANG_GUARD).ok();
            }
            finished_tx.send(()).ok();
            found(&request.query)
        });
        searcher.submit(request("a")).expect("thread running");
        assert_eq!(started.recv_timeout(HANG_GUARD).as_deref(), Ok("a"));
        let queued = searcher.submit(request("b")).expect("thread running");
        searcher.cancel(queued);
        assert_eq!(searcher.poll(queued), SearchPoll::Superseded);

        release_tx.send(()).ok();
        assert_eq!(finished.recv_timeout(HANG_GUARD), Ok(()));
        assert!(
            started.recv_timeout(Duration::from_millis(300)).is_err(),
            "nothing is scanned after the called-off search"
        );
    }

    #[test]
    fn an_untaken_answer_is_dropped_by_a_newer_search() {
        let (release_tx, release) = mpsc::channel::<()>();
        let searcher = Searcher::spawn_with(move |request, _stop| {
            if request.query == "new" {
                release.recv_timeout(HANG_GUARD).ok();
            }
            found(&request.query)
        });
        let old = searcher.submit(request("old")).expect("thread running");
        assert!(searcher.wait_found(old, HANG_GUARD));

        let new = searcher.submit(request("new")).expect("thread running");
        assert_eq!(
            searcher.poll(new),
            SearchPoll::Pending,
            "the older answer, never taken, is not handed over as the newer one"
        );
        release_tx.send(()).ok();
        assert!(searcher.wait_found(new, HANG_GUARD));
        assert_eq!(searcher.poll(new), SearchPoll::Ready(found("new")));
    }

    #[test]
    fn the_real_scan_reads_the_mirror_read_only_and_stops_when_told() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("m.sqlite");
        let mut db = Database::open(&path).expect("mirror");
        db.with_tx(|tx| {
            store::upsert_feed(
                tx,
                &vuo_core::model::Feed {
                    id: vuo_core::model::FeedId(1),
                    category_id: None,
                    title: "Harbour Gazette".to_owned(),
                    site_url: None,
                    feed_url: None,
                    icon_id: None,
                    checked_at: None,
                    parsing_error_message: String::new(),
                    parsing_error_count: 0,
                    disabled: false,
                    hide_globally: false,
                    crawler: false,
                },
                1,
            )?;
            store::upsert_entry(
                tx,
                &vuo_core::model::Entry {
                    id: vuo_core::model::EntryId(7),
                    feed_id: vuo_core::model::FeedId(1),
                    status: vuo_core::model::EntryStatus::Unread,
                    starred: false,
                    title: "Harbour at dusk".to_owned(),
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
            )
        })
        .expect("seed");
        let asked = SearchRequest {
            database: path,
            query: "harbour".to_owned(),
            filter: store::SearchFilter::default(),
        };

        let found = scan_mirror(&asked, &AtomicBool::new(false));
        assert_eq!(found.matches.len(), 1);
        assert_eq!(found.feeds.len(), 1);
        assert_eq!(
            scan_mirror(
                &SearchRequest {
                    filter: store::SearchFilter {
                        starred: true,
                        feed: Some(vuo_core::model::FeedId(1)),
                        ..store::SearchFilter::default()
                    },
                    ..asked.clone()
                },
                &AtomicBool::new(false),
            ),
            Found::default(),
            "the request's filter reaches the scan: article and feed both out"
        );
        assert_eq!(
            scan_mirror(&asked, &AtomicBool::new(true)),
            Found::default(),
            "a stopped scan hands back nothing"
        );
        assert_eq!(
            scan_mirror(
                &SearchRequest {
                    database: dir.path().join("absent.sqlite"),
                    query: "harbour".to_owned(),
                    filter: store::SearchFilter::default(),
                },
                &AtomicBool::new(false),
            ),
            Found::default(),
            "a mirror that is not there is not created"
        );
        assert!(!dir.path().join("absent.sqlite").exists());
    }
}
