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
exec cargo "+$toolchain" test --locked --no-fail-fast --target "$target" --tests "$@"
