# Vuo

*Miniflux client for Sailfish OS, for Jolla's Harbour store.*

Section numbers stay: code cites them (`§9.3`).

## §3 Non-goals

Vuo = Silica UI over a server that already reads feeds. Adding, editing, removing a subscription is in scope. Not in scope:

- **Fetching or parsing feeds**, standalone mode without server. Most important boundary: feed parser needed → server is being misused.
- **Second HTML sanitiser.** Transform to blocks is an allowlist by shape (§9.2), not a filter.
- **Other sync protocols**: Fever, Google Reader, TT-RSS, Nextcloud News.
- **Client-side readability**: server's `fetch-content` does it.
- **Rewrite and scraper rules, blocklists, integrations, users**: Miniflux web UI.
- **Podcast player**: attached files go to system's player.
- **Push**: Miniflux has none; background refresh is a periodic pull.
- **Other platforms**, old Sailfish releases, hosting advice.

## §5 Architecture

```
Silica QML
        |  models, signals
vuo-shim (qmetaobject-rs): list models, facade, worker thread
        |  plain Rust API, no Qt types
vuo-core (no Qt, no Sailfish): api, db, sync, content
        |  HTTPS
Miniflux
```

- Bug that only a phone can reproduce → layering is wrong.
- SQLite mirror = UI's single source of truth. UI never waits on network: tap writes SQLite and returns, models re-read it.
- Local changes go through outbox: desired state per `(entry_id, field)`, not a log of operations ([`MINIFLUX.md`](MINIFLUX.md) "Writes"). Replay idempotent, survives being killed.
- Foreign bytes narrow at each step: transport (bounded, redirects policed) → wire (permissive serde) → convert (checks per item) → model (strict) → content (allowlisted blocks) → QML (explicit `textFormat`).
- Article HTML → block list in Rust, not one rich-text blob, not WebView.

Threads:

- Qt objects on Qt thread only. Network and sync on worker thread with own Tokio runtime, results back via `queued_callback`. Not `qmetaobject::execute_async`: `reqwest` needs a Tokio reactor, panics at first socket without one.
- Search has own thread and read-only connection: scan reads every article body. No full-text index: search is rare, index costs every sync.
- Local changes run inline on Qt thread: short transaction, UI updates in same frame.
- No transaction held across `await`: blocks UI's readers as long as phone's signal takes.
- **Every thread starts in `main`, before UI** (`start_worker`). Thread created later from Qt thread, with Wayland and GPU stack loaded, kills process on phone.

Background sync: in-process, on worker thread, at user's interval, while app is open or on its cover. Next sync counts from stamp of last one, worked out again on coming to front, because worker's clock stands still while phone sleeps. Due without network (or Wi-Fi, if asked) → stays due, retried with growing gaps. Unproven: worker's timer over hours of a minimised app.

## §7 Platform

- Sailfish OS 5.2+, aarch64 (armv7hl never tried). Qt 5.6: no `required` properties, no Quick Controls 2. Host tests run on Qt 5.15.
- Harbour: one process, no background service, sandbox in desktop entry. App data only in `~/.local/share/harbour-vuo/harbour-vuo/`. API key there, mode 0600; no keyring, no SQLCipher.
- `unsafe`: forbidden in `vuo-core`; in `vuo-shim` macro output, `malloc_trim`, `QTranslator`; in `harbour-vuo` entry point.

### Device build

- Submission RPM = SDK's compiler and sysroot, host's cargo: `scripts/build-in-container.sh`, same script in `rpm.yml`. Jolla's compiler is a must: Ubuntu's pulls glibc symbols phone may lack.
- SDK's own cargo is 1.75, can't parse edition2024 crates in lockfile; graph needs 1.88. So `mb2`, OBS, Chum builds from `rpm/harbour-vuo.spec` stop at cargo. Rolling back was measured: works, but needs `url` 2.5.2, whose `idna` has RUSTSEC-2024-0421 (domain confusion, breaks §9.1). Don't.
- In sb2: cargo `-j1` (else deadlock), build scripts link with `host-gcc`, `QT_INCLUDE_PATH` and `QT_LIBRARY_PATH` set instead of qmake.
- Spec names `--bin harbour-vuo`: workspace `default-members` are Qt-free, plain build makes nothing installable.
- `Requires: glibc` in `rpm/harbour-vuo-cross.spec` by hand: `AutoReqProv: no`, since Ubuntu's rpm writes sonames phone's rpmdb doesn't know. Without it app installs on old Sailfish and can't start.
- Vuo on target's real Qt 5.6 and Silica, no phone: `crates/vuo-shim/examples/qml-probe.rs`, cross-built, under `qemu-aarch64-static -L <sysroot>` with `QT_LOGGING_TO_CONSOLE=1` (else output goes to journald). `net-probe` = "Test connection" request alone.

