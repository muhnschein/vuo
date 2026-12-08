#!/usr/bin/env bash
set -euo pipefail

VALIDATOR_REPO=https://github.com/sailfishos/sdk-harbour-rpmvalidator.git
VALIDATOR_REV=f4f085718c419cae10a1102f9e6b9894fcc25f29

RPM_FILE="${1:?usage: harbour-validate.sh <rpm>}"
[[ -r "$RPM_FILE" ]] || { echo "FAIL: $RPM_FILE is not readable" >&2; exit 1; }

for tool in git rpm rpm2cpio cpio file objdump readelf c++filt; do
    command -v "$tool" >/dev/null 2>&1 \
        || { echo "FAIL: $tool not installed; the validator needs it" >&2; exit 1; }
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

git -c advice.detachedHead=false init -q "$work/validator"
git -C "$work/validator" fetch -q --depth 1 "$VALIDATOR_REPO" "$VALIDATOR_REV"
git -C "$work/validator" -c advice.detachedHead=false checkout -q FETCH_HEAD
[[ "$(git -C "$work/validator" rev-parse HEAD)" = "$VALIDATOR_REV" ]] \
    || { echo "FAIL: fetched validator is not $VALIDATOR_REV" >&2; exit 1; }

echo "== Harbour validator ${VALIDATOR_REV:0:12} over $(basename "$RPM_FILE") =="
rc=0
bash "$work/validator/rpmvalidation.sh" -c -d1 -g "$work/validator" "$RPM_FILE" \
    | tee "$work/log" || rc=$?
if [[ "$rc" -ne 0 ]] || grep -q '^ERROR ' "$work/log"; then
    echo "FAIL: Harbour would reject $(basename "$RPM_FILE"):" >&2
    grep '^ERROR ' "$work/log" >&2 || true
    exit 1
fi
echo "  Harbour validator passed"
