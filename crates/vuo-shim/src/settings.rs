//! Settings screen's backing object.
//!
//! Holds account and few behaviour-changing preferences. §7: *the API key is
//! stored under the app's data directory with restrictive permissions, relying
//! on Sailfish's home encryption. No custom keyring, no `SQLCipher`, unless a
//! concrete threat model justifies it.*
//!
//! Token not in SQLite mirror on purpose: mirror = cache that gets deleted,
//! copied for bug report, inspected by developer; credential would travel with
//! it.

#![allow(non_snake_case)]
#![allow(clippy::useless_transmute)]

use qmetaobject::{qt_base_class, qt_method, qt_property, qt_signal, QObject, QString};

use crate::context::{AppContext, Notice};
use crate::worker::{self, Account, AppPaths, Command};

/// How un-proxied third-party media treated. Integer to QML: this `qmetaobject`
/// has no `qml_register_enum` on Qt 5.6.
pub const MEDIA_STRICT: i32 = 0;
/// Un-proxied media waits behind a tap-to-load placeholder. The default.
pub const MEDIA_ASK: i32 = 1;
/// Un-proxied media loads without asking.
pub const MEDIA_ALLOW: i32 = 2;

/// Background refresh intervals, in minutes. Index 0 is "manual only".
pub const SYNC_INTERVALS_MINUTES: [i64; 5] = [0, 15, 30, 60, 360];

/// New install syncs hourly.
///
/// Not index 0: index 0 = "Manual only" = `i32::default()`, a reader that never
/// refreshes until user finds pulley (behaviour feed reader must not ship
/// with). Hourly: often enough list is worth opening, rare enough to be
/// invisible on phone battery and self-hosted server.
pub const SYNC_INTERVAL_DEFAULT_INDEX: i32 = 3;

/// When opened article marked read. Index 0 = "never".
///
/// "Never" at index 0 on purpose: `i32::default()` is 0, so future wiring
/// mistake degrades to feature doing nothing, not every glanced article marked
/// read and pushed to server. Safe polarity for destructive default.
pub const MARK_READ_NEVER: i32 = 0;
/// Mark read as soon as the article opens.
pub const MARK_READ_IMMEDIATELY: i32 = 1;
/// Seconds for the delayed choices, from index 2 onward.
pub const MARK_READ_DELAYS_SECONDS: [i32; 3] = [5, 15, 30];
/// New install marks read after 5 seconds: absorbs mis-tap and headline glance;
/// read article doesn't linger in unread list.
pub const MARK_READ_DEFAULT_INDEX: i32 = 2;

/// How long read, unfavourited article kept in local mirror, days.
///
/// Index 0 = "keep everything", same reason as [`MARK_READ_NEVER`]:
/// `i32::default()` is 0, so wiring mistake, hand-edited account file, or
/// account predating setting degrades to deleting nothing. Destructive
/// default's safe polarity destroys nothing.
pub const RETENTION_DAYS: [i64; 5] = [0, 30, 90, 180, 365];

/// New install keeps everything.
///
/// Not recommendation (a month suits most), but mirror is reader's; update
/// starting to delete articles because author thought so = surprise, not
/// setting.
pub const RETENTION_DEFAULT_INDEX: i32 = 0;

/// Retention window stored `retention_index` means, seconds.
///
/// `None` for "keep everything" and for unknown index: same conservative
/// direction.
#[must_use]
pub fn retention_seconds_for(index: i32) -> Option<i64> {
    usize::try_from(index)
        .ok()
        .and_then(|i| RETENTION_DAYS.get(i))
        .copied()
        .filter(|days| *days > 0)
        .and_then(|days| days.checked_mul(24 * 60 * 60))
}

/// How long article must be open before counting read.
///
/// `None` never, `Some(0)` immediately, `Some(n)` after n seconds. Index made
/// up by hand-edited account file → `None`: same conservative direction.
#[must_use]
pub fn mark_read_delay_seconds(index: i32) -> Option<i32> {
    match index {
        MARK_READ_NEVER => None,
        MARK_READ_IMMEDIATELY => Some(0),
        other => usize::try_from(other)
            .ok()
            .and_then(|i| i.checked_sub(2))
            .and_then(|i| MARK_READ_DELAYS_SECONDS.get(i))
            .copied(),
    }
}

const FIELD_MISSING: &str = "incomplete|fill in the server address and the API key first";

/// Settings screen's backing object; see module docs.
#[allow(clippy::struct_excessive_bools)]
#[derive(QObject, Default)]
pub struct Settings {
    base: qt_base_class!(trait QObject),

