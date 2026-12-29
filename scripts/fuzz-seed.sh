#!/bin/sh
set -eu

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
fuzz="$root/crates/vuo-core/fuzz"

for target in "$@"; do
    seeds="$fuzz/seeds/$target"
    corpus="$fuzz/corpus/$target"
    if [ ! -d "$seeds" ]; then
        echo "no seeds for target '$target' at $seeds" >&2
        exit 1
    fi
    mkdir -p "$corpus"
    cp -n "$seeds"/* "$corpus"/ 2>/dev/null || true
    echo "seeded $target: $(find "$corpus" -type f | wc -l | tr -d ' ') corpus files"
done
