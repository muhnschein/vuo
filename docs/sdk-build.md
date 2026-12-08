# Building with the SailfishOS Platform SDK

What a real `mb2` build of `rpm/harbour-vuo.spec` needs, what it found, and
where it currently stops. Everything here was executed, not inferred; the
recipe follows [muhnschein/postivene](https://github.com/muhnschein/postivene)'s
`docs/SDK-BUILD.md`, which solved the same problem for the same SDK first.

## Result, in one line

**The submission package is built by the route in *Cross-building without the
SDK's cargo* below**, and that is now a decision rather than a stopgap: Harbour
takes a package you built, so the SDK is not on the path to the store.

`mb2` itself still does not complete, for the reason in *The blocker*: Vuo's
dependency graph needs Rust 1.88 and the SDK tooling ships 1.75. The way round
it is to keep the SDK's *compiler and sysroot* — which is what has to match the
device — and drive them with a host cargo new enough to parse the lockfile.
What that costs is Chum and OBS, which do build from the spec. See
*Resolving it*, which measures the alternative rather than guessing at it.

## Environment, without a Docker daemon

There is no dockerd here, so the image is pulled from the registry API and
unpacked as a chroot. Streaming each layer straight into the rootfs matters:
the image is ~4.6 GB compressed and ~13 GB unpacked, and writing the tarballs
first needs headroom this box does not have.

```sh
REG=https://mirror.gcr.io/v2/coderus/sailfishos-platform-sdk
curl -sS -H 'Accept: application/vnd.docker.distribution.manifest.v2+json' \
     "$REG/manifests/5.0.0.43"                      # 12 layers
curl -sSL "$REG/blobs/sha256:<digest>" | tar -xz -C rootfs   # per layer
```

`-L` is load-bearing: blob URLs redirect to a storage CDN and without it you
silently save a 140-byte redirect body.

Then bind-mount `/proc`, `/sys`, `/dev`, `/dev/pts` and enter with
`chroot --userspec=mersdk:mersdk`, with `HOME=/home/mersdk` — the sb2 targets
are registered under that user, and as root sb2 only says
"Invalid target specified".

The image also ships the target/tooling install tarballs at the rootfs root
(`tooling-i486.tar`, `target-*.tar`, ~4.2 GB). The targets are already
extracted under `/srv/mer`, so those are safe to delete if space is tight.

## Reconstructing Rust in the target

The stock 5.0.0.43 targets ship **no rust at all**. Normally `mb2` zypper-installs
`rust`, `cargo` and `rust-std-static-<triple>` from the Jolla repos on first
build; those are unreachable here. Three pieces are needed, and the third is
easy to miss:

1. **Host (i686) std**, copied from the tooling, into the target *and* its
   `.default` snapshot — mb2 builds against the snapshot.
2. **aarch64 std**, built from source *with the tooling's own rustc*. Do not
   substitute rustup's std for the same version: Jolla's compiler reports
   `1.75.0-nightly (82e1608df)` where upstream stable reports `1.75.0
   (82e1608df)` — same commit, different release string — and rustc rejects the
   rlibs with `E0514: found crate compiled by an incompatible version of rustc`.
   Unpack `rust-src-1.75.0` into `<tooling>/usr/lib/rustlib/src/rust`, then in a
   dummy crate, with `RUSTC_BOOTSTRAP=1`:

   ```sh
   cargo build --release -Zbuild-std=std,panic_unwind \
       --target aarch64-unknown-linux-gnu
   ```

   The dummy crate's own final link fails — it uses the tooling's i686 linker —
   and that is fine. The 21 `lib*.rlib` in
   `target/aarch64-unknown-linux-gnu/release/deps/` are what you install into
   the target's `usr/lib/rustlib/aarch64-unknown-linux-gnu/lib/`.
3. **The i686 rustlib at `/usr/lib/rustlib` in the SDK chroot itself**, not
   only in the target. Build-script links run in sb2's *host* mode, where
   `/usr` maps to the SDK filesystem.

std's own dependencies come from crates.io, which the chroot cannot reach here.
Vendor them on the host (`cargo vendor` from `library/sysroot`, which is the
workspace `-Zbuild-std` uses) and point a `.cargo/config.toml` at the copy.

Sanity check, which passes:

```
$ sb2 -t SailfishOS-5.0.0.43-aarch64 rustc --target aarch64-unknown-linux-gnu hello.rs
$ file hello
hello: ELF 64-bit LSB pie executable, ARM aarch64, ... dynamically linked,
interpreter /lib/ld-linux-aarch64.so.1
```

## Cross-building without the SDK's cargo

The blocker is the SDK tooling's **cargo**, not its **compiler**. Splitting the
two gets a real binary: rustc/cargo come from the host (1.94, which parses
edition2024), while every C/C++ compile and the final link go through the SDK's
own `aarch64-meego-linux-gnu-gcc` 10.3.1 against the 5.0.0.43 aarch64 target.
Using the SDK compiler is not optional — the device ships glibc 2.30 and
libstdc++ 6.0.28 (`GLIBCXX_3.4.28`, i.e. GCC 10), and Ubuntu's GCC 13 cross
toolchain emits references to `GLIBC_2.34`/`2.36` symbols the phone does not
have. The link fails outright, which is the good case.

Four things the host needs before this works:

1. **`/opt/cross` must exist at that path.** GCC resolves `cc1`, its specs and
   its libexec against its own absolute install prefix, so symlink the
   unpacked `rootfs/opt/cross` there rather than invoking it in place.
2. **32-bit runtime.** The cross-compilers are i386 ELFs:
   `dpkg --add-architecture i386` and install `libc6:i386 libstdc++6:i386
   zlib1g:i386`. `cc1` additionally links `libmpc`/`libmpfr`/`libgmp`, which
   exist only inside the rootfs — put `rootfs/usr/lib` on `LD_LIBRARY_PATH`.
3. **A `-B` directory of unprefixed binutils.** GCC looks for plain `as` and
   `ld`; without `-B` it finds the host's x86 binutils on `PATH` and dies with
   `as: unrecognized option '-EL'`. A directory of symlinks
   (`as`, `ld`, `ar`, `nm`, `ranlib`, `objcopy`, `strip`, …) pointing at the
   `aarch64-meego-linux-gnu-*` tools is enough.
4. **`--sysroot` on CFLAGS/CXXFLAGS and the link**, plus `QT_INCLUDE_PATH` and
   `QT_LIBRARY_PATH` as the spec already sets them.

`scripts/cross-build.sh` does all of it, and `scripts/cross-rpm.sh` packages
the result. What comes out:

```
$ readelf -d harbour-vuo | grep NEEDED
  libstdc++.so.6  libsailfishapp.so.1  libQt5Core.so.5  libQt5Gui.so.5
  libQt5Quick.so.5  libQt5Qml.so.5  libgcc_s.so.1  libm.so.6  libc.so.6
$ # highest versioned symbol required, against 5.0.0.43:
GLIBC_2.30      # == that target's glibc
GLIBCXX_3.4     # the baseline, so any libstdc++ will do
```

That listing used to have `libQt5Widgets.so.5` in it, which Harbour does not
allow; see docs/packaging.md, "QtWidgets, and the vendored qmetaobject". The
script now reads the whole list back against Harbour's allowed set on every
build, and reports the hardening (RELRO, BIND_NOW, PIE) the same way, since
neither is visible in the source.

### Two defects it found immediately

Both are in code that had never been compiled anywhere, because no build had
ever reached it:

- **`use qmetaobject::cpp;` does not resolve.** `qmetaobject` depends on the
  `cpp` crate but its `use cpp::{cpp, cpp_class}` is private, so the re-export
  is not public. `harbour-vuo` now depends on `cpp` directly and imports the
  macro from there.
- **`cpp_build` was given no Qt include path.** `main.rs`'s `cpp!` block
  includes `<QtQuick>`, `<QGuiApplication>` and `<QQuickView>`;
  `QT_INCLUDE_PATH` reaches qmetaobject's own build script but not this one.

`build.rs` also honours `VUO_SYSROOT` now, so the same source builds inside sb2
(where the prefix is empty and paths are absolute, unchanged) and outside it.

### Running the device binary without a device

The cross-built aarch64 binary runs under `qemu-aarch64-static` against the
target sysroot, which makes the SailfishOS target's **own Qt 5.6.3 and own
Silica** testable here. `docs/status.md` lists "the shim is compiled against
Qt 5.15, not Qt 5.6" and "the Silica stubs are an approximation" as standing
gaps; this does not close them, but it answers questions the stubs cannot.

```sh
SR=<rootfs>/srv/mer/targets/SailfishOS-5.0.0.43-aarch64
QT_QPA_PLATFORM=minimal QT_LOGGING_TO_CONSOLE=1 XDG_RUNTIME_DIR=/tmp/xdgrt \
QML2_IMPORT_PATH=$SR/usr/lib64/qt5/qml QT_PLUGIN_PATH=$SR/usr/lib64/qt5/plugins \
qemu-aarch64-static -L $SR -E LD_LIBRARY_PATH=$SR/usr/lib64:$SR/lib64 \
    target/aarch64-unknown-linux-gnu/debug/examples/qml-probe page.qml
```

`QT_LOGGING_TO_CONSOLE=1` is load-bearing: Sailfish's Qt sends `qDebug` to
journald, so without it `console.log` output vanishes and the run looks silent
and successful.

Two examples exist for this. `qml-probe` loads a QML file in a real engine --
enough to walk a page and print what each control actually holds when it first
appears, which is how the settings-screen defects were confirmed against real
Silica rather than guessed at. `net-probe` makes exactly the request "Test
connection" makes, which tells an app fault apart from a network one:

```
$ net-probe http://127.0.0.1:8083/ mykey
OK: connected as philipp
# and the server saw, in full:
#   GET /v1/me  x-auth-token: mykey, accept, user-agent, accept-encoding, host
```

That listing is the whole request. Miniflux authenticates with `X-Auth-Token`
and Vuo sends no username at all -- the username is what `/v1/me` *returns*.

### What this does and does not prove

It proves the code compiles and links against real Qt 5.6.3 and real
`libsailfishapp`, which nothing before it did. It does **not** make `mb2` work.

It also no longer means the output is only a test package. `rpm.yml` builds a
release package on a `v*` tag or on request, differing from a test one in
exactly one field — `Release: 1` rather than `1.<run number>` — and the same
job checks Harbour's file-name rule and its allowed-libraries rule over the
result. What an SDK build would still do differently is generate soname-level
`Requires`; see the note in `rpm/harbour-vuo-cross.spec` for why letting
Ubuntu's rpm do that is worse than not doing it.

## What the build found in the spec

Four defects, each of which only a real `mb2` run could surface. All are fixed
in `rpm/harbour-vuo.spec`.

| | Was | Why it fails |
| --- | --- | --- |
| Package selection | `--bin harbour-vuo` alone | `--features` resolves against the *selected packages*, and `default-members` is just `vuo-core`, which has no `sailfishapp` feature. The spec as written could never have built the device binary: `none of the selected packages contains these features`. |
| Parallelism | `--jobs %{_smp_build_ncpus}` | Parallel cargo deadlocks under sb2 — it futex-waits forever on an unreaped child while qmetaobject's C++ glue compiles. `-j1` when `SBOX_SESSION_DIR` is set. |
| Build-script linking | nothing | rustc links build scripts by calling plain `cc`, which sb2 rewrites to the *cross* compiler: `unrecognized command-line option '-m32'`. sb2 exposes the native one as `host-gcc`; point the host triple's linker at it. An absolute path to the tooling's gcc is *not* enough — sb2 still rewrites the `ld` gcc invokes. |
| Qt discovery | `export QMAKE=/usr/bin/qmake` | qttypes shells out to `qmake -query`, which a build script under sb2 cannot reliably exec. Setting `QT_INCLUDE_PATH` **and** `QT_LIBRARY_PATH` makes it skip qmake and read `qtcoreversion.h` instead. `QT_LIBRARY_PATH` must be `%{_libdir}` — Qt is in `/usr/lib64` on aarch64, not `/usr/lib`. |

## The blocker

With those fixed, the build reaches cargo and stops there:

```
failed to parse manifest at `.../vendor/idna_adapter/Cargo.toml`
Caused by: feature `edition2024` is required
  ... not stabilized in this version of Cargo (1.75.0-nightly)
```

That is not one unlucky crate. Measured against the committed lockfile:

- **23 locked dependencies use edition2024**, which cargo 1.75 cannot parse.
  Vendoring — how OBS and SDK builds get their crates — parses *every* vendored
  manifest, so these break the build even though nothing compiles them.
- The graph's true floor is **1.88**, via `url` → `idna` → the `icu_*` crates.
  `Cargo.toml` said `rust-version = "1.75"`; that was fiction.

### Why CI never noticed

`.github/workflows/ci.yml`'s "SailfishOS Rust floor" job installed the MSRV
toolchain and then ran a **bare `cargo check`**. `rust-toolchain.toml` pins
`channel = "stable"`, and a rustup toolchain *file* overrides the toolchain a
workflow installs — so the job ran on stable every time and passed. Reproduced
directly:

```
$ rustup default 1.75 && cargo --version
cargo 1.94.1        # in this repo, because of rust-toolchain.toml
```

The job now runs `cargo +${{ steps.msrv.outputs.version }}`, and
`rust-version` is the measured 1.88.

### Resolving it

Three options. The second is the one that gets measured wrong, so it is
measured here.

1. **A newer Rust in the build target.** `mb2` installs Jolla's `rust`/`cargo`
   packages into the target on first build. Measured against the 5.2.0.15 SDK
   on 2026-09-02: they are `1.75.0+git2`, so this does not currently help. It
   remains the only option that does not move the code backwards, and it is
   Jolla's to make — every Rust Sailfish app hits this, postivene included, so
   it is worth raising with them rather than working around forever.

2. **Roll the dependency tree back** to something cargo 1.75 can parse. This
   was done in full, against the lockfile at `c4694fe`, to find out what it
   really costs. Two numbers have to reach zero: dependencies whose manifest
   declares `edition2024` (which cargo 1.75 cannot *parse*, and vendoring
   parses every manifest whether or not it is compiled), and compiled crates
   whose `rust-version` exceeds 1.75 (which cargo *refuses to build*).

   Both reach zero, with about thirteen `cargo update --precise` pins:

   | | from | to |
   | --- | --- | --- |
   | `url` | 2.5.8 | 2.5.2 |
   | `hyper-rustls` | 0.27.9 | 0.27.3 |
   | `async-compression` | 0.4.43 | 0.4.18 |
   | `tempfile` | 3.27 | 3.14 (drags `rustix` 1.1.4 → 0.38.44) |
   | `quinn` / `quinn-proto` | 0.11.11 / 0.11.17 | 0.11.5 / 0.11.9 |
   | `indexmap`, `zeroize`, `security-framework`, `chacha20`, `wiremock` (dev) | | one minor each |

   **`rustls` 0.23.43, `reqwest` 0.12.28 and `hyper` 1.11.0 do not move.** An
   earlier version of this section said the rollback "cascades through
   `reqwest` → `tower-http` → `async-compression`, and drags the TLS stack back
   with it". That was written from a failed attempt rather than from a
   completed one, and it is wrong: the TLS stack is untouched. Most of what
   breaks the vendor bundle is not even compiled — `quinn` and its `rand`
   family are `reqwest`'s HTTP/3 support, which Vuo does not enable; they sit
   in the lockfile because cargo locks optional dependencies too.

   The real cost is one line of that table. `url` 2.5.2 means `idna` 0.5.0,
   which reintroduces
   [RUSTSEC-2024-0421](https://rustsec.org/advisories/RUSTSEC-2024-0421):
   `idna` accepts Punycode labels that decode to pure ASCII. `cargo deny check
   advisories` fails on it, and it is a domain-confusion bug in the parser
   §9.1's redirect origin-pinning rests on — the thing that keeps the API token
   from leaving the configured server. That single crate is also the biggest
   win in the table (it removes the whole ICU subtree, eight of the twenty-three
   offending manifests, and the 1.88 floor with it), so there is no version of
   this rollback that skips it.

   Trading that for an SDK version number is the wrong way round.

3. **Do not build the release with the SDK at all.** Harbour takes a package
   you built and submit; nothing at Jolla rebuilds it from source, and the
   validator judges the RPM's contents rather than its provenance. This is what
   Vuo does: `.github/workflows/rpm.yml` produces the submission package, with
   the SDK's own compiler and sysroot but the host's cargo. It closes off Chum
   and OBS, which do build from the spec, and it makes the recipe ours to
   maintain. See docs/packaging.md, "Harbour readiness".

`make lockfile` reports the gap on every run so it stays visible.

## Not yet done

- `armv7hl` (same recipe as aarch64 — build std for
  `armv7-unknown-linux-gnueabihf`).
- `BuildRequires` resolution against zypper, which this environment cannot reach.
- Anything on a real device or emulator.