### Harbour rules

- `scripts/check-harbour.sh` holds rules transcribed from Jolla's `rpmvalidation.sh`; `rpm.yml` runs the real one at a pinned commit. Before submission: compare with upstream. Bumping pin: read diff first, script runs in CI.
- Harbour refuses `libQt5Widgets`. `qmetaobject` uses `QApplication`, so `third_party/qmetaobject` = upstream plus `third_party/qmetaobject.patch` (`QGuiApplication`). `qttypes` links Qt5Widgets regardless; `--as-needed` in `crates/harbour-vuo/build.rs` drops it, only because patch removed last use. `make vendor-check` proves upstream plus patch.
- Booster `dlsym()`s `main`: must be in `.dynsym` (`crates/harbour-vuo/main.dynlist`).

### Generated art

- Cover and onboarding texture is shipped, never drawn on phone: painting took 14 s there. Grayscale coverage masks (8-bit, one channel; RGBA tints whole surface), tinted by `TextArt.qml`.
- Cover count is negative space in pattern, so one mask per count: 1 to 99, `99+`, `none`, each with `-edge.png` outline.
- `make textart` repaints; one count for a look: `scripts/render-textart.sh cover:42`. Needs `SailSansPro-Light.ttf` from a phone in `.fonts/` (not redistributable, never commit); Source Sans 3 Light under that name is near identical. Host's default sans paints twice the ink. Repaint whole set or none.

## §8 Tests

- `make check` = what CI runs: clean checkout, no phone, server, network. Rest = opt-in gate.
- Outbox and migrations hold what only the phone has. Every shipped schema version needs a database made by its release in `crates/vuo-core/tests/fixtures/schema/` (`scripts/make-schema-fixture.py`).
- HTML transform: snapshots say what it does, separate asserts say what it must never do. `cargo insta accept` without reading diff blesses regressions.
- `live_miniflux.rs` tests assumptions about Miniflux, not Vuo: contract is someone else's software.
- Sonar = second opinion, not gate. Its rule and repo habit disagree → Sonar wins (`scripts/fuzz-seed.sh` is `sh`, so no `[[`).
- Silent death on phone: run `sailjail /usr/bin/harbour-vuo; echo $?` in terminal. 139 = SIGSEGV, 134 = abort, 137 = OOM. Binary stripped, no core: last log line bounds fault. So start-up and account path log at `info` by default; keep it.

## §9 Foreign input

Server is user's own; what it relays (articles, titles, names, URLs, icons) comes from strangers. Server's sanitising = convenience, never boundary. No input may run code, leak token, leak user's IP to third parties, corrupt database, crash app.

### §9.1 Transport

- TLS checks always on, no toggle. Private CA: per host, user-supplied.
- Token goes to configured origin only. Redirects: capped, no other origin, no downgrade to `http`.
- Body size capped while reading. Connect, read, total timeouts on every request.
- Token never in logs, errors, URLs.

### §9.2 Parsing

- Any JSON field may be absent, wrong type, absurd. One bad item → drop item, not sync.
- Ids may be negative, unordered, reused.
- Cap input length before parsing; cap depth and blocks. No recursion over markup.
- Allowlist, never blocklist: unknown elements and attributes dropped or flattened. Only `http`, `https` URLs, checked after parsing.

### §9.3 Rendering

- `textFormat` set on every text; foreign strings `Text.PlainText`, never put into rich text.
- No QML built from strings.
- Images through server's proxy; direct fetch only with user's consent, per origin.
- Images checked by magic bytes and decoded size, not claimed type. SVG icons refused.

### §9.4 Storage

- SQL parameterised. Never `format!`, integers included.
- No file path from server data.
- Migrations keep outbox: mirror can be fetched again, user's actions can't.

### §9.5 Process

- No `unwrap`, `expect`, panicking index on foreign data: unwinding into Qt's C++ = undefined behaviour.
- Malformed response = handled error.

## Words on screen

English is source for 39 translations; what a translator can misread, some did.

- One finished sentence, subject and verb. No fragment as coda, idiom, figure.
- Literal verbs: "downloads", not "scrapes"; "contains", not "carries".
- "Article", never Miniflux's "entry". Sentence case, `…`.
- Miniflux setting → Miniflux's own label, in each language as its web UI shows it.
- Same English, two meanings → two ids.
- Subtitle only for what label can't say: consequence, or thing to do.
- Error a reader can meet → code in `Error::reason`, words in `qml/components/FailureText.qml`. `Display` text = logs only.
