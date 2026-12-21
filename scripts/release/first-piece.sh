#!/bin/sh
# The README's "A first piece in five minutes", run as written with the
# installed `phyzome` on PATH, then its score printed four more times: twice
# with the cache off, then cold and warm with a new cache. Every print must
# be identical bytes (mix, stems, MIDI, export manifest), the cold print must
# store every layer and the warm one reuse every layer. Used by
# scripts/release/try-install.sh in the release workflow.
#
#   scripts/release/first-piece.sh README.md REPORT
#
# Run it with a throwaway HOME: the README's block makes its folder there.
set -eu

[ $# -eq 2 ] || {
    echo "usage: $0 README.md REPORT" >&2
    exit 2
}
readme=$1
report=$2
failures=0

record() {
    printf '%s\n' "$*" >>"$report"
    printf 'first-piece: %s\n' "$*"
}

failed() {
    failures=$((failures + 1))
    record "FAIL $*"
}

sha256() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d ' ' -f 1
}

same_prints() {
    for path in "$1"/.phyzome-export "$1"/mix.wav "$1"/song.mid "$1"/stems/*.wav; do
        cmp -s "$path" "$2/${path#"$1"/}" || return 1
    done
    return 0
}

# The first ```sh block after the heading, exactly as the README prints it.
block=$(awk '
    /^## A first piece in five minutes$/ { inside = 1; next }
    inside && /^## / { exit }
    inside && !fence && /^```sh$/ { fence = 1; next }
    fence && /^```$/ { exit }
    fence { print }
' "$readme")
[ -n "$block" ] || {
    record "FAIL the README has no first-piece block"
    exit 1
}
log=$(mktemp "${TMPDIR:-/tmp}/phyzome-first-piece.XXXXXX")
if ! printf 'set -e\n%s\n' "$block" | sh >"$log" 2>&1; then
    sed -n '1,40p' "$log" >&2
    record "FAIL the README's first piece did not run to the end"
    rm -f "$log"
    exit 1
fi
# The block's first command prints the new folder's name.
folder=$(sed -n '1p' "$log")
rm -f "$log"
case $folder in
    "$HOME"/phyzome-first.*) ;;
    *)
        record "FAIL the first piece's folder is not where the README says: $folder"
        exit 1
        ;;
esac
for file in song.json first-bars.wav first-piece.wav; do
    [ -s "$folder/$file" ] || failed "the README's first piece did not write $file"
done
for file in mix.wav song.mid diagnose.json; do
    [ -s "$folder/first-render/$file" ] || failed "the README's first piece did not write its render's $file"
done
record "ok   the README's first piece ran as written; first-piece.wav $(sha256 "$folder/first-piece.wav")"

cd "$folder"
cache=$folder/cache
mkdir -m 700 "$cache"
if PHYZOME_CACHE=off phyzome render song.json off-1 >/dev/null &&
    PHYZOME_CACHE=off phyzome render song.json off-2 >/dev/null &&
    PHYZOME_CACHE_DIR=$cache PHYZOME_CACHE_LOG=1 phyzome render song.json cold >/dev/null 2>cold.log &&
    PHYZOME_CACHE_DIR=$cache PHYZOME_CACHE_LOG=1 phyzome render song.json warm >/dev/null 2>warm.log; then
    if same_prints off-1 off-2; then
        record "ok   two prints with the cache off are identical, mix.wav $(sha256 off-1/mix.wav)"
    else
        failed "two prints with the cache off differ"
    fi
    if same_prints off-1 cold && same_prints off-1 warm; then
        record "ok   the cold and the warm print equal the uncached one"
    else
        failed "a cached print differs from the uncached one"
    fi
    if grep -q '"result":"miss"' cold.log && grep -q '"result":"hit"' warm.log &&
        ! grep -q -e '"result":"miss"' -e '"result":"rejected"' warm.log &&
        ! grep -q -e '"result":"uncached"' -e 'cannot identify the engine' cold.log warm.log; then
        record "ok   cold print stored every layer, warm print reused every layer"
    else
        failed "cache: cold $(tr '\n' ' ' <cold.log); warm $(tr '\n' ' ' <warm.log)"
    fi
else
    failed "a print of the first piece failed"
fi
if [ "$failures" -ne 0 ]; then
    exit 1
fi
