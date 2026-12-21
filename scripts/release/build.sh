#!/bin/sh
# Build the release binary of this checkout for the machine it runs on, test
# it and check it. Used by the release workflow (.github/workflows/release.yml)
# and runnable by hand; see docs/releasing.md.
#
#   scripts/release/build.sh OUT_DIR
#
# Builds the commit that is checked out (tracked files must be unchanged) with
# `cargo build --release --locked`, with this machine's paths remapped out of
# the binary, then runs `cargo test --release --locked`, the platform checks
# (Linux: the newest glibc symbol version needed is 2.34 or lower; macOS: an
# arm64 executable for macOS 11.0 that links only system libraries), a scan of
# the binary for this machine's paths, and the test scores' self-check
# (scripts/release/test-scores.sh).
#
# Writes into OUT_DIR: phyzome-<version>-<target>, its .sha256 line, REQUIRES
# (Linux), report.txt, test.log, test-scores.txt and reference-hashes.txt.
# Exit 1 if any check failed. Nothing is published and nothing leaves the
# machine.
set -eu

GLIBC_MAJOR=2
GLIBC_MINOR=34
MACOS_MIN=11.0

[ $# -eq 1 ] || {
    echo "usage: $0 OUT_DIR" >&2
    exit 2
}
src=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
report=$out/report.txt
: >"$report"
failures=0

say() { printf 'build: %s\n' "$*"; }
record() {
    printf '%s\n' "$*" >>"$report"
    say "$*"
}
failed() {
    failures=$((failures + 1))
    record "FAIL $*"
}
die() {
    record "FAIL $*"
    exit 1
}
sha256() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d ' ' -f 1
}

cd "$src"
for tool in cargo rustc git file strings awk; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is required"
done
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files differ from the commit: a release is built from a commit"
[ ! -e .cargo ] || die "the checkout carries a .cargo directory: refusing build settings from the tree"
commit=$(git rev-parse HEAD)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
target=$(rustc -vV | sed -n 's/^host: //p')
case $target in
    x86_64-unknown-linux-gnu | aarch64-apple-darwin) ;;
    *) die "no release is made for $target" ;;
esac
name=phyzome-$version-$target

record "PHYZOME release build"
record "version: $version"
record "commit: $commit"
record "target: $target"
record "system: $(uname -sr) $(uname -m)"
record "rustc: $(rustc --version)"
record "cargo: $(cargo --version)"

# Nothing from the caller's environment steers the build, and the machine's
# own paths stay out of panic messages.
unset RUSTFLAGS RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_INCREMENTAL RUSTDOCFLAGS CARGO_BUILD_TARGET
cargo_home=${CARGO_HOME:-$HOME/.cargo}
rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
sep=$(printf '\037')
CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$src=/build/phyzome-$version$sep--remap-path-prefix=$cargo_home=/cargo$sep--remap-path-prefix=$rustup_home=/rustup"
CARGO_TARGET_DIR=${PHYZOME_BUILD_TARGET_DIR:-$src/target/release-build}
export CARGO_ENCODED_RUSTFLAGS CARGO_TARGET_DIR

say "cargo build --release --locked --target $target"
cargo build --release --locked --target "$target" >"$out/build.log" 2>&1 || {
    tail -n 40 "$out/build.log" >&2
    die "cargo build --release --locked failed (build.log)"
}
record "ok   cargo build --release --locked --target $target"
bin=$out/$name
cp "$CARGO_TARGET_DIR/$target/release/phyzome" "$bin"
chmod 755 "$bin"

say "cargo test --release --locked --target $target"
tested=0
cargo test --release --locked --target "$target" >"$out/test.log" 2>&1 || tested=$?
passed=$(grep '^test result:' "$out/test.log" | awk '{ p += $4 } END { print p + 0 }')
nfailed=$(grep '^test result:' "$out/test.log" | awk '{ f += $6 } END { print f + 0 }')
if [ "$tested" -eq 0 ] && [ "$nfailed" -eq 0 ] && [ "$passed" -gt 0 ]; then
    record "ok   cargo test --release --locked: $passed passed, $nfailed failed"
