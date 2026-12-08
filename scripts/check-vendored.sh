#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VENDORED="$ROOT/third_party/qmetaobject"
PATCH_FILE="$ROOT/third_party/qmetaobject.patch"

echo "== vendored qmetaobject =="

[[ -d "$VENDORED" ]] || { echo "FAIL: $VENDORED is missing" >&2; exit 1; }
[[ -f "$PATCH_FILE" ]] || { echo "FAIL: $PATCH_FILE is missing" >&2; exit 1; }

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$VENDORED/Cargo.toml" | head -1)
[[ -n "$version" ]] || { echo "FAIL: no version in the vendored Cargo.toml" >&2; exit 1; }

if ! command -v curl >/dev/null 2>&1; then
    if [[ -n "${CI:-}" ]]; then
        echo "FAIL: curl not found; this check proved nothing" >&2
        exit 1
    fi
    echo "  SKIPPED: curl not found"
    exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

url="https://static.crates.io/crates/qmetaobject/qmetaobject-$version.crate"
curl -sSfL --proto '=https' --proto-redir '=https' "$url" -o "$work/crate.tar.gz" \
    || { echo "FAIL: could not fetch $url" >&2; exit 1; }
tar -C "$work" -xzf "$work/crate.tar.gz"
upstream="$work/qmetaobject-$version"
[[ -d "$upstream" ]] || { echo "FAIL: unexpected tarball layout" >&2; exit 1; }

rm -rf "$upstream/tests"

patch -s -p1 -d "$upstream" < "$PATCH_FILE" \
    || { echo "FAIL: qmetaobject.patch does not apply to upstream $version" >&2; exit 1; }

if diff -r -q -x .cargo-ok "$upstream" "$VENDORED" >/dev/null 2>&1; then
    echo "  third_party/qmetaobject is qmetaobject $version + qmetaobject.patch"
    echo "  vendored-source check passed"
    exit 0
fi

echo "FAIL: third_party/qmetaobject is not upstream $version plus qmetaobject.patch:" >&2
diff -r -q -x .cargo-ok "$upstream" "$VENDORED" >&2 || true
echo "Either revert the stray edit, or fold it into third_party/qmetaobject.patch." >&2
exit 1