    serverUrl: qt_property!(QString; NOTIFY changed),
    apiKey: qt_property!(QString; NOTIFY changed),
    mediaPolicy: qt_property!(i32; NOTIFY changed),
    syncIntervalIndex: qt_property!(i32; NOTIFY changed),
    markReadDelayIndex: qt_property!(i32; NOTIFY changed),
    retentionIndex: qt_property!(i32; NOTIFY changed),
    wifiOnly: qt_property!(bool; NOTIFY changed),
    notifyNewArticles: qt_property!(bool; NOTIFY changed),
    coverPollMs: qt_property!(i32; READ cover_poll_ms NOTIFY changed),
    useCustomCa: qt_property!(bool; NOTIFY changed),
    pendingActions: qt_property!(i32; READ pendingActionsCount NOTIFY changed),
    configured: qt_property!(bool; READ is_configured NOTIFY changed),

    changed: qt_signal!(),
    connectionTested: qt_signal!(ok: bool, message: QString, oldVersion: QString),

    save: qt_method!(fn(&mut self)),
    savePreferences: qt_method!(fn(&mut self)),
    reload: qt_method!(fn(&mut self)),
    testConnection: qt_method!(fn(&mut self)),
    pollNotice: qt_method!(fn(&mut self) -> bool),

    ctx: Option<std::rc::Rc<AppContext>>,

    local_notice: Option<(bool, String)>,

    awaited_test: u64,
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings").finish_non_exhaustive()
    }
}

impl Settings {
    /// Give object context explicitly, load stored account. Tests only; QML
    /// calls `reload`.
    pub fn attach(&mut self, ctx: std::rc::Rc<AppContext>) {
        self.ctx = Some(ctx);
        self.load();
        self.changed();
    }

    fn load(&mut self) {
        let Some(paths) = AppPaths::resolve() else {
            return;
        };
        self.load_from(&paths);
    }

    /// `Settings::load` against explicit paths.
    ///
    /// Split so screen's read path testable. No-arg version resolves
    /// `$XDG_DATA_HOME`/`$HOME`: test calling it reads developer's real home
    /// (configured Vuo → loaded branch, passes with default flipped).
    pub fn load_from(&mut self, paths: &AppPaths) {
        let account = worker::load_account(&paths.account).unwrap_or_default();
        self.serverUrl = QString::from(account.server_url);
        self.apiKey = QString::from(account.token);
        self.useCustomCa = account.use_custom_ca;
        self.mediaPolicy = account.media_policy;
        self.syncIntervalIndex = account.sync_interval_index;
        self.wifiOnly = account.wifi_only;
        self.markReadDelayIndex = account.mark_read_delay_index;
        self.retentionIndex = account.retention_index;
        self.notifyNewArticles = account.notify_new_articles;
    }

    #[allow(clippy::unused_self)]
    fn is_configured(&self) -> bool {
        AppPaths::resolve()
            .and_then(|paths| worker::load_account(&paths.account).ok())
            .is_some_and(|account| !account.server_url.is_empty() && !account.token.is_empty())
    }

    fn pendingActionsCount(&self) -> i32 {
        self.ctx
            .clone()
            .or_else(crate::context::current)
            .as_ref()
            .and_then(|ctx| ctx.read(|db| vuo_core::db::outbox::len(db.conn()).unwrap_or(0)))
            .map_or(0, |n| i32::try_from(n).unwrap_or(i32::MAX))
    }

    fn reload(&mut self) {
        self.load();
        self.changed();
    }

    fn save(&mut self) {
        let Some(paths) = AppPaths::resolve() else {
            tracing::warn!("no data directory: the account cannot be stored");
            return;
        };
        self.save_to(&paths);
    }

    /// `Settings::save` against explicit paths.
    ///
    /// Copy from QML-visible properties into `Account` lives here: tests drive
    /// real one. Hand-built `Account` round trip tests serde derive, not
    /// settings screen.
    pub fn save_to(&mut self, paths: &AppPaths) {
        self.store(paths);
        self.changed();
    }

    fn savePreferences(&mut self) {
        let Some(paths) = AppPaths::resolve() else {
            tracing::warn!("no data directory: the settings cannot be stored");
            return;
        };
        self.save_preferences_to(&paths);
    }

    /// Store everything but server address and API key, which stay as stored.
    ///
    /// For switches and menus, stored as they change. Address and key wait for
    /// [`save_to`](Self::save_to): half-typed address must not get the key.
    pub fn save_preferences_to(&mut self, paths: &AppPaths) {
        self.store_preferences(paths);
        self.changed();
    }

    fn store_preferences(&mut self, paths: &AppPaths) {
        match worker::load_account(&paths.account) {
            Ok(stored) => {
                let account = Account {
                    server_url: stored.server_url,
                    token: stored.token,
                    ..self.preferences()
                };
                self.write(paths, &account);
            }
            Err(e) => tracing::warn!(error = %e, "no stored account to add the settings to"),
        }
    }

