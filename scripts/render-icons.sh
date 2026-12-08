#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

SVG=icons/harbour-vuo.svg
[[ -f "$SVG" ]] || { echo "no $SVG" >&2; exit 1; }
command -v rsvg-convert >/dev/null || {
    echo "rsvg-convert is missing (apt: librsvg2-bin, brew: librsvg)" >&2
    exit 1
}

for size in 86 108 128 172; do
    out="icons/${size}x${size}/harbour-vuo.png"
    mkdir -p "$(dirname "$out")"
    rsvg-convert -w "$size" -h "$size" -f png -o "$out" "$SVG"
    echo "  $out"
done
echo "  four icon sizes rendered from $SVG"