else
    grep -E '^test .* FAILED|^failures:' "$out/test.log" >&2 || tail -n 40 "$out/test.log" >&2
    failed "cargo test --release --locked: $passed passed, $nfailed failed (exit $tested; test.log)"
fi

reported=$("$bin" --version | sed -n 's/.*"version":"\([^"]*\)".*/\1/p')
if [ "$reported" = "$version" ]; then
    record "ok   the binary reports version $reported"
else
    failed "the binary reports version '$reported', not $version"
fi

case $target in
    x86_64-unknown-linux-gnu)
        command -v readelf >/dev/null 2>&1 || die "readelf is required (binutils)"
        newest=$(readelf --version-info --wide "$bin" | grep -o 'Name: GLIBC_[0-9.]*' | sed 's/Name: GLIBC_//' | sort -uV | tail -n 1)
        if printf '%s\n' "$newest" | awk -F. -v M="$GLIBC_MAJOR" -v m="$GLIBC_MINOR" '{ exit !($1 < M || ($1 == M && $2 <= m)) }'; then
            record "ok   newest glibc symbol version needed: $newest (limit $GLIBC_MAJOR.$GLIBC_MINOR)"
        else
            failed "the binary needs glibc $newest, above the limit $GLIBC_MAJOR.$GLIBC_MINOR"
        fi
        # The installer reads this line: it refuses an older system with a clear message.
        printf '%s glibc %s.%s\n' "$name" "$GLIBC_MAJOR" "$GLIBC_MINOR" >"$out/REQUIRES"
        if file "$bin" | grep -q 'ELF 64-bit LSB.*x86-64.*dynamically linked'; then
            record "ok   an x86-64 ELF executable"
        else
            failed "not an x86-64 ELF executable: $(file "$bin")"
        fi
        ;;
    aarch64-apple-darwin)
        command -v otool >/dev/null 2>&1 || die "otool is required (xcode-select --install)"
        if file "$bin" | grep -q 'Mach-O 64-bit executable arm64$'; then
            record "ok   an arm64 Mach-O executable, one architecture"
        else
            failed "not a single-architecture arm64 executable: $(file "$bin")"
        fi
        minos=$(otool -l "$bin" | awk '$1 == "minos" { print $2; exit }')
        if [ "$minos" = "$MACOS_MIN" ]; then
            record "ok   built for macOS $minos or newer"
        else
            failed "built for macOS '$minos', not $MACOS_MIN"
        fi
        libs=$(otool -L "$bin" | sed -n '2,$p' | sed 's/^[[:space:]]*//; s/ (.*//')
        other=$(printf '%s\n' "$libs" | grep -v -e '^/usr/lib/' -e '^/System/Library/' || true)
        if [ -z "$other" ]; then
            record "ok   links only system libraries: $(printf '%s' "$libs" | tr '\n' ' ')"
        else
            failed "links a library outside the system: $other"
        fi
        ;;
esac

# This machine's paths must not be in the binary.
found=''
for needle in "$src" "$HOME" "$cargo_home" "$rustup_home"; do
    if strings -a "$bin" | grep -q -F -- "$needle"; then
        found="$found $needle"
    fi
done
if [ -z "$found" ]; then
    record "ok   none of this machine's paths is in the binary"
else
    failed "the binary contains this machine's path(s):$found"
fi

if sh "$src/scripts/release/test-scores.sh" "$bin" "$src/tests/scores" "$out" >"$out/test-scores.log" 2>&1; then
    record "ok   the test scores' self-check passed (test-scores.txt)"
else
    cat "$out/test-scores.log" >&2
    failed "the test scores' self-check failed (test-scores.txt)"
fi
rm -f "$out/test-scores.log"

digest=$(sha256 "$bin")
printf '%s  %s\n' "$digest" "$name" >"$bin.sha256"
record "binary: $name $digest"
if [ "$failures" -ne 0 ]; then
    record "result: $failures check(s) failed"
    exit 1
fi
record "result: every check passed"