    fn preferences(&self) -> Account {
        Account {
            use_custom_ca: self.useCustomCa,
            media_policy: self.mediaPolicy,
            sync_interval_index: self.syncIntervalIndex,
            wifi_only: self.wifiOnly,
            mark_read_delay_index: self.markReadDelayIndex,
            retention_index: self.retentionIndex,
            notify_new_articles: self.notifyNewArticles,
            ..Account::default()
        }
    }

    fn store(&mut self, paths: &AppPaths) {
        let account = Account {
            server_url: self.serverUrl.to_string().trim().to_owned(),
            token: self.apiKey.to_string().trim().to_owned(),
            ..self.preferences()
        };
        if account.server_url.is_empty() || account.token.is_empty() {
            self.store_preferences(paths);
            self.local_notice = Some((false, FIELD_MISSING.to_owned()));
            return;
        }
        self.write(paths, &account);
    }

    fn write(&mut self, paths: &AppPaths, account: &Account) {
        tracing::info!("saving the account");
        if let Err(e) = worker::save_account(&paths.account, account) {
            tracing::warn!(error = %e, "could not write the account file");
            self.local_notice = Some((false, e.reason()));
            return;
        }
        tracing::info!("the account file is written");

        if let Err(e) = crate::context::refresh(paths) {
            tracing::warn!(error = %e, "the saved account did not yield a usable context");
            self.local_notice = Some((false, e.reason()));
        }

        if let Some(ctx) = self.ctx.clone().or_else(crate::context::current) {
            ctx.set_media_policy(self.mediaPolicy);
            ctx.set_mark_read_delay_index(self.markReadDelayIndex);
            ctx.send(Command::SetSyncInterval {
                minutes: sync_interval_minutes_for(self.syncIntervalIndex),
            });
            ctx.send(Command::SetRetention {
                seconds: retention_seconds_for(self.retentionIndex),
            });
            ctx.send(Command::SetWifiOnly {
                enabled: self.wifiOnly,
            });
        }
        tracing::info!("the settings screen has published the saved account");
    }

    fn testConnection(&mut self) {
        let Some(paths) = AppPaths::resolve() else {
            self.local_notice = Some((
                false,
                "could not work out where to store the account".to_owned(),
            ));
            return;
        };
        self.test_connection_with(&paths);
    }

    /// `Settings::testConnection` against explicit paths.
    ///
    /// Split, same reason as `save_to`: no-arg version resolves
    /// `$XDG_DATA_HOME`/`$HOME`; test would read and write developer's real
    /// account.
    ///
    /// Every branch leaves user something to read (no context, stopped worker,
    /// failed send all answer). "Nothing happened" = one answer Test button
    /// must never give.
    pub fn test_connection_with(&mut self, paths: &AppPaths) {
        self.local_notice = None;
        self.awaited_test = 0;
        tracing::info!("testing the connection");
        self.store(paths);
        self.ask_the_worker();
        self.changed();
        tracing::info!("the settings screen has finished the test");
    }

    fn ask_the_worker(&mut self) {
        if self.local_notice.is_some() {
            return;
        }

        let Some(ctx) = self.ctx.clone().or_else(crate::context::current) else {
            self.local_notice = Some((false, FIELD_MISSING.to_owned()));
            return;
        };

        self.awaited_test = ctx.signal().next_test();
        if ctx.send(Command::TestConnection {
            test: self.awaited_test,
        }) {
            tracing::info!("the test is queued for the worker");
        } else {
            self.local_notice = Some((
                false,
                "the sync worker is not running; restart Vuo".to_owned(),
            ));
        }
    }

    fn pollNotice(&mut self) -> bool {
        if let Some((ok, message)) = self.local_notice.take() {
            self.on_connection_tested(ok, &message, "");
            return true;
        }
        let Some(ctx) = self.ctx.clone().or_else(crate::context::current) else {
            return false;
        };
        let signal = std::sync::Arc::clone(ctx.signal_handle());
        self.poll_notice_from(&signal)
    }

    /// `Settings::pollNotice` against explicit signal: worker → page round trip
    /// testable without QML engine or context. Answer to an earlier test is
    /// dropped: page shows what it asked last.
    pub fn poll_notice_from(&mut self, signal: &crate::context::SyncSignal) -> bool {
        let owned = |notice: &Notice| matches!(notice, Notice::ConnectionTested { .. });
        let Some(Notice::ConnectionTested {
            test,
            ok,
            message,
            old_version,
        }) = signal.take_notice(owned)
        else {
            return false;
        };
        if test != self.awaited_test {
            return false;
        }
        self.on_connection_tested(ok, &message, old_version.as_deref().unwrap_or_default());
        true
    }

