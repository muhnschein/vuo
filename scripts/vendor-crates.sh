#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

command -v cargo >/dev/null || { echo "cargo not found" >&2; exit 127; }

echo "== vendoring crate sources =="
cargo vendor --locked --versioned-dirs rpm/vendor > rpm/vendor.toml

echo "== compressing =="
tar -C rpm -cJf rpm/vendor.tar.xz vendor
rm -rf rpm/vendor

echo
echo "wrote rpm/vendor.tar.xz ($(du -h rpm/vendor.tar.xz | cut -f1))"
echo "wrote rpm/vendor.toml"
echo
echo "Build offline with:  sfdk build -- --with vendor"
