#!/bin/sh
# Put the files of one release in a folder, laid out as the site serves it
# and as the installer reads it. Used by the release workflow; see
# docs/releasing.md.
#
#   scripts/release/assemble.sh OUT_DIR BINARY_DIR...
#
# Each BINARY_DIR is the output of scripts/release/build.sh on one system.
# Writes OUT_DIR/<version>/ with both binaries, the source archive of the
# checked-out commit, the licence texts, REQUIRES and SHA256SUMS, and
# OUT_DIR/latest. Refuses a binary of another version, a binary whose own
# .sha256 line does not match, a report that is not "every check passed" or
# was made from another commit, and a missing system.
set -eu

[ $# -ge 2 ] || {
    echo "usage: $0 OUT_DIR BINARY_DIR..." >&2
    exit 2
}
src=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$1"
out=$(cd "$1" && pwd)
shift
die() {
    echo "assemble: $*" >&2
    exit 1
}
sha256() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d ' ' -f 1
}

cd "$src"
[ -z "$(git status --porcelain --untracked-files=no)" ] || die "tracked files differ from the commit"
commit=$(git rev-parse HEAD)
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
dir=$out/$version
[ ! -e "$dir" ] || die "$dir exists"
mkdir -p "$dir"

for target in x86_64-unknown-linux-gnu aarch64-apple-darwin; do
    name=phyzome-$version-$target
    from=''
    for d in "$@"; do
        if [ -f "$d/$name" ]; then from=$d; fi
    done
    [ -n "$from" ] || die "no build of $name in the given folders"
    grep -q -x "commit: $commit" "$from/report.txt" || die "$name was not built from $commit"
    grep -q -x 'result: every check passed' "$from/report.txt" || die "$name: its report does not say every check passed"
    [ "$(sha256 "$from/$name")  $name" = "$(cat "$from/$name.sha256")" ] || die "$name does not match its .sha256 line"
    cp "$from/$name" "$dir/$name"
    chmod 755 "$dir/$name"
    if [ -f "$from/REQUIRES" ]; then cat "$from/REQUIRES" >>"$dir/REQUIRES"; fi
done
[ -s "$dir/REQUIRES" ] || die "no REQUIRES line for the Linux binary"

# The source of the commit, the same bytes wherever it is made: file times
# from the commit, no gzip timestamp.
git archive --format=tar --prefix="phyzome-$version/" "$commit" | gzip -n -9 >"$dir/phyzome-$version-source.tar.gz"
for f in LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES; do
    git show "$commit:$f" >"$dir/$f"
done
(
    cd "$dir"
    : >SHA256SUMS
    for f in LICENSE-APACHE LICENSE-MIT THIRD-PARTY-LICENSES "phyzome-$version-aarch64-apple-darwin" "phyzome-$version-source.tar.gz" "phyzome-$version-x86_64-unknown-linux-gnu"; do
        printf '%s  %s\n' "$(sha256 "$f")" "$f" >>SHA256SUMS
    done
)
printf '%s\n' "$version" >"$out/latest"
echo "assemble: $dir"
cat "$dir/SHA256SUMS"
