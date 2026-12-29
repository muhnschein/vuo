CARGO ?= cargo
MSRV ?= $(shell sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml | head -1)
QMLLINT ?= $(shell command -v qmllint 2>/dev/null || echo /usr/lib/qt5/bin/qmllint)
QMAKE ?= $(shell command -v qmake 2>/dev/null || echo /usr/lib/qt5/bin/qmake)
LUPDATE ?= $(shell command -v lupdate 2>/dev/null || echo /usr/lib/qt5/bin/lupdate)
LRELEASE ?= $(shell command -v lrelease 2>/dev/null || echo /usr/lib/qt5/bin/lrelease)
ARCH ?= aarch64
LIVE_TESTS := vuo-core/live-integration-tests

SKIP_QT ?=
HAVE_QT := $(shell test -x "$(QMAKE)" && echo yes)
QT_FREE_GOALS := comments fmt fmt-check fuzz-check lockfile deny workflow-lint ci-scripts \
                 vendor-check msrv fuzz-quick live-test icons rpm vendor clean help
QT_GOALS := $(filter-out $(QT_FREE_GOALS),$(if $(MAKECMDGOALS),$(MAKECMDGOALS),all))
ifneq ($(HAVE_QT),yes)
ifneq ($(QT_GOALS),)
ifndef SKIP_QT
$(error qmake not found at $(QMAKE), so the shim, the QML load test and shim clippy \
cannot run. Install qtbase5-dev qtdeclarative5-dev qtdeclarative5-dev-tools qttools5-dev-tools \
qml-module-qtquick2, or run `make $(MAKECMDGOALS) SKIP_QT=1` to skip them knowingly)
endif
endif
endif

.PHONY: all check comments fmt fmt-check clippy doc test qmllint qml-load translations translations-check shim deny \
        workflow-lint ci-scripts fuzz-check packaging harbour msrv fuzz-quick live-test \
        vendor-check leak-check sonar-reports textart icons rpm vendor clean help

all: check

## check: everything CI runs. No phone, no server, no network.
check: comments fmt-check clippy doc test qmllint qml-load translations-check fuzz-check packaging lockfile deny \
       workflow-lint ci-scripts
ifeq ($(HAVE_QT),yes)
	@echo "== make check passed =="
else
	@echo "== make check passed, WITHOUT Qt: the shim, the QML load test and shim clippy did NOT run =="
endif

## comments: no code comments (AGENTS.md); `tools/no_comments.py --fix` strips them
comments:
	@echo "== no code comments =="
	python3 tools/no_comments_test.py
	python3 tools/no_comments.py

## fmt: format the workspace
fmt:
	$(CARGO) fmt --all
	cd crates/vuo-core/fuzz && $(CARGO) fmt

fmt-check:
	@echo "== rustfmt =="
	$(CARGO) fmt --all -- --check

clippy:
ifeq ($(HAVE_QT),yes)
	@echo "== clippy =="
	$(CARGO) clippy --locked --workspace --all-targets --features $(LIVE_TESTS) -- -D warnings
	QT_INCLUDE_PATH="$$($(QMAKE) -query QT_INSTALL_HEADERS)" \
		QT_LIBRARY_PATH="$$($(QMAKE) -query QT_INSTALL_LIBS)" \
		VUO_SYSROOT="$(CURDIR)/crates/harbour-vuo/lint-sysroot" \
		$(CARGO) clippy --locked -p harbour-vuo --features sailfishapp --bins -- -D warnings
else
	@echo "== clippy (core); shim and app SKIPPED: no qmake found at $(QMAKE) =="
	$(CARGO) clippy --locked --workspace --exclude vuo-shim --exclude harbour-vuo --all-targets --features $(LIVE_TESTS) -- -D warnings
endif

## doc: API docs build without warnings
doc:
ifeq ($(HAVE_QT),yes)
	@echo "== rustdoc =="
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --locked --workspace --no-deps
else
	@echo "== rustdoc (core); shim and app SKIPPED: no qmake found at $(QMAKE) =="
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --locked --workspace --exclude vuo-shim --exclude harbour-vuo --no-deps
endif

test:
	@echo "== tests (core) =="
	$(CARGO) test --workspace --exclude vuo-shim --exclude harbour-vuo
