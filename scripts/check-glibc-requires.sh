#!/usr/bin/env bash
set -euo pipefail

BIN="${1:?usage: check-glibc-requires.sh <binary> <spec> [readelf]}"
SPEC="${2:?usage: check-glibc-requires.sh <binary> <spec> [readelf]}"
READELF="${3:-readelf}"
[[ -r "$BIN" ]] || { echo "FAIL: $BIN is not readable" >&2; exit 1; }
[[ -r "$SPEC" ]] || { echo "FAIL: $SPEC is not readable" >&2; exit 1; }

needs=$("$READELF" --version-info "$BIN" | grep -oE 'GLIBC_2\.[0-9]+' | sort -uV | tail -1)
requires=$(sed -nE 's/^Requires:[[:space:]]+libc\.so\.6\((GLIBC_2\.[0-9]+)\)\(64bit\)$/\1/p' "$SPEC")

if [[ "$needs" = "$requires" ]]; then
    echo "  the package requires the glibc its binary needs ($needs)"
else
    echo "FAIL: $BIN needs $needs, $SPEC requires ${requires:-no glibc version}." >&2
    echo "Set 'Requires: libc.so.6($needs)(64bit)' in $SPEC." >&2
    exit 1
fi
