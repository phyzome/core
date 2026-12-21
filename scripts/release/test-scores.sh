#!/bin/sh
# The self-check every release binary must pass on the machine that built it:
# the stem cache on the short test score `ensemble` (a cold print stores every
# layer, a warm print reuses every layer, both equal an uncached print, verify
# mode agrees, the engine is identified), then two uncached prints of each of
# the five test scores (tests/scores), which must be identical, with their
# hashes. Used by scripts/release/build.sh.
#
#   scripts/release/test-scores.sh BINARY SCORES_DIR OUT_DIR
#
# Writes OUT_DIR/test-scores.txt (one "ok"/"FAIL" line per check) and
# OUT_DIR/reference-hashes.txt. Exit 1 if any check failed.
set -eu

SCORES='ensemble analog motion hot memory'

[ $# -eq 3 ] || {
    echo "usage: $0 BINARY SCORES_DIR OUT_DIR" >&2
    exit 2
}
bin=$1
scores=$2
out=$3
case $bin in /*) ;; *) bin=$(pwd)/$bin ;; esac
case $scores in /*) ;; *) scores=$(pwd)/$scores ;; esac
mkdir -p "$out"
report=$out/test-scores.txt
hashes=$out/reference-hashes.txt
: >"$report"
failures=0
work=$(mktemp -d "${TMPDIR:-/tmp}/phyzome-scores.XXXXXX")
trap 'rm -rf "$work"' EXIT

record() {
    printf '%s\n' "$*" >>"$report"
    printf 'test-scores: %s\n' "$*"
}

failed() {
    failures=$((failures + 1))
    record "FAIL $*"
}

sha256() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d ' ' -f 1
}

now() {
    perl -MTime::HiRes=time -e 'printf "%.3f\n", time' 2>/dev/null || date +%s
}

# Every file of two prints is identical.
same_prints() {
    for path in "$1"/.phyzome-export "$1"/mix.wav "$1"/song.mid "$1"/stems/*.wav; do
        cmp -s "$path" "$2/${path#"$1"/}" || return 1
    done
    return 0
}

cache_check() {
    check=$work/check
    cache=$check/cache
    mkdir -p "$check"
    mkdir -m 700 "$cache"
    if ! (
        cd "$check" &&
            cp "$scores/ensemble.json" ensemble.json &&
            start=$(now) &&
            PHYZOME_CACHE_DIR=$cache PHYZOME_CACHE_LOG=1 "$bin" render ensemble.json cold >/dev/null 2>cold.log &&
            middle=$(now) &&
            PHYZOME_CACHE_DIR=$cache PHYZOME_CACHE_LOG=1 "$bin" render ensemble.json warm >/dev/null 2>warm.log &&
            end=$(now) &&
            PHYZOME_CACHE=off "$bin" render ensemble.json uncached >/dev/null &&
            PHYZOME_CACHE_DIR=$cache PHYZOME_CACHE=verify PHYZOME_CACHE_LOG=1 "$bin" render ensemble.json verified >/dev/null 2>verify.log &&
            printf '%s %s\n' "$(awk -v a="$start" -v b="$middle" 'BEGIN { printf "%.3f", b - a }')" \
                "$(awk -v a="$middle" -v b="$end" 'BEGIN { printf "%.3f", b - a }')" >"$check/times"
    ); then
        failed "cache check: a render failed"
        return 0
    fi
    read -r cold warm <"$check/times"
    if grep -q -e '"result":"uncached"' -e 'cannot identify the engine' "$check/cold.log" "$check/warm.log"; then
        failed "cache check: the engine could not be identified: $(cat "$check/cold.log")"
        return 0
    fi
    if grep -q '"result":"miss"' "$check/cold.log" &&
        grep -q '"result":"hit"' "$check/warm.log" &&
        ! grep -q -e '"result":"miss"' -e '"result":"rejected"' "$check/warm.log"; then
        record "ok   cold print stored every layer, warm print reused every layer"
    else
        failed "cache check: warm print did not reuse every layer: $(cat "$check/warm.log")"
    fi
    if awk -v c="$cold" -v w="$warm" 'BEGIN { exit !(w < c) }'; then
        record "ok   warm print ${warm} s, faster than cold print ${cold} s"
    else
        failed "warm print ${warm} s is not faster than cold print ${cold} s"
    fi
    if same_prints "$check/cold" "$check/warm" && same_prints "$check/cold" "$check/uncached" &&
        same_prints "$check/cold" "$check/verified"; then
        record "ok   cold, warm, verified and uncached prints are identical bytes"
    else
        failed "cached and uncached prints differ"
    fi
    if grep -q '"verified":true' "$check/verify.log" && ! grep -q '"result":"miss"' "$check/verify.log"; then
        record "ok   PHYZOME_CACHE=verify re-synthesized every hit and agreed"
    else
        failed "verify mode: $(cat "$check/verify.log")"
    fi
    status=$(PHYZOME_CACHE_DIR=$cache "$bin" cache status || true)
    one=$(printf '%s\n' "$status" | sed -n 's/.*"engine":"\([0-9a-f]*\)".*/\1/p')
    two=$( (PHYZOME_CACHE_DIR=$cache "$bin" cache status || true) | sed -n 's/.*"engine":"\([0-9a-f]*\)".*/\1/p')
    if [ -n "$one" ] && [ "$one" = "$two" ] && printf '%s' "$status" | grep -q '"usable":true'; then
        record "ok   cache status: usable, engine $one, stable"
    else
        failed "cache status: $status (second engine: '$two')"
    fi
}

reference_hashes() {
    ref=$work/reference
    mkdir -p "$ref"
    version=$("$bin" --version | sed -n 's/.*"version":"\([^"]*\)".*/\1/p')
    {
        printf '# PHYZOME %s on %s, %s, glibc %s\n' "$version" "$(uname -m)" \
            "$(sed -n 's/^PRETTY_NAME="\(.*\)"$/\1/p' /etc/os-release 2>/dev/null || uname -sr)" \
            "$( (getconf GNU_LIBC_VERSION || true) 2>&1 | sed 's/^glibc //')"
        printf '# two uncached prints of each test score (tests/scores), identical to each other\n'
    } >"$hashes"
    for score in $SCORES; do
        if ! (
            cp "$scores/$score.json" "$ref/$score.json" &&
                PHYZOME_CACHE=off "$bin" render "$ref/$score.json" "$ref/$score-1" >/dev/null &&
                PHYZOME_CACHE=off "$bin" render "$ref/$score.json" "$ref/$score-2" >/dev/null
        ); then
            failed "$score: a print failed"
            continue
        fi
        if same_prints "$ref/$score-1" "$ref/$score-2"; then
            for path in "$ref/$score-1"/mix.wav "$ref/$score-1"/song.mid "$ref/$score-1"/stems/*.wav; do
                printf '%s  %s/%s\n' "$(sha256 "$path")" "$score" "${path#"$ref/$score-1"/}" >>"$hashes"
            done
            record "ok   $score: two prints identical, mix.wav $(sha256 "$ref/$score-1/mix.wav")"
        else
            failed "$score: two uncached prints differ"
        fi
    done
}

cache_check
reference_hashes
if [ "$failures" -ne 0 ]; then
    record "result: $failures check(s) failed"
    exit 1
fi
record "result: every check passed"
