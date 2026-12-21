#!/bin/sh
# Install a built binary the way a user does, on this machine, from a local
# server: lay out a scratch release folder as the installer expects
# (releases/latest, releases/<version>/SHA256SUMS, REQUIRES and the binary),
# serve it on 127.0.0.1, run the real install/install.sh against it with
# PHYZOME_INSTALL_BASE, in an empty HOME with a PATH of system tools only
# (no Rust), then check the installed binary: --version, skill, licences,
# the README's first piece and its prints (scripts/release/first-piece.sh),
# and that a second install changes nothing. Used by the release workflow
# (.github/workflows/release.yml) on Linux and on macOS.
#
#   scripts/release/try-install.sh VERSION ARTIFACT REQUIRES|- OUT_DIR
#
# ARTIFACT is phyzome-<version>-<target>; REQUIRES is the file build.sh
# wrote (Linux) or - (macOS). Writes OUT_DIR/install-report.txt. Exit 1 if
# any check failed. Nothing leaves this machine: the server binds 127.0.0.1.
set -eu

[ $# -eq 4 ] || {
    echo "usage: $0 VERSION ARTIFACT REQUIRES|- OUT_DIR" >&2
    exit 2
}
version=$1
artifact=$2
requires=$3
out=$4
repo=$(cd "$(dirname "$0")/../.." && pwd)
name=$(basename "$artifact")
mkdir -p "$out"
case $out in /*) ;; *) out=$(pwd)/$out ;; esac
report=$out/install-report.txt
: >"$report"
failures=0
work=$(mktemp -d "${TMPDIR:-/tmp}/phyzome-try-install.XXXXXX")
# One spelling of the path: macOS gives TMPDIR a trailing slash and /var is a
# link, and the first piece compares the folder it is told with $HOME.
work=$(cd "$work" && pwd -P)
server=''
cleanup() {
    if [ -n "$server" ]; then
        kill "$server" 2>/dev/null || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT

record() {
    printf '%s\n' "$*" >>"$report"
    printf 'try-install: %s\n' "$*"
}

failed() {
    failures=$((failures + 1))
    record "FAIL $*"
}

sha256() {
    { sha256sum "$1" 2>/dev/null || shasum -a 256 "$1"; } | cut -d ' ' -f 1
}

case $name in
    "phyzome-$version-"*) ;;
    *)
        echo "$name is not named phyzome-$version-<target>" >&2
        exit 2
        ;;
esac

# The release folder, as the site serves it.
dir=$work/srv/releases/$version
mkdir -p "$dir"
cp "$artifact" "$dir/$name"
chmod 755 "$dir/$name"
digest=$(sha256 "$dir/$name")
printf '%s  %s\n' "$digest" "$name" >"$dir/SHA256SUMS"
if [ "$requires" != - ]; then
    cp "$requires" "$dir/REQUIRES"
fi
printf '%s\n' "$version" >"$work/srv/releases/latest"

# A local server on a free port of 127.0.0.1.
python3 -I "$repo/scripts/release/serve-local.py" "$work/srv" "$work/port" 2>"$work/server.log" &
server=$!
tries=0
while [ ! -s "$work/port" ]; do
    tries=$((tries + 1))
    [ "$tries" -le 100 ] || {
        cat "$work/server.log" >&2
        echo "the local server did not start" >&2
        exit 1
    }
    sleep 0.1 2>/dev/null || sleep 1
done
base=http://127.0.0.1:$(cat "$work/port")

{
    printf 'PHYZOME try-install report\nversion: %s\nartifact: %s\nsha256: %s\n' "$version" "$name" "$digest"
    printf 'system: %s %s\n' "$(uname -sr)" "$(uname -m)"
    if [ -r /etc/os-release ]; then
        printf 'os: %s\n' "$(sed -n 's/^PRETTY_NAME="\(.*\)"$/\1/p' /etc/os-release)"
    fi
    if command -v sw_vers >/dev/null 2>&1; then
        printf 'os: macOS %s (%s)\n' "$(sw_vers -productVersion)" "$(sw_vers -buildVersion)"
    fi
    if getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
        printf 'libc: %s\n' "$(getconf GNU_LIBC_VERSION)"
    fi
} >>"$report"

# An empty home and system tools only: no Rust, no earlier PHYZOME.
home=$work/home
mkdir -p "$home"
path=$home/.local/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
clean() {
    env -i HOME="$home" PATH="$path" TMPDIR="$work" LC_ALL=C "$@"
}

if clean PHYZOME_INSTALL_BASE="$base" sh "$repo/install/install.sh" >"$work/install.log" 2>&1 &&
    grep -q "installed PHYZOME $version at $home/.local/bin/phyzome" "$work/install.log"; then
    record "ok   install/install.sh installed PHYZOME $version from $base"
else
    cat "$work/install.log" >&2
    failed "install/install.sh did not install PHYZOME $version: $(tr '\n' ' ' <"$work/install.log")"
fi
installed=$home/.local/bin/phyzome
if [ -f "$installed" ] && [ "$(sha256 "$installed")" = "$digest" ]; then
    record "ok   the installed binary is the served one"
else
    failed "the installed binary is missing or is not the served one"
fi
reported=$(clean phyzome --version | grep -o '"version":"[^"]*"' | cut -d '"' -f 4 || true)
if [ "$reported" = "$version" ]; then
    record "ok   phyzome --version reports $reported"
else
    failed "phyzome --version prints '$reported'"
fi
if clean phyzome skill >"$work/skill.txt" 2>&1 && [ -s "$work/skill.txt" ]; then
    record "ok   phyzome skill prints the skill ($(wc -c <"$work/skill.txt" | tr -d ' ') bytes)"
else
    failed "phyzome skill: $(head -c 300 "$work/skill.txt")"
fi
if clean phyzome licences >"$work/licences.txt" 2>&1 && grep -q 'The PHYZOME Authors' "$work/licences.txt"; then
    record "ok   phyzome licences prints the licences"
else
    failed "phyzome licences: $(head -c 300 "$work/licences.txt")"
fi
if clean sh "$repo/scripts/release/first-piece.sh" "$repo/README.md" "$report"; then
    :
else
    failures=$((failures + 1))
fi
if clean PHYZOME_INSTALL_BASE="$base" sh "$repo/install/install.sh" >"$work/again.log" 2>&1 &&
    grep -q "already installed at $installed (same build)" "$work/again.log"; then
    record "ok   a second install changes nothing"
else
    failed "a second install: $(tr '\n' ' ' <"$work/again.log")"
fi

if [ "$failures" -ne 0 ]; then
    record "result: $failures check(s) failed"
    exit 1
fi
record "result: every check passed"
