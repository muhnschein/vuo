#!/usr/bin/env bash
set -euo pipefail

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
script="$root/scripts/verify-release.sh"
status=0

help=$("$script" --help 2>&1) && rc=0 || rc=$?
if [[ "$rc" -eq 3 ]]; then
    echo "selftest: ok   --help exits 3, checks nothing"
else
    echo "selftest: FAIL --help exits $rc, wanted 3" >&2
    status=1
fi

options=$(sed -n 's/^        \(-.*\)) .*/\1/p' "$script" | grep -oE -- '--[a-z-]+' | sort -u)
[[ -n "$options" ]] || { echo "selftest: FAIL no options read from $script" >&2; exit 1; }
for option in $options; do
    [[ "$option" != --help ]] || continue
    if grep -qE -- "^  (--[a-z]+, )?$option( |,)" <<<"$help"; then
        echo "selftest: ok   --help explains $option"
    else
        echo "selftest: FAIL --help does not explain $option" >&2
        status=1
    fi
done

if grep -qE 'usage\(\)|<<|sed -n' <<<"$help"; then
    echo "selftest: FAIL --help prints the script's own source" >&2
    status=1
else
    echo "selftest: ok   --help prints no source"
fi

exit "$status"
