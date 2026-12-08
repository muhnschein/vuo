#!/bin/sh

set -eu

prog=build-in-container
sfos=${1:-5.2.0.15}
arch=aarch64
target=SailfishOS-$sfos-$arch

case "$sfos" in
    *[!0-9.]* | '') echo "$prog: '$sfos' is not a dotted SDK version" >&2; exit 2 ;;
    *) ;;
esac

repo_root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$repo_root"

. "$repo_root/scripts/container-engine.sh"
pick_engine
echo ">> using $engine$([ "$rootless" = 1 ] && echo ' (rootless)')"

digest=$(awk -v v="$sfos" '$1 == v { print $2; exit }' rpm/sdk-images)
[ -n "$digest" ] || {
    echo "$prog: no SDK image pinned for $sfos in rpm/sdk-images" >&2
    exit 1
}
sdk_image=docker.io/coderus/sailfishos-platform-sdk@$digest

if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
    SOURCE_DATE_EPOCH=$(git log -1 --format=%ct 2>/dev/null || true)
fi
if [ -z "$SOURCE_DATE_EPOCH" ]; then
    echo "$prog: warning: not a git checkout and no SOURCE_DATE_EPOCH;" \
         "package dates will be today's, so it won't match a release" >&2
else
    dirty=$(git status --porcelain 2>/dev/null || true)
    if [ -n "$dirty" ]; then
        echo "$prog: warning: these changes aren't committed; they go into the" \
             "package, so it won't match a release:" >&2
        echo "$dirty" | head -10 >&2
    fi
fi

cache=${VUO_SDK_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/vuo-sdk}
sdk=$cache/$sfos-$(echo "$digest" | cut -c8-19)
if [ -f "$sdk/.complete" ]; then
    echo ">> SDK $sfos already lifted: $sdk"
else
    pulled=0
    "$engine" image inspect "$sdk_image" >/dev/null 2>&1 || pulled=1
    ctr_pull "$sdk_image"
    targets=$(ctr_run "$sdk_image" sb2-config -l 2>/dev/null || true)
    echo "$targets" | grep -qx -- "$target" || {
        echo "$prog: no $target in $sdk_image; it has:" >&2
        echo "$targets" >&2
        exit 1
    }
    rm -rf "$sdk"
    mkdir -p "$sdk"
    if [ "$rootless" = 1 ]; then owner=0:0; else owner="$(id -u):$(id -g)"; fi
    echo ">> lifting $target compiler and sysroot into $sdk"
    ctr_run --user 0 -v "$sdk:/out" -e T="$target" -e OWNER="$owner" "$sdk_image" sh -c '
        set -e
        mkdir -p /out/opt/cross /out/srv/mer/targets/$T /out/usr/lib
        tar -C /opt/cross -cf - . | tar -C /out/opt/cross -xf - --no-same-owner
        tar -C /srv/mer/targets/$T --exclude=./dev -cf - . |
            tar -C /out/srv/mer/targets/$T -xf - --no-same-owner
        libexec=/opt/cross/libexec/gcc/aarch64-meego-linux-gnu
        for b in $libexec/*/cc1 $libexec/*/cc1plus $libexec/*/collect2 $libexec/*/lto1 \
                 $libexec/*/lto-wrapper /opt/cross/bin/aarch64-meego-linux-gnu-*; do
            [ -x "$b" ] || continue
            ldd "$b" 2>/dev/null | awk "/=> \\//{print \$3}"
        done | sort -u | while read -r lib; do
            case "$lib" in
                /usr/lib/*) cp -L "$lib" /out/usr/lib/ ;;
            esac
        done
        ls /out/usr/lib/libmpc.so* /out/usr/lib/libmpfr.so* /out/usr/lib/libgmp.so* >/dev/null
        # Owner can read and remove all: rpm.yml caches dir as runner user.
        # Modes inside sysroot never reach package.
        chmod -R u+rwX /out
        chown -R "$OWNER" /out'
    touch "$sdk/.complete"
    if [ "$pulled" = 1 ]; then
        "$engine" rmi "$sdk_image" >/dev/null 2>&1 || true
    fi
fi

rust=$(sed -n 's/^channel = "\(.*\)"/\1/p' rust-toolchain.toml)
[ -n "$rust" ] || { echo "$prog: no channel in rust-toolchain.toml" >&2; exit 1; }
tag=$(sha256sum rpm/Containerfile | cut -c1-12)
build_image=localhost/vuo-build:$tag-rust$rust
if "$engine" image inspect "$build_image" >/dev/null 2>&1; then
    echo ">> $build_image already built here"
else
    echo ">> building $build_image"
    "$engine" build -t "$build_image" --build-arg RUST_VERSION="$rust" \
        -f rpm/Containerfile rpm
fi

cargo_home=${VUO_CARGO_HOME:-$repo_root/target/container-cargo}
mkdir -p "$cargo_home" dist
echo ">> building in $build_image against $target"
ctr_run $(ctr_as_me) --hostname vuo-build -w /build/vuo \
    -v "$repo_root:/build/vuo" -v "$sdk:/sdk:ro" -v "$cargo_home:/cargo" \
    -e SDK_VERSION="$sfos" -e VUO_RELEASE="${VUO_RELEASE:-1}" \
    ${SOURCE_DATE_EPOCH:+-e SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH"} \
    ${CARGO_BUILD_JOBS:+-e CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
    "$build_image" scripts/cross-rpm.sh /sdk