    /// Fire the QML-visible signal. Reached through `Settings::pollNotice`.
    /// `old_version` empty unless server too old to take favourites.
    pub fn on_connection_tested(&mut self, ok: bool, message: &str, old_version: &str) {
        self.connectionTested(
            ok,
            QString::from(message.to_owned()),
            QString::from(old_version.to_owned()),
        );
    }

    /// The chosen sync interval in minutes, or `None` for "Manual only".
    #[must_use]
    pub fn sync_interval_minutes(&self) -> Option<i64> {
        sync_interval_minutes_for(self.syncIntervalIndex)
    }

    fn cover_poll_ms(&self) -> i32 {
        cover_poll_ms_for(self.syncIntervalIndex)
    }
}

/// Quarter of sync interval, ms; 0 for "Manual only".
///
/// # What it's for
///
/// Root window's poll = how models learn worker wrote mirror. Fixed 1.5 s poll
/// on minimised app = forty wakeups a minute for hourly event. Stopping
/// outright freezes cover (only thing minimised Vuo still shows): sync
/// finishing while away leaves unread count stale until app opens.
///
/// So poll slows to cadence of only event it could see. Quarter of interval
/// bounds cover staleness at quarter of sync gap, same proportion at every
/// setting:
///
/// | Sync           | Poll         | Wakeups an hour |
/// | -------------- | ------------ | --------------- |
/// | Manual only    | never        | 0               |
/// | Every 15 min   | 3 min 45 s   | 16              |
/// | Every 30 min   | 7 min 30 s   | 8               |
/// | Hourly         | 15 min       | 4               |
/// | Every 6 hours  | 90 min       | 0.67            |
///
/// Against 2,400/hour at 1.5 s, worst of those = 150-fold cut.
///
/// **Manual only polls not at all.** Nothing syncs alone; nothing for tick to
/// find. Refresh from cover's own action not covered and needn't be: root
/// window keeps fast poll for that one sync; see `harbour-vuo.qml`.
#[must_use]
pub fn cover_poll_ms_for(index: i32) -> i32 {
    let Some(minutes) = sync_interval_minutes_for(index) else {
        return 0;
    };
    minutes
        .saturating_mul(60_000)
        .checked_div(4)
        .unwrap_or(0)
        .try_into()
        .unwrap_or(i32::MAX)
}

