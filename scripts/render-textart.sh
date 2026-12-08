#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

QMLSCENE=${QMLSCENE:-$(command -v qmlscene || true)}
if [[ -z "$QMLSCENE" ]] || [[ ! -x "$QMLSCENE" ]]; then
    echo "qmlscene not found. Install qtdeclarative5-dev-tools (Debian) or set QMLSCENE." >&2
    exit 1
fi

sets=()
keys=()
if [[ $# -eq 0 ]]; then
    sets=(onboarding cover)
fi
for arg in "$@"; do
    case "$arg" in
        onboarding) sets+=(onboarding) ;;
        cover) sets+=(cover) ;;
        cover:*)
            sets+=(cover)
            IFS=',' read -r -a wanted <<< "${arg#cover:}"
            for key in "${wanted[@]}"; do
                [[ "$key" =~ ^([1-9][0-9]?|99\+|none)$ ]] \
                    || { echo "cover key '$key' is not 1..99, 99+ or none" >&2; exit 1; }
                keys+=("$key")
            done ;;
        *) echo "unknown set '$arg'; expected onboarding, cover or cover:KEY,..." >&2; exit 1 ;;
    esac
done
full_cover=0
if [[ " ${sets[*]} " == *" cover "* ]] && [[ ${#keys[@]} -eq 0 ]]; then
    full_cover=1
fi

FONT_DIR=${VUO_FONT_DIR:-"$ROOT/.fonts"}
DIGITS="$FONT_DIR/FiraSans-ExtraBold.ttf"
TLS_ONLY=(--proto '=https' --proto-redir '=https')
if [[ ! -f "$DIGITS" ]]; then
    echo "== fetching Fira Sans ExtraBold (SIL OFL) into $FONT_DIR =="
    mkdir -p "$FONT_DIR"
    css=$(curl -sSfL "${TLS_ONLY[@]}" \
        "https://fonts.googleapis.com/css2?family=Fira+Sans:wght@800&display=swap") || {
        echo "could not reach Google Fonts; set VUO_FONT_DIR to a directory holding FiraSans-ExtraBold.ttf." >&2
        exit 1; }
    url=$(grep -oE "https://fonts.gstatic.com/[^)]*" <<< "$css" | head -1)
    [[ -n "$url" ]] || { echo "the font CSS named no file" >&2; exit 1; }
    curl -sSfL "${TLS_ONLY[@]}" "$url" -o "$DIGITS"
fi

FILLER="$FONT_DIR/SailSansPro-Light.ttf"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp tools/textart/*.qml "$work/"
cp "$DIGITS" "$work/FiraSans-ExtraBold.ttf"
if [[ -f "$FILLER" ]]; then
    cp "$FILLER" "$work/SailSansPro-Light.ttf"
else
    echo "  no $FILLER: the filler is set in the host's default sans" >&2
fi
mkdir -p "$work/cover"
{
    printf 'var sets = ['
    sep=""
    for s in "${sets[@]}"; do printf '%s"%s"' "$sep" "$s"; sep=", "; done
    printf '];\nvar keys = ['
    sep=""
    for k in "${keys[@]}"; do printf '%s"%s"' "$sep" "$k"; sep=", "; done
    printf '];\n'
} > "$work/selection.js"

echo "== painting the masters (${sets[*]}${keys[*]:+: ${keys[*]}}) =="
if command -v xvfb-run >/dev/null 2>&1 && [[ -z "${DISPLAY:-}" ]]; then
    ( cd "$work" && xvfb-run -a -s "-screen 0 1400x1000x24" \
        env QT_QPA_PLATFORM=xcb "$QMLSCENE" -I "$ROOT/qml-stubs" render.qml )
elif [[ -n "${DISPLAY:-}" ]]; then
    ( cd "$work" && QT_QPA_PLATFORM=xcb "$QMLSCENE" -I "$ROOT/qml-stubs" render.qml )
else
    echo "no DISPLAY and no xvfb-run: install xvfb, or run this on a desktop." >&2
    exit 1
fi | tee "$work/painted.log"

if grep -q "^qml: OVERLAPS" "$work/painted.log"; then
    if grep "^qml: OVERLAPS" "$work/painted.log" | grep -qv " 0$"; then
        echo "FAIL: the painter drew over itself:" >&2
        grep "^qml: OVERLAPS" "$work/painted.log" | grep -v " 0$" >&2
        exit 1
    fi
    echo "  no master draws over itself"
else
    echo "FAIL: the painter reported no overlap count; did render.qml change?" >&2
    exit 1
fi

echo "== reducing them to masks =="
mkdir -p qml/art
shopt -s nullglob
painted=("$work"/*.png "$work"/cover/*.png)
if [[ ${#painted[@]} -eq 0 ]]; then
    echo "the painter wrote nothing; see the output above." >&2
    exit 1
fi
if [[ $full_cover -eq 1 ]]; then
    rm -f qml/art/cover/*.png
fi
mkdir -p qml/art/cover
for png in "${painted[@]}"; do
    rel=${png#"$work"/}
    scripts/png-mask.py "$png" "qml/art/$rel"
done
echo "  masks are in qml/art/; commit them."
