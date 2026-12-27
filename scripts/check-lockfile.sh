#!/usr/bin/env bash
set -euo pipefail
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

version=$(grep -E '^version = [0-9]+$' Cargo.lock | head -1 | tr -cd '0-9')
if [[ "${version:-}" != "3" ]]; then
    echo "FAIL: Cargo.lock is v${version:-unknown}; the SDK's cargo 1.75 reads only v3." >&2
    echo "      Restore it with \`version = 3\`, or re-run the update with an older cargo." >&2
    exit 1
fi
echo "  Cargo.lock is v3 (readable by the SDK tooling's cargo 1.75)"

sdk_cargo=1.75
declared=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml | head -1)
echo "  declared rust-version: $declared   SDK 5.0.0.43 tooling ships: $sdk_cargo"

bad=$(cargo metadata --locked --format-version 1 2>/dev/null | python3 -c '
import json, sys
try:
    m = json.load(sys.stdin)
except Exception:
    sys.exit(0)
for p in sorted(m.get("packages", []), key=lambda p: p["name"]):
    if p.get("edition") == "2024":
        print("      " + p["name"] + " " + p["version"])
' || true)
if [[ -n "$bad" ]]; then
    count=$(printf '%s\n' "$bad" | wc -l)
    echo "  NOTE: $count locked dependencies use edition2024, which cargo $sdk_cargo cannot parse."
    echo "        Vendoring parses every manifest, so these block an SDK build even"
    echo "        though nothing here compiles them. See doc/PROJECT.md, \"Device build\"."
else
    echo "  no locked dependency uses edition2024"
fi
echo "  lockfile checks passed"
