# AGENTS.md

How to work on Vuo. What it is: `README.md`. Read `doc/PROJECT.md` (non-goals, architecture, platform, foreign input) before first change. User's words in chat beat this file.

## Ground rules

- Don't know how to proceed → say "I don't know", stop, ask. Mark guesses as guesses. Unknown beats confident wrong.
- Bugs: find root cause, state it. Symptom fix ≠ fix.
- Measure twice, cut once. YAGNI: fight scope creep; meet user's intent minimally, realistically. Good return on cost; no gold-plating, no unasked refactors.
- Rule here fights task → say so loudly, get user's sign-off before breaking it.
- Options → lay them out, recommend one with reasons. Implement nothing until user clearly picks.
- Vuo = UI for Miniflux. Fetching, parsing, full-text extraction, scheduling stay on server. Non-goals: `doc/PROJECT.md` §3.
- SQLite mirror = UI's single source of truth; UI never waits on network. Mutations go through outbox, replay idempotent. Change that breaks either → stop, ask.

## Done means

In this order; later step only once earlier ones hold:

1. Change implemented.
2. Tests added for it (regression test per bug).
3. Tests proven to bite: each fails with change reverted or mutated. Report how (e.g. "22/22 mutations caught"); name what headless tests can't prove.
4. `make check` green locally.
5. PR CI green (`ci.yml`). Sonar (`sonar.yml`) = report, not gate: still read it, fix new issues and new-code coverage gaps or say why not.
6. Device: dispatch `.github/workflows/rpm.yml` on PR branch; run RPM on test phone ("Device tests"); give user artifact link and evidence.
7. With RPM: outline briefly what merging this PR risks and how you mitigated it.

PR opens as draft on first push. Mark ready for review only once steps 1–7 hold and their evidence is posted (visual: project thread; text: PR body).

No phone run when change can't show on phone: docs, comments, CI, build scripts (RPM contents unchanged), tests only. Steps 6–7 skipped; PR says why.

Feature reachable from several places (feed list, article list, article page, search, cover) → all of them.

User tests RPM on phone; that test judges feel, lag, transitions. Say exactly what to check on device.

## Device tests

- QML tests (`crates/vuo-shim/tests`, stubbed Silica) run on host; OS file lookups (Silica QML, theme icons, sailjail profiles): SDK container or Jolla repo RPMs, never phone.
- Test phone: on the local SFOS test host via the harness's `local/run.sh` (`muhnschein-sfos-harness`, see its `local/README.md`), shared with other apps' agents. Its `AGENTS.md` rules every phone run (running tests, phone lock, no blind taps, costly ops); Vuo specifics: its `apps/vuo.md`. Test accounts only. Never run fork or others' PR code there: any run can root phone.
- Caller and step names start with `vuo-` (e.g. `SFOS_CALLER=vuo-pr50`, step `vuo-pr50-01`); `local/run.sh` refuses others.
- Build in: `install_artifact muhnschein/vuo RUN_ID harbour-vuo` (rpm.yml run on PR branch).
- Server: `miniflux_up` (real Miniflux on the test host, seeded feeds, fresh copy each run), then `vuo_login`; sign-in under test goes through UI instead. Seed and screen map: harness `apps/vuo.md`.
- Every run starts from named state, recorded in `state.txt` with RPM name and sha256: `clean` (`wipe harbour-vuo`, then install), `fixture:NAME`, `upgrade:FROM` (release plus fixture, then build over it; required when change touches stored data, schema, settings).
- Footprint (`fs_mark`, `footprint harbour-vuo`): file outside app dirs → add to reset or fail run.
- Before/after: same start state, same steps, one `local/run.sh` run (both builds, one `launch` each).
- Build already passed same steps → cite that run, no rerun.
- Run stopped on own script mistake → fix from its shots, rerun only failed steps.
- Motion or timing change: launch with `FRAMELOG`, report `frames`. Never measure frames while recording.
- Privacy: user stays muhnschein, nothing more. Harness output leaves test host only scrubbed, through its `local/publish.sh` (its AGENTS.md "Privacy"). Evidence only from those files (crops, GIFs, charts made from them OK); never type identifiers in: server URLs, user names, tokens included. No passwords, login links, QR codes.
- Harness proves function and frame timing. Feel, lag, transitions stay user's call on device.

## Local checks

