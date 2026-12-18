#!/bin/sh
# Replays a recording kept in the repo, FILE.jsonl or FILE.jsonl.gz, to
# OUT (see .github/workflows/film.yml). Refuses a recording of another
# protocol or format than this ttymap records, so a film never lacks
# what was drawn over the map.
set -eu
rec=$1 out=$2
ttymap=${TTYMAP:-ttymap}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

case $rec in
*.gz) gzip -dc "$rec" >"$tmp/rec.jsonl" ;;
*) cp "$rec" "$tmp/rec.jsonl" ;;
esac

# The header this ttymap writes, from a recording of a moment with no
# config and no network.
(
    export XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data" \
        XDG_CACHE_HOME="$tmp/cache" XDG_STATE_HOME="$tmp/state" \
        ALL_PROXY=socks5h://127.0.0.1:1 HTTPS_PROXY=socks5h://127.0.0.1:1
    "$ttymap" --headless --listen "$tmp/sock" --record "$tmp/probe.jsonl" &
    for _ in $(seq 100); do [ -S "$tmp/sock" ] && break; sleep 0.1; done
    "$ttymap" ctl --socket "$tmp/sock" send '{"type":"Quit"}' >/dev/null
    wait
)

version() {
    v=$(head -n1 "$1" | sed -n 's/.*"ttymap_recording":\([0-9]*\).*/\1/p')
    [ -n "$v" ] || return 1
    f=$(head -n1 "$1" | sed -n 's/.*"format":\([0-9]*\).*/\1/p')
    echo "protocol $v, format ${f:-1}"
}
got=$(version "$tmp/rec.jsonl") || {
    echo "$rec is not a ttymap recording" >&2
    exit 1
}
want=$(version "$tmp/probe.jsonl")
if [ "$got" != "$want" ]; then
    echo "$rec was recorded at $got, and this ttymap records $want: record it again with this ttymap" >&2
    exit 1
fi

"$ttymap" replay "$tmp/rec.jsonl" -o "$out"
