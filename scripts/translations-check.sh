#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

LUPDATE="${LUPDATE:-lupdate}"
LRELEASE="${LRELEASE:-lrelease}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cp translations/*.ts "$work/"
"$LUPDATE" -silent -locations none -no-obsolete qml -ts "$work"/*.ts
status=0
for catalogue in translations/*.ts; do
    diff -u "$catalogue" "$work/${catalogue##*/}" || status=1
done
if [[ "$status" -ne 0 ]]; then
    echo "translations-check: catalogues out of date: run make translations" >&2
    exit 1
fi

for catalogue in "$work"/*.ts; do
    name="${catalogue##*/}"
    if ! out="$("$LRELEASE" -idbased -silent "$catalogue" -qm "${catalogue%.ts}.qm" 2>&1)" || [[ -n "$out" ]]; then
        echo "$name: $out" >&2
        status=1
    elif ! cmp -s "${catalogue%.ts}.qm" "translations/${name%.ts}.qm"; then
        echo "translations/${name%.ts}.qm is not lrelease -idbased output of its catalogue" >&2
        status=1
    fi
done
if [[ "$status" -ne 0 ]]; then
    echo "translations-check: compile fails, warns or differs from committed .qm: run make translations" >&2
    exit 1
fi
catalogues=(translations/*.ts)
echo "translations-check: ${#catalogues[@]} catalogues current and compiled"