- `make check` = exactly what CI runs: no phone, no server, no network. Needs Qt (qmake, qmllint); without it fails. `SKIP_QT=1` only when Qt truly unavailable; then shim tests, QML load test, shim clippy didn't run. Say so.
- Opt-in gates, not in `check`: `make vendor-check` (crates.io, CI runs it), `make msrv`, `make live-test` (real Miniflux, `VUO_LIVE_BASE_URL`, `VUO_LIVE_TOKEN`), `make fuzz-quick`, `make rpm` (SDK). Say which ran, which skipped.
- Iterating: run touched tests only. Full `make check` before every push.
- Local failure → rerun on untouched `main` before calling it environment.
- `make check` gates catch device-only breakage (Rust floor, `Cargo.lock` v3, Qt 5.6 QML, packaging, Harbour rules, cargo-deny); reasons in `doc/PROJECT.md` §7. Gate red → fix code, never loosen gate.
- Lint rules: `[workspace.lints]` in `Cargo.toml` and `clippy.toml`, one standard shared with sibling apps, plus Vuo's own `rust_2018_idioms`, `unreachable_pub`, `integer_division`. Every crate: `[lints] workspace = true`, no own list; fuzz crate = own workspace, `make fuzz-check` hands it the same list (`tools/lint_flags.py`). `-D warnings` stays on command line: in `Cargo.toml` it breaks fuzz and mutation builds.
- Lint fires → fix code. `allow` only on the one function or file that needs it, never crate or workspace; only exception: `wildcard_imports`, `useless_transmute`, `type_complexity`, `needless_pass_by_value` where `qmetaobject` macros trip them (`vuo-shim`). `non_snake_case`: only shim files whose names QML reads. Test files may allow `missing_docs`, `unwrap_used`, `expect_used`, `panic`, `panic_in_result_fn`, `indexing_slicing`, `arithmetic_side_effects`, `print_stdout`, `print_stderr`; all else holds in tests too, except one helper or function that can't do without (`dead_code` in `tests/common/mod.rs`; `exit` in a test's child process). Code behind a feature is linted too (`make clippy`: live tests, device `main.rs` against `lint-sysroot/`).
- `unsafe_code` allowed only on code that calls C, C++ or system; each `unsafe` has one-line `// SAFETY:` above saying why sound.
- Call that caused a bug → add to `disallowed-methods` in `clippy.toml`.
- Foreign input (server JSON, article HTML, images, URLs): rules in `doc/PROJECT.md` §9. New parser path → test plus fuzz target or seed.
- Miniflux behaviour Vuo relies on: `doc/MINIFLUX.md`. New endpoint or semantics → write it there.
- New dependency must earn its keep: well maintained, widely used, more than someone's pet project, builds at `Cargo.toml` `rust-version`, passes `deny.toml`. Say why in PR.
- Committed generated files (`translations/*.qm`, `qml/art/`, `store/cover.png`, icons): regenerate with their tool (`make translations`, `make textart`, `scripts/render-store-cover.sh`, `make icons`; art: `doc/PROJECT.md` "Generated art"), never hand-edit.

## New tests

Every added or changed test, before push:

- Honest: fails when behaviour its name claims breaks ("Done means" step 3 proves it). No assert that cannot fail: tautology, check of own setup, assert in branch or loop that may not run, discarded result, timeout read as answer.
- Waits on signal or condition only: one the step under test alone makes, and makes once. No sleep, wall-clock assert (flake on loaded runners). Timeout = hang guard: seconds for work of milliseconds. Fixed wait only for "nothing happens"; test name says so.
- Parallel-safe: passes alone and among others (`cargo test` runs them in parallel). Own tempdir; no fixed port or path, shared HOME/XDG, env or cwd change, global state across tests.
- Runner stalls any thread for hundreds of ms: test still passes. Async or timing-sensitive → run it repeatedly on loaded host, or inject stall at race point; say which.

## UI and words

- Silica stock components, built like existing pages (e.g. `qml/pages/EntryListPage.qml`). Jolla app has same pattern → match it. Miniflux web UI = reference for features and setting labels.
- "Design first" / "no PR yet" → mockup on canvas, wait for approval, then code.
- Every string `qsTrId("vuo-<page>-<role>")` with `//% "English"` above it; id says where it shows (`-menu-`, `-title`, `-placeholder`): translators read ids, no notes. Words: `doc/PROJECT.md` "Words on screen". Changed strings → `make translations`, fill all catalogs, commit `.ts` and `.qm`. `make check` fails on drift, gap, stale `.qm`.
- QML tests (`crates/vuo-shim/tests`) stub Silica, no layout: looks unproven until device test. Say so.
- Phone = battery: no always-running animations, timers, polling; stop work when app is in background. One process, no background service (Harbour).

## Comments and docs

