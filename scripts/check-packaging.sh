#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
fail=0
note() { echo "  $*"; }
bad() { echo "FAIL: $*" >&2; fail=1; }

echo "== packaging checks =="

SPEC=rpm/harbour-vuo.spec
[[ -f "$SPEC" ]] || { bad "$SPEC is missing"; exit 1; }

spec_version=$(sed -n 's/^Version:[[:space:]]*//p' "$SPEC" | head -1)
cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [[ "$spec_version" != "$cargo_version" ]]; then
    bad "version drift: spec says $spec_version, Cargo.toml says $cargo_version"
else
    note "version $spec_version matches Cargo.toml"
fi

installed=$(
    sed 's/#.*//' "$SPEC" \
        | grep -oE 'install -D[m0-9 ]* +[^ ]+' \
        | awk '{print $NF}' \
        | grep -v '^%' \
        | sort -u
)
[[ -n "$installed" ]] || bad "no install lines found in $SPEC; check #2 would be vacuous"

if grep -qE '^Requires:[[:space:]]+libc\.so\.6\(GLIBC_2\.[0-9]+\)\(64bit\)$' rpm/harbour-vuo-cross.spec; then
    note "the cross spec requires a glibc version"
else
    bad "rpm/harbour-vuo-cross.spec requires no glibc version; an older phone would install a package that can't start"
fi

resolutions=$(sed -n 's/^for RES in \(.*\); do/\1/p' "$SPEC" | head -1)
checked=0
while IFS= read -r f; do
    [[ -n "$f" ]] || continue
    case "$f" in
        *'*'*) continue ;;
        *'{}'*) continue ;;
        *\$\{RES\}*)
            for res in $resolutions; do
                target=${f//\$\{RES\}/$res}
                checked=$((checked + 1))
                [[ -e "$target" ]] || bad "the spec installs $target, which does not exist"
            done
            continue
            ;;
        *) ;;
    esac
    checked=$((checked + 1))
    [[ -e "$f" ]] || bad "the spec installs $f, which does not exist"
done <<< "$installed"

for f in harbour-vuo.desktop qml/harbour-vuo.qml LICENSE; do
    checked=$((checked + 1))
    [[ -e "$f" ]] || bad "the spec installs $f, which does not exist"
done

[[ "$checked" -ge 7 ]] || bad "check #2 only examined $checked files; the spec parse must have failed"
note "every file the spec installs is present ($checked checked, derived from the spec)"

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate harbour-vuo.desktop || bad "harbour-vuo.desktop failed validation"
    note "desktop entry validates"
else
    note "desktop-file-validate not installed; skipping (CI installs it)"
fi

build_line=$(
    sed 's/#.*//' "$SPEC" \
        | sed -e :a -e '/\\$/N; s/\\\n//; ta' \
        | grep -E '(^|[^[:alnum:]_])cargo build' \
        | head -1
)
if [[ -z "$build_line" ]]; then
    bad "the spec has no cargo build line"
else
    case "$build_line" in
        *"--bin harbour-vuo"*) : ;;
        *) bad "the cargo build line must pass --bin harbour-vuo; default-members would otherwise build nothing" ;;
    esac
    case "$build_line" in
        *"--features sailfishapp"*) : ;;
        *) bad "the cargo build line must pass --features sailfishapp for the device entry point" ;;
    esac
    note "the spec builds the right binary with the right features"
fi

missing_qm=""
drifted=""
reference=$(grep -c "<message" translations/harbour-vuo-en.ts 2>/dev/null || echo 0)
if [[ "$reference" -eq 0 ]]; then
    bad "translations/harbour-vuo-en.ts is missing; it is the reference catalogue"
else
    for ts in translations/*.ts; do
        [[ -f "${ts%.ts}.qm" ]] || missing_qm="$missing_qm ${ts##*/}"
        n=$(grep -c "<message" "$ts")
        [[ "$n" -eq "$reference" ]] || drifted="$drifted ${ts##*/}($n)"
    done
    [[ -z "$missing_qm" ]] || bad "no compiled .qm for:$missing_qm -- run make translations"
    [[ -z "$drifted" ]] || bad "these catalogues disagree with English ($reference messages):$drifted -- run make translations"
    if [[ -z "$missing_qm" ]] && [[ -z "$drifted" ]]; then
        catalogues=(translations/*.ts)
        note "${#catalogues[@]} translations, all compiled and all carrying $reference messages"
    fi
fi

[[ -f Cargo.lock ]] || bad "Cargo.lock must be committed for reproducible offline builds"
note "Cargo.lock is present"

CROSS_SPEC=rpm/harbour-vuo-cross.spec
for m in 'use_source_date_epoch_as_buildtime 1' 'clamp_mtime_to_source_date_epoch 1' '_buildhost [a-z]'; do
    grep -Eq "^%define $m" "$CROSS_SPEC" ||
        bad "$CROSS_SPEC must %define $m: else build time or host lands in the RPM"
done
CF=rpm/Containerfile
grep -Eq '^FROM [^ ]+@sha256:[0-9a-f]{64}$' "$CF" ||
    bad "$CF: base image must be pinned by digest"
[[ "$(grep -c '^FROM ' "$CF")" -eq 1 ]] || bad "$CF: one FROM, pinned; a second escapes the check above"
if ! grep -qF "snapshot.ubuntu.com/ubuntu/\${SNAPSHOT}/" "$CF" ||
    ! grep -Eq '^ARG SNAPSHOT=[0-9]{8}T[0-9]{6}Z$' "$CF"; then
    bad "$CF: apt must come from snapshot.ubuntu.com at a fixed SNAPSHOT"
fi
if ! grep -Eq '^ARG RUSTUP_SHA256=[0-9a-f]{64}$' "$CF" || ! grep -q 'sha256sum -c' "$CF"; then
    bad "$CF: rustup-init must be checked against RUSTUP_SHA256"
fi
bad_pins=$(grep -Ev '^(#|$)' rpm/sdk-images | grep -Ev '^[0-9]+(\.[0-9]+){3} sha256:[0-9a-f]{64}$' || true)
[[ -z "$bad_pins" ]] || bad "rpm/sdk-images: not 'VERSION sha256:DIGEST': $bad_pins"
RPM_YML=.github/workflows/rpm.yml
grep -Eq '^ +run: .*scripts/build-in-container.sh' "$RPM_YML" ||
    bad "$RPM_YML must build with scripts/build-in-container.sh, the recipe releases are verified with"
grep -Eq '^    needs: \[rpm, reproduce\]$' "$RPM_YML" ||
    bad "$RPM_YML: compare job must need rpm and reproduce; else nothing compares them"
grep -Eq '^    needs: \[plan, rpm, compare\]$' "$RPM_YML" ||
    bad "$RPM_YML: release job must need compare; else an unreproduced RPM ships"
note "release build pins held: rpm dates, build host, base image, apt snapshot, rustup, SDK digests"

if [[ "$fail" -ne 0 ]]; then
    echo "packaging checks FAILED" >&2
    exit 1
fi
echo "  packaging checks passed"
