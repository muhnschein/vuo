#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

ROOTFS="${1:-/home/user/sdk/rootfs}"
ARCH=aarch64
SDK_VERSION="${SDK_VERSION:-5.0.0.43}"
TRIPLE=aarch64-unknown-linux-gnu

SR="$ROOTFS/srv/mer/targets/SailfishOS-${SDK_VERSION}-${ARCH}"
[[ -d "$SR" ]] || { echo "no target sysroot at $SR" >&2; exit 1; }

if [[ ! -e /opt/cross ]]; then
    ln -sfn "$ROOTFS/opt/cross" /opt/cross
fi
CROSS=/opt/cross/bin/aarch64-meego-linux-gnu
[[ -x "$CROSS-gcc" ]] || { echo "no cross gcc at $CROSS-gcc" >&2; exit 1; }

BINDIR="$ROOT/target/cross-bin"
mkdir -p "$BINDIR"
for t in as ld ar nm ranlib objcopy objdump strip readelf; do
    ln -sf "$CROSS-$t" "$BINDIR/$t"
done

export VUO_SYSROOT="$SR"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER="$CROSS-gcc"
export CC_aarch64_unknown_linux_gnu="$CROSS-gcc"
export CXX_aarch64_unknown_linux_gnu="$CROSS-g++"
export AR_aarch64_unknown_linux_gnu="$CROSS-ar"
HARDEN="-O2 -D_FORTIFY_SOURCE=2 -fstack-protector-strong -fPIC"
export CFLAGS_aarch64_unknown_linux_gnu="--sysroot=$SR -B$BINDIR/ $HARDEN"
export CXXFLAGS_aarch64_unknown_linux_gnu="--sysroot=$SR -B$BINDIR/ $HARDEN"

export QT_INCLUDE_PATH="$SR/usr/include/qt5"
export QT_LIBRARY_PATH="$SR/usr/lib64"

export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR="$SR"
export PKG_CONFIG_LIBDIR="$SR/usr/lib64/pkgconfig:$SR/usr/share/pkgconfig"

export LD_LIBRARY_PATH="$ROOTFS/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS="\
-C link-arg=--sysroot=$SR \
-C link-arg=-B$BINDIR/ \
-C link-arg=-L$SR/usr/lib64 \
-C link-arg=-L$SR/lib64 \
-C link-arg=-Wl,-z,relro \
-C link-arg=-Wl,-z,now \
-C link-arg=-Wl,-rpath-link,$SR/usr/lib64 \
-C link-arg=-Wl,-rpath-link,$SR/lib64"

echo "== cross-building harbour-vuo for $ARCH =="
cargo build --release --locked \
    --package harbour-vuo --bin harbour-vuo \
    --features sailfishapp --target "$TRIPLE"

BIN="target/$TRIPLE/release/harbour-vuo"
echo
echo "== $BIN =="
file "$BIN"
echo "-- highest versioned symbols required (must not exceed the device's) --"
"$BINDIR/readelf" --version-info "$BIN" | grep -oE "GLIBC_2\.[0-9]+|GLIBCXX_3\.4(\.[0-9]+)?" | sort -uV | tail -4

echo "-- hardening --"
dyn=$("$BINDIR/readelf" -d "$BIN")
hdr=$("$BINDIR/readelf" -lW "$BIN")
soft=0
case "$hdr" in *GNU_RELRO*) echo "   ok       RELRO" ;; *) echo "   MISSING  RELRO"; soft=1 ;; esac
case "$dyn" in *BIND_NOW*|*"Flags: NOW"*) echo "   ok       BIND_NOW" ;; *) echo "   MISSING  BIND_NOW"; soft=1 ;; esac
case "$(file -b "$BIN")" in *"pie executable"*) echo "   ok       PIE" ;; *) echo "   MISSING  PIE"; soft=1 ;; esac
[[ "$soft" -eq 0 ]] || echo "WARNING: the binary is built softer than an SDK build would be." >&2

echo "-- shared libraries, against Harbour's allowed list --"
if "$ROOT/scripts/check-linked-libs.sh" "$BIN" "$BINDIR/readelf"; then
    :
else
    echo "WARNING: the package is being built anyway; Harbour would refuse it." >&2
fi

echo "-- main exported for booster --"
if "$ROOT/scripts/check-main-export.sh" "$BIN" "$BINDIR/readelf"; then
    :
else
    echo "WARNING: the package is being built anyway; Harbour would refuse it." >&2
fi

echo "-- glibc required by the package --"
if "$ROOT/scripts/check-glibc-requires.sh" "$BIN" "$ROOT/rpm/harbour-vuo-cross.spec" "$BINDIR/readelf"; then
    :
else
    echo "WARNING: the package is being built anyway; an older phone may install it and not start it." >&2
fi