- Caveman-full = drop articles, filler, pleasantries, hedging. Fragments OK, short words. Identifiers, paths, code, errors exact. E.g. "`Cargo.lock` stays v3: SDK cargo 1.75 can't read v4."
- No code comments, except public API docs: no why, issue reference, TODO, commented-out code; in any source, build or config file. Names and tests say what code does. `make check` runs `tools/no_comments.py`.
- No workarounds for this rule: no comment archive, no notes or doc file standing in for comments, no comment text hidden in strings or names. Only an absolutely critical fact (code breaks or regresses without it) gets written down: project memory, one short sentence each.
- Public API docs, concise (one line where it fits): Rust `//!` and `///` only where `missing_docs` or clippy (`# Errors`, `# Panics`, `# Safety`) demand them. No doc comment on private items, no `//!` in `crates/*/tests` or fuzz targets (test files allow `missing_docs`).
- Kept, because a tool reads them: shebang; `// SAFETY:` above `unsafe`; `//%` lupdate source text in QML; bare `// NOSONAR`; `# zizmor: ignore[...]` in workflows; `## target: text` help line in `Makefile` (`make help`). Lint skips `third_party/`, `fixtures/`, data formats (Markdown, JSON, HTML, `.ts`); new kind of file → lint fails until `tools/no_comments.py` lists it.
- Branch from before the ban (lint red after merging `main`): `python3 tools/no_comments.py --fix`, then `cargo fmt --all`.
- `doc/*.md`, this file: caveman-full. Only facts code or release breaks without; no status, audit, plan. What is true now and why; keep constraints. No changelog, bug story, history (git's job).
- `README.md`, release notes (`%changelog` in both `rpm/*.spec`), forum posts: plain prose for users, as short and to the point as possible.
- No plans, research notes, scratch files in repo.

## Git and PRs

- One branch, one PR per task. Stacked PR only when asked.
- Unrelated finding → tell user; separate PR or issue, not this PR.
- Commit and PR titles: Conventional Commits, plain language, say outcome: `fix(article): scroll position survives the image viewer`. Types `feat` `fix` `perf` `refactor` `test` `docs` `ci` `build` `chore`; scope = app area or subsystem (`sync`, `outbox`, `article`, `cover`, `rpm`, …). Body says why, plain prose; brief, to the point.
- PR body: the problem in a sentence or two, then how you fixed it. End with the model and harness that did the work.
- Final diff: no debug logging, no leftovers.
- Evidence shown, not just described (visual: files in project thread; text: PR body):
  - UI → before/after device screenshots.
  - Transitions, motion, feel, lag → before/after GIF or mp4. GIF from harness mp4 via `ffmpeg`.
  - Performance → before/after chart (image), numbers in table beside it. Frame timing from separate `frames` run: recording slows compositor.
  - Non-visual proof (tests, mutations, logs) → text.
- Evidence never on GitHub: no `evidence/` branches, no uploads to PR, no assets in `main` or PR branch.
- Flaky test → find and fix cause. Never add retries: pass on second try = defect. Never re-run CI until green and call it done. Never skip test or loosen assert. One re-run OK only for infra failure before any test ran (runner lost, apt mirror timeout); say so.
- Merge only on user's explicit go. Merge commit, not squash/rebase.
- Before asking for merge go: `main` moved since PR's last green run → merge `main` in, CI green again. Each PR green alone ≠ merge green.

## Releases

- Only on user's go. Latest `main` commit green first: check main, not just PR.
- Strict semver: nothing breaking → minor; fix only → patch.
- Steps: bump `version` in `Cargo.toml` (lockfiles follow, incl. `crates/vuo-core/fuzz/Cargo.lock`), new `%changelog` entry in both `rpm/harbour-vuo.spec` and `rpm/harbour-vuo-cross.spec` (= release notes), push `v*` tag → `rpm.yml` builds release RPM; `reproduce` must rebuild it byte for byte before publish (`doc/VERIFYING.md`). `make check` catches spec/Cargo drift. Harbour upload stays with user.

## Subagents

- Delegate only with tight, written scope.
- Models: only ones on cost/intelligence Pareto frontier ([Artificial Analysis](https://artificialanalysis.ai/), [Slopalytics](https://slopalytics.com/)). Dominated model = don't use. Cheapest frontier model that does the job well. If user names model for task, use that.
- Cheap-model output gets strong-model review: cheap models dropped facts, inverted conditions.

## Reporting

- Replies to user: caveman-full (see Comments and docs).
- Lead with result. Say what was verified, what wasn't, what is guess.
- Non-green step → name it and why. Never hide.
- Forum bug report → search GitHub issues first, link match.