/// Sync interval stored `sync_interval_index` means, minutes, or `None` for
/// "Manual only". Shared with context, which reads index from account file when
/// building worker, has no `Settings`.
#[must_use]
pub fn sync_interval_minutes_for(index: i32) -> Option<i64> {
    let index = usize::try_from(index).unwrap_or(0);
    match SYNC_INTERVALS_MINUTES.get(index) {
        Some(0) | None => None,
        Some(minutes) => Some(*minutes),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_run_is_set_up_to_work_before_anyone_configures_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);

        let mut s = Settings::default();
        s.load_from(&paths);
        assert_eq!(s.mediaPolicy, MEDIA_ASK, "images: ask each site");
        assert_eq!(
            sync_interval_minutes_for(s.syncIntervalIndex),
            Some(60),
            "sync: hourly"
        );
        assert_eq!(s.markReadDelayIndex, MARK_READ_DEFAULT_INDEX);
        assert!(
            !s.notifyNewArticles,
            "notifications: off until the reader asks for them"
        );

        s.serverUrl = QString::from("http://127.0.0.1:9/");
        s.apiKey = QString::from("k");
        s.save_to(&paths);
        let stored = worker::load_account(&paths.account).expect("the account file");
        assert_eq!(stored.media_policy, MEDIA_ASK);
        assert_eq!(stored.sync_interval_index, SYNC_INTERVAL_DEFAULT_INDEX);
        assert_eq!(stored.mark_read_delay_index, MARK_READ_DEFAULT_INDEX);
        assert!(!stored.notify_new_articles);
    }

    #[test]
    fn a_method_that_emits_is_finished_with_itself() {
        const SOURCE: &str = include_str!("settings.rs");
        const EMIT: &str = "self.changed()";

        for signature in [
            "fn save_to(",
            "fn save_preferences_to(",
            "fn test_connection_with(",
            "fn reload(",
        ] {
            let body = method_body(SOURCE, signature);
            let (_, after) = body
                .rsplit_once(EMIT)
                .unwrap_or_else(|| panic!("{signature} no longer emits `changed`"));
            assert!(
                !after.contains("self."),
                "{signature} goes on using `self` after emitting:{after}"
            );
        }

        for signature in [
            "fn store(",
            "fn store_preferences(",
            "fn write(",
            "fn ask_the_worker(",
        ] {
            let body = method_body(SOURCE, signature);
            assert!(
                !body.contains(EMIT),
                "{signature} exists so that the emit can be someone else's last act"
            );
        }
    }

    fn method_body<'a>(source: &'a str, signature: &str) -> &'a str {
        let (_, rest) = source
            .split_once(signature)
            .unwrap_or_else(|| panic!("{signature} is gone; the rule it carries is not"));
        let (body, _) = rest
            .split_once("\n    }\n")
            .unwrap_or_else(|| panic!("{signature} has no closing brace at method indent"));
        body
    }

    fn temp_paths(dir: &tempfile::TempDir) -> AppPaths {
        let base = dir.path().join("harbour-vuo");
        std::fs::create_dir_all(&base).expect("mkdir");
        AppPaths::under(base)
    }

    #[test]
    fn every_setting_survives_a_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);

        let mut written = Settings {
            serverUrl: QString::from("https://h.example/"),
            apiKey: QString::from("t"),
            useCustomCa: true,
            mediaPolicy: MEDIA_ALLOW,
            syncIntervalIndex: 3,
            wifiOnly: true,
            notifyNewArticles: true,
            ..Settings::default()
        };
        written.save_to(&paths);

        let mut read = Settings::default();
        read.load_from(&paths);

        assert_eq!(read.serverUrl.to_string(), "https://h.example/");
        assert_eq!(read.apiKey.to_string(), "t");
        assert_eq!(read.mediaPolicy, MEDIA_ALLOW);
        assert_eq!(read.syncIntervalIndex, 3);
        assert!(read.wifiOnly);
        assert!(read.useCustomCa);
        assert!(read.notifyNewArticles);
    }

    #[test]
    fn a_blank_field_is_named_instead_of_testing_the_stored_account() {
        for (server, key) in [("http://127.0.0.1:9/", " "), ("", "k2")] {
            let dir = tempfile::tempdir().expect("tempdir");
            let paths = temp_paths(&dir);
            let mut s = Settings {
                serverUrl: QString::from("http://127.0.0.1:9/"),
                apiKey: QString::from("k"),
                ..Settings::default()
            };
            s.save_to(&paths);

            s.serverUrl = QString::from(server);
            s.apiKey = QString::from(key);
            s.test_connection_with(&paths);
            let (ok, message) = s.local_notice.clone().expect("a field is missing");
            assert!(!ok);
            assert!(message.contains("fill in"), "{message}");
        }
    }

    #[test]
    fn a_blank_field_does_not_cost_the_other_changes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        let mut s = Settings {
            serverUrl: QString::from("http://127.0.0.1:9/"),
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.save_to(&paths);

        s.serverUrl = QString::from("http://127.0.0.2:9/");
        s.apiKey = QString::default();
        s.notifyNewArticles = true;
        s.save_to(&paths);

        let stored = worker::load_account(&paths.account).expect("the account file");
        assert!(stored.notify_new_articles);
        assert_eq!(stored.token, "k", "a blank field never erases the key");
        assert_eq!(
            stored.server_url, "http://127.0.0.1:9/",
            "nor does the stored key go to an address typed without one"
        );
    }

    #[test]
    fn a_changed_preference_never_stores_a_half_typed_address() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        let mut s = Settings {
            serverUrl: QString::from("http://127.0.0.1:9/"),
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.save_to(&paths);
        let before = crate::context::current().expect("a context");

        s.serverUrl = QString::from("http://127.0.0.2");
        s.apiKey = QString::from("k2");
        s.mediaPolicy = MEDIA_ALLOW;
        s.syncIntervalIndex = 2;
        s.markReadDelayIndex = MARK_READ_IMMEDIATELY;
        s.retentionIndex = 1;
        s.wifiOnly = true;
        s.notifyNewArticles = true;
        s.useCustomCa = true;
        s.save_preferences_to(&paths);

        let stored = worker::load_account(&paths.account).expect("the account file");
        assert_eq!(stored.server_url, "http://127.0.0.1:9/");
        assert_eq!(stored.token, "k");
        assert_eq!(stored.media_policy, MEDIA_ALLOW);
        assert_eq!(stored.sync_interval_index, 2);
        assert_eq!(stored.mark_read_delay_index, MARK_READ_IMMEDIATELY);
        assert_eq!(stored.retention_index, 1);
        assert!(stored.wifi_only);
        assert!(stored.notify_new_articles);
        assert!(stored.use_custom_ca);

        let now = crate::context::current().expect("a context");
        assert_eq!(now.instance(), before.instance());
        assert_eq!(now.media_policy(), MEDIA_ALLOW, "in force at once");
    }

    #[test]
    fn an_account_file_from_an_older_build_still_loads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("account.json");
        std::fs::write(&path, r#"{"server_url":"https://h.example/","token":"t"}"#).expect("write");
        let read = worker::load_account(&path).expect("an older account file must still load");
        assert_eq!(read.media_policy, MEDIA_ASK, "and get the safe default");
        assert!(!read.wifi_only);
        assert!(
            !read.notify_new_articles,
            "an upgrade does not start raising notifications by itself"
        );
    }

    #[test]
    fn the_default_media_policy_is_ask_not_strict() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        assert!(!paths.account.exists(), "this must be a first run");

        let mut s = Settings::default();
        s.load_from(&paths);
        assert_eq!(s.mediaPolicy, MEDIA_ASK);
    }

    #[test]
    fn a_worker_result_reaches_the_settings_page() {
        let signal = std::sync::Arc::new(crate::context::SyncSignal::default());

        let mut s = Settings {
            awaited_test: 1,
            ..Settings::default()
        };
        assert!(
            !s.poll_notice_from(&signal),
            "nothing pending: the page must not be told anything"
        );

        let writer = std::sync::Arc::clone(&signal);
        std::thread::spawn(move || {
            writer.post(Notice::ConnectionTested {
                test: 1,
                ok: true,
                message: "alice".to_owned(),
                old_version: None,
            });
        })
        .join()
        .expect("worker thread");

        assert!(
            s.poll_notice_from(&signal),
            "the worker's answer must reach the page"
        );
        assert!(
            !s.poll_notice_from(&signal),
            "and it is one-shot: a drained notice must not repeat forever"
        );

        signal.post(Notice::Unsubscribed {
            ok: false,
            message: "no".to_owned(),
        });
        assert!(!s.poll_notice_from(&signal));
        assert!(
            signal.take_notice(|_| true).is_some(),
            "a notice this page does not handle must stay for the one that does"
        );
    }

    #[test]
    fn a_connection_test_never_shows_the_answer_for_the_previous_address() {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::sync::mpsc;

        const HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(20);

        fn held_server(user: &str) -> (QString, mpsc::Receiver<()>, mpsc::Sender<()>) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://{}/", listener.local_addr().expect("address"));
            let body = format!(r#"{{"id":1,"username":"{user}"}}"#);
            let (reached, on_reached) = mpsc::channel();
            let (release, on_release) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(listener.accept().expect("accept").0);
                let mut line = String::new();
                while reader.read_line(&mut line).expect("line") > 2 {
                    line.clear();
                }
                reached.send(()).expect("reached");
                on_release.recv().ok();
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .expect("answer");
            });
            (QString::from(url), on_reached, release)
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        let (old, old_reached, release_old) = held_server("old");
        let (new, new_reached, release_new) = held_server("new");
        let mut s = Settings {
            serverUrl: old,
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.test_connection_with(&paths);
        old_reached
            .recv_timeout(HANG_GUARD)
            .expect("the first test is under way");

        s.serverUrl = new;
        s.test_connection_with(&paths);
        release_old.send(()).expect("the old server answers");
        new_reached
            .recv_timeout(HANG_GUARD)
            .expect("the second test is under way");
        assert!(
            !s.pollNotice(),
            "the page shows the previous address's answer"
        );

        release_new.send(()).expect("the new server answers");
        let asked = std::time::Instant::now();
        while !s.pollNotice() {
            assert!(asked.elapsed() < HANG_GUARD, "the second test never ends");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_test_that_stops_at_a_blank_field_forgets_the_one_before_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        let mut s = Settings {
            awaited_test: 1,
            ..Settings::default()
        };
        s.test_connection_with(&paths);
        assert!(s.pollNotice(), "the page is told about the blank field");

        let signal = crate::context::SyncSignal::default();
        signal.post(Notice::ConnectionTested {
            test: 1,
            ok: true,
            message: "alice".to_owned(),
            old_version: None,
        });
        assert!(!s.poll_notice_from(&signal), "an answer nobody waits for");
    }

    #[test]
    fn configuring_an_account_makes_the_app_work_without_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        assert!(
            crate::context::current().is_none(),
            "a first run starts with no context; that is the whole premise"
        );

        let mut s = Settings {
            serverUrl: QString::from("http://127.0.0.1:9/"),
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.test_connection_with(&paths);

        let ctx = crate::context::current()
            .expect("configuring an account must make the app usable without a restart");
        assert_eq!(ctx.instance().as_str(), "http://127.0.0.1:9/");
        assert!(
            ctx.send(Command::TestConnection { test: 1 }),
            "and there must be a worker listening for the command"
        );
        assert!(
            s.local_notice.is_none(),
            "the request went through, so the page has nothing of its own to report: {:?}",
            s.local_notice
        );
    }

    #[test]
    fn changing_the_server_replaces_the_worker_that_answers_for_it() {
        use std::rc::Rc;

        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);

        let mut s = Settings {
            serverUrl: QString::from("http://127.0.0.1:9/"),
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.save_to(&paths);
        let first = crate::context::current().expect("a context");

        s.wifiOnly = true;
        s.save_to(&paths);
        let after_unrelated_save = crate::context::current().expect("a context");
        assert!(
            Rc::ptr_eq(&first, &after_unrelated_save),
            "an unrelated setting must not restart the worker"
        );

        s.serverUrl = QString::from("http://127.0.0.2:9/");
        s.save_to(&paths);
        let after_new_server = crate::context::current().expect("a context");
        assert!(
            !Rc::ptr_eq(&first, &after_new_server),
            "a changed server must not keep answering through the old worker"
        );
        assert_eq!(after_new_server.instance().as_str(), "http://127.0.0.2:9/");

        s.apiKey = QString::from("k2");
        s.save_to(&paths);
        let after_new_key = crate::context::current().expect("a context");
        assert!(
            !Rc::ptr_eq(&after_new_server, &after_new_key),
            "a changed API key must not keep answering through the old worker"
        );
    }

    #[test]
    fn a_connection_test_that_reaches_no_worker_still_answers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);

        let mut s = Settings::default();
        s.test_connection_with(&paths);
        assert!(
            s.local_notice.is_some(),
            "an empty form must be told what is missing, not ignored"
        );
        assert!(s.pollNotice(), "and the page's poll must deliver it");
        assert!(
            !s.pollNotice(),
            "one-shot: a drained result must not repeat forever"
        );

        let mut s = Settings {
            serverUrl: QString::from("ftp://10.77.0.1/"),
            apiKey: QString::from("k"),
            ..Settings::default()
        };
        s.test_connection_with(&paths);
        let (ok, message) = s.local_notice.clone().expect("a reason");
        assert!(!ok);
        assert!(message.starts_with("address|"), "{message}");
    }

    #[test]
    fn an_address_without_a_scheme_is_reached_over_https() {
        for (typed, meant) in [
            ("vuo-test.invalid", "https://vuo-test.invalid/"),
            ("vuo-test.invalid:8080", "https://vuo-test.invalid:8080/"),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let mut s = Settings {
                serverUrl: QString::from(typed),
                apiKey: QString::from("k"),
                ..Settings::default()
            };
            s.save_to(&temp_paths(&dir));
            let ctx = crate::context::current()
                .unwrap_or_else(|| panic!("{typed}: accepted, yet the app has no context"));
            assert_eq!(ctx.instance().as_str(), meant, "{typed}");
        }
    }

    #[test]
    fn the_page_shows_the_stored_account_rather_than_rust_defaults() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);

        let mut written = Settings {
            serverUrl: QString::from("http://127.0.0.1:9/"),
            apiKey: QString::from("secretkey"),
            mediaPolicy: MEDIA_ALLOW,
            syncIntervalIndex: 3,
            wifiOnly: true,
            ..Settings::default()
        };
        written.save_to(&paths);

        let mut reopened = Settings::default();
        assert_eq!(
            reopened.serverUrl.to_string(),
            "",
            "a QML-constructed page starts empty; that is the premise"
        );
        reopened.load_from(&paths);

        assert_eq!(reopened.serverUrl.to_string(), "http://127.0.0.1:9/");
        assert_eq!(reopened.apiKey.to_string(), "secretkey");
        assert_eq!(reopened.mediaPolicy, MEDIA_ALLOW);
        assert_eq!(reopened.syncIntervalIndex, 3);
        assert!(reopened.wifiOnly);
        assert!(
            !reopened.useCustomCa,
            "and nothing turns the CA switch on by itself"
        );
    }

    #[test]
    fn a_ca_file_that_is_no_certificate_fails_the_connection_test() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = temp_paths(&dir);
        std::fs::write(&paths.ca_certificate, [0x30u8, 0x82, 0x03, 0x01]).expect("write");
        let mut s = Settings {
            serverUrl: QString::from("https://vuo-test.invalid/"),
            apiKey: QString::from("k"),
            useCustomCa: true,
            ..Settings::default()
        };
        s.test_connection_with(&paths);
        assert!(s.local_notice.is_none(), "{:?}", s.local_notice);

        let ctx = crate::context::current().expect("a context");
        let hang_guard = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let answer = loop {
            if let Some(notice) = ctx.signal().take_notice(|_| true) {
                break notice;
            }
            assert!(
                std::time::Instant::now() < hang_guard,
                "the connection test never answered"
            );
            std::thread::yield_now();
        };
        assert!(
            matches!(&answer, Notice::ConnectionTested { ok: false, message, .. }
                if message.contains("certificate")),
            "{answer:?}"
        );
    }

    #[test]
    fn every_mark_read_choice_maps_to_a_delay_and_nonsense_never_marks() {
        assert_eq!(mark_read_delay_seconds(MARK_READ_NEVER), None);
        assert_eq!(mark_read_delay_seconds(MARK_READ_IMMEDIATELY), Some(0));
        assert_eq!(mark_read_delay_seconds(2), Some(5));
        assert_eq!(mark_read_delay_seconds(3), Some(15));
        assert_eq!(mark_read_delay_seconds(4), Some(30));

        for index in [-1, 5, 99, i32::MAX, i32::MIN] {
            assert_eq!(mark_read_delay_seconds(index), None, "index {index}");
        }

        assert_eq!(mark_read_delay_seconds(MARK_READ_DEFAULT_INDEX), Some(5));
    }

    #[test]
    fn an_unknown_retention_index_keeps_everything() {
        assert_eq!(retention_seconds_for(RETENTION_DEFAULT_INDEX), None);
        assert_eq!(retention_seconds_for(0), None, "keep everything");
        assert_eq!(retention_seconds_for(1), Some(30 * 24 * 60 * 60));
        assert_eq!(retention_seconds_for(4), Some(365 * 24 * 60 * 60));
        assert_eq!(retention_seconds_for(99), None, "past the end of the list");
        assert_eq!(
            retention_seconds_for(-1),
            None,
            "and before the start of it"
        );
    }

    #[test]
    fn manual_only_means_no_timer() {
        let mut s = Settings {
            syncIntervalIndex: 0,
            ..Settings::default()
        };
        assert_eq!(s.sync_interval_minutes(), None);
        s.syncIntervalIndex = 3;
        assert_eq!(s.sync_interval_minutes(), Some(60));
    }

    #[test]
    fn an_out_of_range_interval_index_does_not_panic() {
        let mut s = Settings::default();
        for index in [-1, 99, i32::MAX, i32::MIN] {
            s.syncIntervalIndex = index;
            assert_eq!(s.sync_interval_minutes(), None, "index {index}");
        }
    }

    #[test]
    fn every_sync_interval_choice_means_the_same_minutes_to_the_worker() {
        for (index, expected) in [
            (0, None),
            (1, Some(15)),
            (2, Some(30)),
            (3, Some(60)),
            (4, Some(360)),
        ] {
            let s = Settings {
                syncIntervalIndex: index,
                ..Settings::default()
            };
            assert_eq!(s.sync_interval_minutes(), expected, "index {index}");
            assert_eq!(
                sync_interval_minutes_for(index),
                expected,
                "the context must read index {index} the same way"
            );
        }
    }

    #[test]
    fn the_idle_poll_is_a_quarter_of_the_sync_interval() {
        const QUARTER_OF_A_MINUTE_MS: i32 = 15_000;

        assert_eq!(
            cover_poll_ms_for(0),
            0,
            "Manual only syncs never, so a poll would find nothing"
        );
        assert_eq!(cover_poll_ms_for(1), 15 * QUARTER_OF_A_MINUTE_MS);
        assert_eq!(cover_poll_ms_for(2), 30 * QUARTER_OF_A_MINUTE_MS);
        assert_eq!(cover_poll_ms_for(3), 60 * QUARTER_OF_A_MINUTE_MS);
        assert_eq!(cover_poll_ms_for(4), 360 * QUARTER_OF_A_MINUTE_MS);
    }

    #[test]
    fn no_sync_choice_produces_a_spinning_timer() {
        for index in 0..i32::try_from(SYNC_INTERVALS_MINUTES.len()).unwrap_or(0) {
            let ms = cover_poll_ms_for(index);
            if sync_interval_minutes_for(index).is_none() {
                assert_eq!(ms, 0, "index {index} is Manual only");
                continue;
            }
            assert!(
                ms >= 60_000,
                "index {index} polls every {ms} ms, which is not an idle cadence"
            );
        }
    }

    #[test]
    fn printing_the_settings_for_debugging_leaves_the_key_out() {
        let s = Settings {
            apiKey: QString::from("SECRET"),
            ..Settings::default()
        };
        let printed = format!("{s:?}");
        assert!(printed.starts_with("Settings"), "{printed}");
        assert!(!printed.contains("SECRET"), "{printed}");
    }

    #[test]
    fn an_impossible_stored_index_does_not_poll() {
        assert_eq!(cover_poll_ms_for(-1), 0);
        assert_eq!(cover_poll_ms_for(99), 0);
        assert_eq!(cover_poll_ms_for(i32::MAX), 0);
    }
}
