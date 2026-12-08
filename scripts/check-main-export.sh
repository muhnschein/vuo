#!/usr/bin/env bash
set -euo pipefail

BIN="${1:?usage: check-main-export.sh <binary> [readelf]}"
READELF="${2:-readelf}"
[[ -r "$BIN" ]] || { echo "FAIL: $BIN is not readable" >&2; exit 1; }

if "$READELF" --wide --dyn-syms "$BIN" \
    | awk '$4 == "FUNC" && $5 == "GLOBAL" && $7 != "UND" && $8 == "main" { found = 1 } END { exit !found }'; then
    echo "  main exported in .dynsym (booster can start it)"
else
    echo "FAIL: $BIN does not export main in .dynsym." >&2
    echo "Harbour refuses it: \"Binary must export main() symbol for booster to work\"." >&2
    exit 1
fi
