#!/bin/sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
toolchain=${LEAK_CHECK_TOOLCHAIN:-nightly-2026-10-12}
target=x86_64-unknown-linux-gnu

skip=a_freed_peak_is_returned_to_the_operating_system
if ! grep -rqs --include='*.rs' "fn $skip()" "$root/crates"; then
    echo "leak-check: FAIL skipped test $skip not found under crates/; update skip" >&2
    exit 1
fi

if ! command -v llvm-symbolizer >/dev/null 2>&1; then
    echo "leak-check: FAIL llvm-symbolizer is not on PATH (apt install llvm)" >&2
    exit 1
fi

wrappers=$(mktemp -d)
trap 'rm -rf "$wrappers"' EXIT
for pair in cc:gcc c++:g++; do
    name=${pair%%:*}
    compiler=${pair#*:}
    printf '#!/bin/sh\nexec %s -fsanitize=address -fno-omit-frame-pointer "$@"\n' \
        "$compiler" >"$wrappers/$name"
    chmod +x "$wrappers/$name"
done
export CC="$wrappers/cc"
export CXX="$wrappers/c++"

export RUSTFLAGS="-Zsanitizer=address --cap-lints=warn"
export CARGO_UNSTABLE_BUILD_STD=std
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target/leak-check}"
export CARGO_PROFILE_DEV_DEBUG=line-tables-only
export CARGO_INCREMENTAL=0
export QT_QPA_PLATFORM=offscreen

export ASAN_OPTIONS=detect_leaks=1
export LSAN_OPTIONS="suppressions=$root/scripts/lsan.supp:print_suppressions=0"

cd "$root"
rustc "+$toolchain" --version
if [ $# -eq 0 ]; then
    set -- --workspace --exclude harbour-vuo -- --skip "$skip"
fi
cargo "+$toolchain" test --locked --no-fail-fast --target "$target" --tests "$@" &
cargo_pid=$!

hang_s=${LEAK_CHECK_HANG_S:-600}
as_root=
if sudo -n true 2>/dev/null; then as_root='sudo -n'; fi
dump_and_kill() {
    pid=$1
    echo "leak-check: HANG pid $pid alive over ${hang_s}s: $(tr '\0' ' ' <"/proc/$pid/cmdline" 2>/dev/null)" >&2
    tr '\0' '\n' <"/proc/$pid/environ" 2>/dev/null | grep '^VUO_' >&2 || true
    if command -v gdb >/dev/null 2>&1; then
        $as_root gdb -p "$pid" -batch -ex 'thread apply all bt 40' 2>&1
    fi >&2
    kill -9 "$pid" 2>/dev/null || true
}
while kill -0 "$cargo_pid" 2>/dev/null; do
    sleep 15
    ps -eo pid=,etimes=,args= | while read -r pid age exe _; do
        case "$exe" in
            "$CARGO_TARGET_DIR"/*/build-script-*) ;;
            "$CARGO_TARGET_DIR"/*)
                if [ "$age" -gt "$hang_s" ]; then dump_and_kill "$pid"; fi ;;
            *) ;;
        esac
    done
done
wait "$cargo_pid"
