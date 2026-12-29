#!/usr/bin/env bash
set -euo pipefail

sources_dir=$(printenv APT_SOURCES_DIR || true)
if [[ -z "$sources_dir" ]]; then
    sources_dir=/etc/apt/sources.list.d
fi
sources_list=$(printenv APT_SOURCES_LIST || true)
if [[ -z "$sources_list" ]]; then
    sources_list=/etc/apt/sources.list
fi
mirror_list=$(printenv APT_MIRROR_LIST || true)
if [[ -z "$mirror_list" ]]; then
    mirror_list=/etc/apt/apt-mirrors.txt
fi
os_release=$(printenv APT_OS_RELEASE || true)
if [[ -z "$os_release" ]]; then
    os_release=/etc/os-release
fi
apt_stub=$(printenv APT_GET || true)
first_try=$(printenv APT_FIRST_TRY_SECONDS || true)
if [[ -z "$first_try" ]]; then
    first_try=240
fi
curl_cmd=$(printenv APT_CURL || true)
if [[ -z "$curl_cmd" ]]; then
    curl_cmd=curl
fi
extra_mirrors=(https://mirrors.edge.kernel.org/ubuntu/)
probe_seconds=5

prune_only=0
if [[ "$#" -ge 1 ]] && [[ "$1" = "--prune-only" ]]; then
    prune_only=1
    shift
fi

drop() {
    local list=$1
    if [[ -w "$(dirname -- "$list")" ]]; then
        rm -f "$list"
    else
        sudo rm -f "$list"
    fi
}

write_file() {
    local file=$1
    if [[ -w "$(dirname -- "$file")" ]]; then
        cat >"$file"
    else
        sudo tee "$file" >/dev/null
    fi
}

ubuntu_url='://[^[:space:]]*\.ubuntu\.com'

serves_ubuntu() {
    local list=$1 text mirrors
    text=$(grep -vE '^[[:space:]]*#' "$list") || return 1
    grep -qE "$ubuntu_url" <<<"$text" && return 0
    while read -r mirrors; do
        [[ -f "$mirrors" ]] && grep -qE "$ubuntu_url" "$mirrors" && return 0
    done < <(grep -oE 'mirror\+file:[^[:space:]]+' <<<"$text" | sed 's#^mirror+file:##')
    return 1
}

archive_listed() {
    local list
    for list in "$sources_list" "$sources_dir"/*.list "$sources_dir"/*.sources; do
        [[ -f "$list" ]] && serves_ubuntu "$list" && return 0
    done
    return 1
}

list_archive() {
    local codename uri=http://archive.ubuntu.com/ubuntu/
    codename=$(sed -nE "s/^VERSION_CODENAME=[\"']?([^\"']*)[\"']?\$/\1/p" "$os_release")
    : "${codename:?apt-install: no VERSION_CODENAME in $os_release}"
    if [[ -f "$mirror_list" ]] && grep -qE "$ubuntu_url" "$mirror_list"; then
        uri="mirror+file:$mirror_list"
    fi
    if [[ ! -d "$sources_dir" ]]; then
        mkdir -p "$sources_dir" 2>/dev/null || sudo mkdir -p "$sources_dir"
    fi
    printf '%s\n' 'Types: deb' "URIs: $uri" \
        "Suites: $codename $codename-updates $codename-backports $codename-security" \
        'Components: main universe restricted multiverse' \
        'Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg' |
        write_file "$sources_dir/ubuntu.sources"
    echo "apt-install: no list names Ubuntu's archive; ubuntu.sources now does, through $uri"
    return 0
}

if [[ -d "$sources_dir" ]]; then
    for list in "$sources_dir"/*; do
        [[ -f "$list" ]] || continue
        case "$list" in
            *.list|*.sources) ;;
            *) continue ;;
        esac
        if serves_ubuntu "$list"; then
            echo "apt-install: keeping $(basename -- "$list")"
            continue
        fi
        echo "apt-install: dropping $(basename -- "$list")"
        drop "$list"
    done
fi

archive_listed || list_archive

if [[ "$prune_only" -eq 1 ]]; then
    exit 0
fi

if [[ "$#" -eq 0 ]]; then
    echo "apt-install: no packages named" >&2
    exit 1
fi

apt_get() {
    local options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30
        -o Acquire::https::Timeout=30)
    local cap=() flag=${1-} seconds=${2-}
    if [[ "$flag" = --within ]]; then
        cap=(timeout "$seconds")
        shift 2
    fi
    if [[ -n "$apt_stub" ]]; then
        "${cap[@]}" "$apt_stub" "${options[@]}" "$@"
    else
        sudo "${cap[@]}" apt-get "${options[@]}" "$@"
    fi
    return $?
}

use_main_archive() {
    local list mirror='://[a-z0-9.-]+\.archive\.ubuntu\.com'
    local rewrite="s#$mirror#://archive.ubuntu.com#g"
    for list in "$sources_list" "$sources_dir"/*.list "$sources_dir"/*.sources; do
        [[ -f "$list" ]] || continue
        grep -qE "$mirror" "$list" || continue
        echo "apt-install: $(basename -- "$list") now uses archive.ubuntu.com"
        if [[ -w "$list" ]]; then
            sed -i -E "$rewrite" "$list"
        else
            sudo sed -i -E "$rewrite" "$list"
        fi
    done
}

write_mirrors() {
    local url priority=0 text=''
    for url in "$@"; do
        priority=$((priority + 1))
        text+=$(printf '%s\tpriority:%d' "$url" "$priority")$'\n'
    done
    if [[ -w "$mirror_list" ]]; then
        printf '%s' "$text" >"$mirror_list"
    else
        printf '%s' "$text" | sudo tee "$mirror_list" >/dev/null
    fi
    return 0
}

mirrors=()
security=()
read_mirrors() {
    local url rest
    mirrors=()
    security=()
    while read -r url rest; do
        case "$url" in
            '' | '#'*) continue ;;
            *://security.ubuntu.com/*) security+=("$url") ;;
            *) mirrors+=("$url") ;;
        esac
    done <"$mirror_list"
    return 0
}

probe() {
    local url=$1 out code size seconds
    out=$("$curl_cmd" -sS -o /dev/null -r 0-2097151 --max-time "$probe_seconds" \
        -w '%{http_code} %{size_download} %{time_total}' "$url" 2>/dev/null) || true
    read -r code size seconds <<<"$out"
    case "$code" in
        200 | 206) ;;
        *)
            echo 0
            return 0
            ;;
    esac
    awk -v size="$size" -v seconds="$seconds" \
        'BEGIN { if (seconds > 0) printf "%d\n", size / seconds; else print 0 }'
    return 0
}

fastest_mirror_first() {
    [[ -f "$mirror_list" ]] || return 0
    local pool
    pool=$(apt_get install -y -qq --print-uris "$@" | sort -k3,3n | tail -n 1 |
        sed -nE "s#^'[^']*/(pool/[^']*)'.*#\1#p") || true
    if [[ -z "$pool" ]]; then
        echo "apt-install: no deb to time mirrors on; mirror list as it was"
        return 0
    fi
    read_mirrors
    local url known
    for url in "${extra_mirrors[@]}"; do
        for known in "${mirrors[@]}"; do
            [[ "$known" = "$url" ]] && continue 2
        done
        mirrors+=("$url")
    done
    local rate ranked=''
    for url in "${mirrors[@]}"; do
        rate=$(probe "$url$pool")
        echo "apt-install: $url $((rate / 1024)) kB/s"
        ranked+="$rate $url"$'\n'
    done
    ranked=$(printf '%s' "$ranked" | sort -s -k1,1nr)
    if [[ "${ranked%% *}" -eq 0 ]]; then
        echo "apt-install: no mirror answered; mirror list as it was"
        return 0
    fi
    mapfile -t mirrors < <(printf '%s\n' "$ranked" | cut -d' ' -f2)
    write_mirrors "${mirrors[@]}" "${security[@]}"
    echo "apt-install: debs from ${mirrors[0]} first"
    return 0
}

next_mirror_first() {
    [[ -f "$mirror_list" ]] || return 0
    read_mirrors
    [[ "${#mirrors[@]}" -ge 2 ]] || return 0
    write_mirrors "${mirrors[@]:1}" "${security[@]}" "${mirrors[0]}"
    echo "apt-install: debs from ${mirrors[1]} first, ${mirrors[0]} last"
    return 0
}

if apt_get --within "$first_try" update &&
    fastest_mirror_first "$@" &&
    apt_get --within "$first_try" install -y --download-only "$@"; then
    apt_get install -y "$@"
    exit 0
fi
echo "apt-install: mirror failed or slower than ${first_try} s; once more from the next" >&2
next_mirror_first
use_main_archive
apt_get update
apt_get install -y "$@"