ifeq ($(HAVE_QT),yes)
	@echo "== tests (shim, offscreen Qt) =="
	QT_QPA_PLATFORM=offscreen $(CARGO) test -p vuo-shim
else
	@echo "== shim tests SKIPPED: no qmake found at $(QMAKE) =="
endif

## qmllint: syntax-check every QML file
qmllint:
	@echo "== qmllint =="
	@if [ ! -x "$(QMLLINT)" ]; then \
		echo "qmllint not found at $(QMLLINT); install qtdeclarative5-dev-tools" >&2; exit 1; \
	fi
	@find qml qml-stubs -name '*.qml' -print0 | xargs -0 -n1 $(QMLLINT)

## qml-load: compile every QML file in real engine against Silica stubs
qml-load:
ifeq ($(HAVE_QT),yes)
	@echo "== QML load test =="
	QT_QPA_PLATFORM=offscreen $(CARGO) test -p vuo-shim --test qml_loads
else
	@echo "== QML load test SKIPPED: no qmake found at $(QMAKE) =="
endif

## translations: regenerate every catalogue from qml/ and compile it
translations:
	$(LUPDATE) -silent -locations none -no-obsolete qml -ts translations/*.ts
	$(LRELEASE) -idbased -silent translations/*.ts

## translations-check: catalogues match qml/, compile without warning, equal committed .qm
translations-check:
	@echo "== translations =="
	@if [ ! -x "$(LUPDATE)" ] || [ ! -x "$(LRELEASE)" ]; then \
		echo "lupdate or lrelease not found; install qttools5-dev-tools" >&2; exit 1; \
	fi
	LUPDATE="$(LUPDATE)" LRELEASE="$(LRELEASE)" scripts/translations-check.sh

## shim: build the Qt-linked shim explicitly
shim:
	$(CARGO) build -p vuo-shim

## fuzz-check: format and lint the fuzz targets with the workspace's rules
fuzz-check:
	@echo "== fuzz targets: rustfmt, clippy =="
	cd crates/vuo-core/fuzz && $(CARGO) fmt -- --check
	flags="$$(python3 tools/lint_flags.py)" && cd crates/vuo-core/fuzz \
		&& $(CARGO) clippy --all-targets -- $$flags -D warnings

## lockfile: Cargo.lock format and dependency editions the SDK's cargo must read
lockfile:
	@echo "== lockfile (SailfishOS SDK constraints) =="
	scripts/check-lockfile.sh

## packaging: spec, desktop entry and installed-file checks (no SDK needed)
packaging: harbour
	scripts/check-packaging.sh

## harbour: the Harbour intake rules that need no device build
harbour:
	scripts/check-harbour.sh
ifeq ($(HAVE_QT),yes)
	@echo "== linked libraries (host build) =="
	$(CARGO) build -p harbour-vuo --bin harbour-vuo
	scripts/check-linked-libs.sh target/debug/harbour-vuo
	scripts/check-main-export.sh target/debug/harbour-vuo
else
	@echo "== linked libraries SKIPPED: no qmake found at $(QMAKE) =="
endif

## deny: advisories, licences, banned and duplicated crates
deny:
	@echo "== cargo-deny =="
	@if command -v cargo-deny >/dev/null 2>&1; then \
		$(CARGO) deny check; \
	else \
		echo "cargo-deny not installed. Install it with:" >&2; \
		echo "    cargo install --locked cargo-deny" >&2; \
		echo "CI installs it, so a green local run without it is not a green CI run." >&2; \
		exit 1; \
	fi

## workflow-lint: .github/ workflows through zizmor, offline
workflow-lint:
	@echo "== zizmor =="
	@if command -v zizmor >/dev/null 2>&1; then \
		zizmor --offline .github/workflows/; \
	else \
		echo "zizmor not installed. Install it with:" >&2; \
		echo "    cargo install --locked zizmor    (or: pipx install zizmor)" >&2; \
		echo "CI installs it, so a green local run without it is not a green CI run." >&2; \
		exit 1; \
	fi

## ci-scripts: selftests of CI's own helpers
ci-scripts:
	@echo "== CI script selftests =="
	scripts/apt-install-selftest.sh
	scripts/changes-selftest.sh
	scripts/verify-release-selftest.sh

## leak-check: every test under ASan + LSan, pinned nightly; slow, not in `check`
leak-check:
	scripts/leak-check.sh

## sonar-reports: clippy and coverage reports for SonarQube into target/sonar/; needs cargo-llvm-cov
sonar-reports:
	@echo "== reports for SonarQube Cloud =="
	@command -v cargo-llvm-cov >/dev/null 2>&1 || { \
		echo "cargo-llvm-cov is not installed. Install it with:" >&2; \
		echo "    rustup component add llvm-tools-preview" >&2; \
		echo "    cargo install --locked cargo-llvm-cov" >&2; \
		exit 1; \
	}
	@mkdir -p target/sonar
	$(CARGO) clean -p vuo-core -p vuo-shim -p harbour-vuo
	@: > target/sonar/clippy.json
	@echo "-- clippy (core) --"
	$(CARGO) clippy --workspace --exclude vuo-shim --exclude harbour-vuo \
		--all-targets --message-format=json >> target/sonar/clippy.json
ifeq ($(HAVE_QT),yes)
	@echo "-- clippy (shim) --"
	$(CARGO) clippy -p vuo-shim --all-targets --message-format=json \
		>> target/sonar/clippy.json
	@echo "-- clippy (app binary) --"
	$(CARGO) clippy -p harbour-vuo --all-targets --message-format=json \
		>> target/sonar/clippy.json
	@echo "-- coverage (core and shim) --"
	QT_QPA_PLATFORM=offscreen $(CARGO) llvm-cov --workspace \
		--exclude harbour-vuo \
		--ignore-filename-regex '(^|/)third_party/' \
		--lcov --output-path target/sonar/lcov.info
else
	@echo "-- shim and app clippy SKIPPED: no qmake found at $(QMAKE) --"
	@echo "-- coverage (core only) --"
	$(CARGO) llvm-cov --workspace --exclude vuo-shim --exclude harbour-vuo \
		--ignore-filename-regex '(^|/)third_party/' \
		--lcov --output-path target/sonar/lcov.info
endif
	@echo "== wrote target/sonar/clippy.json and target/sonar/lcov.info =="

## vendor-check: prove third_party/qmetaobject = upstream + its one patch; needs crates.io
vendor-check:
	scripts/check-vendored.sh

## msrv: re-check against the SailfishOS Rust floor
msrv:
	@echo "== MSRV check ($(MSRV)) =="
	@rustup toolchain list | grep -q '$(MSRV)' || rustup toolchain install $(MSRV) --profile minimal
	$(CARGO) +$(MSRV) check --workspace --exclude vuo-shim --exclude harbour-vuo --locked

## fuzz-quick: short fuzz run over the two parsers, as PR CI does
fuzz-quick:
	@echo "== fuzz (60s per target) =="
	scripts/fuzz-seed.sh content_transform entry_deserialise
	cd crates/vuo-core/fuzz && \
		for target in content_transform entry_deserialise; do \
			$(CARGO) +nightly fuzz run $$target \
				-- -max_total_time=60 -dict=$$target.dict || exit 1; \
		done

## live-test: integration test against real Miniflux; needs VUO_LIVE_BASE_URL, VUO_LIVE_TOKEN
live-test:
	@test -n "$$VUO_LIVE_BASE_URL" || { echo "set VUO_LIVE_BASE_URL" >&2; exit 1; }
	@test -n "$$VUO_LIVE_TOKEN"    || { echo "set VUO_LIVE_TOKEN" >&2; exit 1; }
	$(CARGO) test -p vuo-core --features live-integration-tests -- --ignored --nocapture

## textart: regenerate texture masks in qml/art/ from tools/textart/; needs QML runtime, display
textart:
	scripts/render-textart.sh

## icons: re-render four Harbour icon sizes from icons/harbour-vuo.svg; needs rsvg-convert
icons:
	scripts/render-icons.sh

## rpm: build device RPM. Needs SailfishOS SDK (Docker build engine).
rpm:
	scripts/build-rpm.sh $(ARCH)

## vendor: produce the offline crate bundle OBS builds need
vendor:
	scripts/vendor-crates.sh

clean:
	$(CARGO) clean
	rm -rf rpm/vendor.tar.xz rpm/vendor.toml vendor/

help:
	@grep -E '^## ' $(MAKEFILE_LIST) | sed 's/^## /  /'
