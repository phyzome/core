#!/bin/sh
# Install PHYZOME, a headless music instrument for agents.
#
#   curl -fsSL <address>/install | sh                  the latest version
#   curl -fsSL <address>/install | sh -s -- 0.6.1     that version, if served
#
# Running it again upgrades; the same version again changes nothing.
#
# Environment:
#   PHYZOME_INSTALL_BASE   where the releases are served (default: the address
#                          this copy was published at)
#   PHYZOME_INSTALL_DIR    where `phyzome` goes (default: ~/.local/bin)
#   PHYZOME_INSTALL_SKILL  0 skips the agent skill (default: 1)
#
# Nothing is written outside the install directory and the skill folders of
# the agents found in your home, and nothing needs sudo. The binary is checked against the
# published SHA-256 before it replaces anything. See docs/install.md for what
# that does and does not protect against.
#
# The whole script is function definitions; the last line calls `main`
# inside braces, so a download cut short anywhere, even inside that line, is
# incomplete and runs nothing.
set -eu

# The agent skill is written by the binary itself: `phyzome skill install
# detected` puts it in the skill folder of every agent whose own directory
# exists (Claude Code ~/.claude, Codex ~/.codex, OpenCode ~/.config/opencode)
# and follows the marker rule: it replaces or removes only a SKILL.md whose
# marker line says PHYZOME wrote it. This script keeps one piece of that
# rule for binaries that have no `skill install`: a marked copy then
# describes another version and is removed. A file without a marker line is
# never touched.
SKILL_FILES_REL='.claude/skills/phyzome/SKILL.md .agents/skills/phyzome/SKILL.md .config/opencode/skills/phyzome/SKILL.md'
# Seconds `phyzome --help` and `phyzome skill install` may take.
SKILL_TIMEOUT=20

say() {
    printf 'phyzome install: %s\n' "$*"
}

warn() {
    printf 'phyzome install: warning: %s\n' "$*" >&2
}

die() {
    printf 'phyzome install: error: %s\n' "$*" >&2
    exit 1
}

# Remove whatever this run left half-done. Called on every exit path.
cleanup() {
    for leftover in "${tmp_bin:-}" "${tmp_out:-}"; do
        if [ -n "$leftover" ]; then
            rm -f "$leftover"
        fi
    done
}

# Abort a download that moves less than 1 KB/s for 30 s, or takes over 5
# minutes in all (a release binary is a few megabytes).
fetch() {
    curl -fsSL --proto '=http,https' --retry 2 --connect-timeout 20 \
        --speed-limit 1024 --speed-time 30 --max-time 300 "$1"
}

fetch_to() {
    curl -fsSL --proto '=http,https' --retry 2 --connect-timeout 20 \
        --speed-limit 1024 --speed-time 30 --max-time 300 -o "$2" "$1"
}

# Why a download failed, from curl's exit status.
fetch_failure() {
    case $1 in
        28) printf 'the download of %s stalled (under 1 KB/s for 30 s) or took over 5 minutes' "$2" ;;
        22) printf '%s was not found on the server' "$2" ;;
        6 | 7) printf 'could not connect to the server for %s. Check the address and the network connection' "$2" ;;
        *) printf 'the download of %s failed (curl exit %s)' "$2" "$1" ;;
    esac
}

# A version is letters, digits, dots, plus and minus, and starts with a digit.
valid_version() {
    case $1 in
        '' | *[!0-9A-Za-z.+-]* | [!0-9]*) return 1 ;;
    esac
    return 0
}

# The SHA-256 of a file, lowercase hex, with sha256sum or shasum.
sha256() {
    if [ "$hasher" = sha256sum ]; then
        digest=$(sha256sum <"$1")
    else
        digest=$(shasum -a 256 <"$1")
    fi
    printf '%s\n' "${digest%% *}"
}

is_sha256() {
    [ "${#1}" -eq 64 ] || return 1
    case $1 in
        *[!0-9a-f]*) return 1 ;;
    esac
    return 0
}

# True when every line of a checksum file is "<64 lowercase hex>  <name>":
# a CRLF file, uppercase digits or an HTML page is not understood.
sums_understood() {
    [ -n "$1" ] || return 1
    while IFS= read -r sums_line; do
        sums_digest=${sums_line%%  *}
        sums_name=${sums_line#*  }
        is_sha256 "$sums_digest" || return 1
        case $sums_name in
            '' | *[!0-9A-Za-z._+*-]*) return 1 ;;
        esac
    done <<EOF
$1
EOF
    return 0
}

# The digest a checksum file lists for one name; empty if none.
listed() {
    found=''
    while read -r line_digest line_name; do
        if [ "$line_name" = "$2" ] || [ "$line_name" = "*$2" ]; then
            found=$line_digest
        fi
    done <<EOF
$1
EOF
    printf '%s\n' "$found"
}

# The version a phyzome binary reports, e.g. {"version":"0.5.1"} -> 0.5.1.
version_of() {
    "$1" --version 2>/dev/null | sed -n 's/.*"version":"\([^"]*\)".*/\1/p'
}

# True when dotted version $1 (major.minor) is at least $2.
at_least() {
    have_major=${1%%.*}
    have_minor=${1#*.}
    have_minor=${have_minor%%.*}
    need_major=${2%%.*}
    need_minor=${2#*.}
    need_minor=${need_minor%%.*}
    for n in "$have_major" "$have_minor" "$need_major" "$need_minor"; do
        case $n in
            '' | *[!0-9]*) return 1 ;;
        esac
    done
    [ "$have_major" -gt "$need_major" ] && return 0
    [ "$have_major" -eq "$need_major" ] && [ "$have_minor" -ge "$need_minor" ]
}

# The C library version of this Linux system, e.g. 2.39; empty if not glibc.
glibc_version() {
    if libc=$(getconf GNU_LIBC_VERSION 2>/dev/null); then
        case $libc in
            'glibc '*) printf '%s\n' "${libc#glibc }" && return 0 ;;
        esac
    fi
    if libc=$(ldd --version 2>&1); then
        first=$(printf '%s\n' "$libc" | sed -n '1p')
        case $first in
            *GLIBC* | *'GNU libc'*) printf '%s\n' "${first##* }" && return 0 ;;
        esac
    fi
    printf '\n'
}

# Where a symbolic link points (readlink exists on Linux and macOS).
link_target() {
    readlink "$1" 2>/dev/null || printf '?'
}

# What is at a path, in words, for a refusal.
what_is() {
    if [ -L "$1" ] && [ ! -e "$1" ]; then
        printf 'a link to %s, which does not exist' "$(link_target "$1")"
    elif [ -L "$1" ] && [ -d "$1" ]; then
        printf 'a link to the directory %s' "$(link_target "$1")"
    elif [ -L "$1" ]; then
        printf 'a link to %s' "$(link_target "$1")"
    elif [ -d "$1" ]; then
        printf 'a directory'
    elif [ -f "$1" ]; then
        printf 'a file'
    elif [ -p "$1" ]; then
        printf 'a named pipe'
    elif [ -b "$1" ] || [ -c "$1" ]; then
        printf 'a device'
    elif [ -S "$1" ]; then
        printf 'a socket'
    else
        printf 'not a regular file'
    fi
}

# Run "$@" with stdout and stderr to $tmp_out, killing it after
# SKILL_TIMEOUT seconds. Returns its exit status, or 124 when it timed out.
bounded() {
    "$@" >"$tmp_out" 2>&1 &
    bounded_pid=$!
    waited=0
    while kill -0 "$bounded_pid" 2>/dev/null; do
        if [ "$waited" -ge $((SKILL_TIMEOUT * 10)) ]; then
            kill "$bounded_pid" 2>/dev/null || true
            wait "$bounded_pid" 2>/dev/null || true
            return 124
        fi
        # Tenths of a second where sleep allows it (GNU, macOS), else seconds.
        if sleep 0.1 2>/dev/null; then
            waited=$((waited + 1))
        else
            sleep 1
            waited=$((waited + 10))
        fi
    done
    bounded_status=0
    wait "$bounded_pid" || bounded_status=$?
    return "$bounded_status"
}

# What a binary can do with its skill: install (it has `skill install`),
# none (its usage names no `skill`: a build older than the skill) or
# unknown (--help failed, or it prints a skill but cannot install it). Read
# from the usage text that every version prints for --help.
skill_support() {
    help_status=0
    bounded "$1" --help || help_status=$?
    if [ "$help_status" -ne 0 ] || ! grep -q '"usage"' "$tmp_out"; then
        printf 'unknown\n'
    elif grep -q 'skill install' "$tmp_out"; then
        printf 'install\n'
    elif tr '|' '\n' <"$tmp_out" | sed 's/^[[:space:]]*//' | grep -Eq '^skill([[:space:]"]|$)'; then
        printf 'unknown\n'
    else
        printf 'none\n'
    fi
}

# True when a regular file (not a link) carries a PHYZOME marker line.
marked() {
    [ -f "$1" ] && [ ! -L "$1" ] && grep -Eq '^<!-- phyzome-(skill|installer):' "$1" 2>/dev/null
}

# The "message" strings of a `phyzome skill install` response, one per line.
# A JSON string is quotes around characters that are not a quote or a
# backslash, or a backslash and any character; the escapes \" and \\ are
# then undone. ERE, so GNU and BSD (macOS) grep and sed read it the same way.
messages() {
    grep -oE '"message":"([^"\\]|\\.)*"' "$1" |
        sed -e 's/^"message":"//' -e 's/"$//' -e 's/\\"/"/g' -e 's/\\\\/\\/g'
}

install_skill() {
    if [ "${PHYZOME_INSTALL_SKILL:-1}" = 0 ]; then
        say "skipped the agent skill (PHYZOME_INSTALL_SKILL=0)."
        return 0
    fi
    if ! tmp_out=$(mktemp "$dir/.phyzome-skill.XXXXXX"); then
        warn "could not create a temporary file in $dir; the skill was not changed."
        return 0
    fi
    case $(skill_support "$1") in
        none)
            say "this version has no built-in skill; no skill installed."
            for rel in $SKILL_FILES_REL; do
                if marked "$HOME/$rel"; then
                    rm -f "$HOME/$rel"
                    rmdir "$HOME/${rel%/SKILL.md}" 2>/dev/null || true
                    say "removed the skill at $HOME/$rel: this version has no built-in skill, and the file described another version."
                elif [ -e "$HOME/$rel" ] || [ -L "$HOME/$rel" ]; then
                    say "left $HOME/$rel alone: it was not written by PHYZOME (no marker line)."
                fi
            done
            ;;
        unknown)
            warn "could not tell whether this version can install its skill (phyzome --help failed or names no skill install); kept any existing skill files."
            ;;
        install)
            skill_status=0
            bounded "$1" skill install detected || skill_status=$?
            if [ "$skill_status" -eq 124 ]; then
                warn "phyzome skill install did not finish within $SKILL_TIMEOUT s; kept any existing skill files."
            elif [ "$skill_status" -ne 0 ]; then
                warn "phyzome skill install failed (exit $skill_status): $(sed -n 's/.*"error":"\([^"]*\)".*/\1/p' "$tmp_out" | head -n 1)"
            else
                messages "$tmp_out" | while IFS= read -r line; do
                    say "$line"
                done
            fi
            say "any agent that can run commands reads the instructions with: phyzome skill"
            ;;
    esac
    rm -f "$tmp_out"
    tmp_out=''
}

# Where renders will keep their cache of each layer's audio, so a new user
# is not surprised by it: PHYZOME_CACHE_DIR, else $XDG_CACHE_HOME/phyzome
# when that is absolute, else ~/.cache/phyzome (src/audio/cache.rs).
cache_note() {
    if [ "${PHYZOME_CACHE:-}" = off ]; then
        say "the render cache is off (PHYZOME_CACHE=off)."
        return 0
    fi
    cache_dir=${PHYZOME_CACHE_DIR:-}
    if [ -z "$cache_dir" ]; then
        case ${XDG_CACHE_HOME:-} in
            /*) cache_dir=$XDG_CACHE_HOME/phyzome ;;
            *) cache_dir=$HOME/.cache/phyzome ;;
        esac
    fi
    say "renders keep a cache of each layer's audio in $cache_dir (at most 1 GB by default; safe to delete). PHYZOME_CACHE_DIR moves it; PHYZOME_CACHE=off turns it off."
}

main() {
    # The one place the address is written. The published copy carries the
    # real address; the committed template carries a placeholder.
    base=${PHYZOME_INSTALL_BASE:-__PHYZOME_INSTALL_BASE__}
    base=${base%/}
    tmp_bin=''
    tmp_out=''
    trap cleanup EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM

    version=''
    case $# in
        0) ;;
        1)
            case $1 in
                -h | --help)
                    say "usage: curl -fsSL <address>/install | sh [-s -- VERSION]"
                    return 0
                    ;;
            esac
            valid_version "$1" || die "not a version: $1 (expected something like 0.5.1)"
            version=$1
            ;;
        *) die "one argument at most: a version (for example 0.5.1)" ;;
    esac

    case $base in
        http://* | https://*) ;;
        *) die "this copy of the installer has no address. Set PHYZOME_INSTALL_BASE to the address it is served from." ;;
    esac
    [ -n "${HOME:-}" ] || die "HOME is not set"

    os=$(uname -s) || die "uname failed"
    arch=$(uname -m) || die "uname failed"
    case "$os/$arch" in
        Linux/x86_64 | Linux/amd64)
            target=x86_64-unknown-linux-gnu
            platform='Linux on x86_64'
            ;;
        Darwin/arm64 | Darwin/aarch64)
            target=aarch64-apple-darwin
            platform='macOS on Apple silicon'
            ;;
        Darwin/x86_64)
            # An Apple silicon Mac running this shell under Rosetta still
            # runs the native build.
            if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
                target=aarch64-apple-darwin
                platform='macOS on Apple silicon'
            else
                die "PHYZOME has no build for Intel Macs, only for Apple silicon. Nothing was installed."
            fi
            ;;
        *)
            die "PHYZOME has no build for $os on $arch. Supported: Linux on x86_64 (glibc) and macOS on Apple silicon. Nothing was installed."
            ;;
    esac

    command -v curl >/dev/null 2>&1 || die "curl is required"
    if command -v sha256sum >/dev/null 2>&1; then
        hasher=sha256sum
    elif command -v shasum >/dev/null 2>&1; then
        hasher=shasum
    else
        die "neither sha256sum nor shasum is installed, so the download cannot be verified. Nothing was installed."
    fi

    # The install directory: a directory (or a link to one) we can write.
    dir=${PHYZOME_INSTALL_DIR:-$HOME/.local/bin}
    case $dir in
        /*) ;;
        *) die "PHYZOME_INSTALL_DIR must be an absolute path, not $dir" ;;
    esac
    dir=${dir%/}
    if [ -e "$dir" ] || [ -L "$dir" ]; then
        [ -d "$dir" ] || die "the install directory $dir is $(what_is "$dir"), not a directory. Nothing was installed."
        if [ -L "$dir" ]; then
            say "note: $dir is a link to $(cd "$dir" && pwd -P); installing there."
        fi
        [ -w "$dir" ] || die "the install directory $dir is not writable. Nothing was installed."
    fi
    # The destination: absent, a regular file, or a link to one (replaced
    # by the binary; the file it pointed to is left alone).
    dest=$dir/phyzome
    link=''
    if [ -L "$dest" ]; then
        if [ -f "$dest" ] || [ ! -e "$dest" ]; then
            link=$(link_target "$dest")
        else
            die "$dest is $(what_is "$dest"); move it away and run the installer again. Nothing was installed."
        fi
    elif [ -e "$dest" ] && [ ! -f "$dest" ]; then
        die "$dest is $(what_is "$dest"), not a file; move it away and run the installer again. Nothing was installed."
    fi

    if [ -z "$version" ]; then
        latest=$(fetch "$base/releases/latest") || die "$(fetch_failure $? "$base/releases/latest")"
        version=$(printf '%s\n' "$latest" | sed -n '1s/[[:space:]]*$//p')
        valid_version "$version" || die "the server named an invalid latest version"
    fi

    sums_url=$base/releases/$version/SHA256SUMS
    sums=$(fetch "$sums_url") ||
        die "could not download the checksum file for PHYZOME $version: $(fetch_failure $? "$sums_url"). That version is not published or its release is incomplete. Nothing was installed."
    sums_understood "$sums" ||
        die "the checksum file $sums_url could not be understood (each line must be a lowercase SHA-256, two spaces and a file name). Nothing was installed."
    artifact=phyzome-$version-$target
    expected=$(listed "$sums" "$artifact")
    if [ -z "$expected" ]; then
        case $target in
            *apple-darwin) die "no macOS (Apple silicon) build of PHYZOME $version has been published yet. Nothing was installed." ;;
            *) die "no $platform build of PHYZOME $version has been published. Nothing was installed." ;;
        esac
    fi

    if [ "$target" = x86_64-unknown-linux-gnu ]; then
        requires_url=$base/releases/$version/REQUIRES
        requires=$(fetch "$requires_url") ||
            die "could not download the file that says which glibc $artifact needs: $(fetch_failure $? "$requires_url"). Nothing was installed."
        need=$(printf '%s\n' "$requires" | sed -n "s/^$artifact glibc \([0-9][0-9.]*\)\$/\1/p")
        [ -n "$need" ] || die "the release does not say which glibc $artifact needs. Nothing was installed."
        have=$(glibc_version)
        [ -n "$have" ] || die "PHYZOME $version for Linux needs glibc $need or newer, and this system's C library is not glibc (or its version could not be read). Nothing was installed."
        at_least "$have" "$need" ||
            die "PHYZOME $version for Linux needs glibc $need or newer; this system has glibc $have. Nothing was installed."
    fi

    previous=''
    if [ -f "$dest" ]; then
        if [ -z "$link" ] && [ "$(sha256 "$dest")" = "$expected" ]; then
            say "PHYZOME $version is already installed at $dest (same build); nothing to do."
            install_skill "$dest"
            cache_note
            return 0
        fi
        previous=$(version_of "$dest" || true)
    fi

    mkdir -p "$dir" || die "could not create the install directory $dir. Nothing was installed."
    tmp_bin=$(mktemp "$dir/.phyzome-download.XXXXXX") || die "could not create a file in $dir. Nothing was installed."
    say "downloading PHYZOME $version for $platform"
    artifact_url=$base/releases/$version/$artifact
    fetch_to "$artifact_url" "$tmp_bin" || die "$(fetch_failure $? "$artifact_url"). Nothing was installed."
    actual=$(sha256 "$tmp_bin") || die "could not compute the SHA-256 of the download. Nothing was installed."
    if [ "$actual" != "$expected" ]; then
        die "checksum mismatch for $artifact: expected $expected, got $actual. The download is damaged or is not the published file. Nothing was installed${previous:+; PHYZOME $previous at $dest is unchanged}."
    fi
    chmod 755 "$tmp_bin" || die "could not make the download executable. Nothing was installed."
    ran=$(version_of "$tmp_bin" || true)
    [ "$ran" = "$version" ] ||
        die "the verified binary does not run on this system (it reported '${ran:-nothing}'). Nothing was installed."
    # The checks above make $dest absent, a file or a link to a file, so this
    # rename replaces it rather than moving into a directory.
    mv -f "$tmp_bin" "$dest" || die "could not move the binary into place at $dest. Nothing was installed."
    tmp_bin=''

    if [ -n "$link" ]; then
        say "replaced the link $dest (to $link) with the binary; $link itself was left alone."
    fi
    if [ -z "$previous" ]; then
        say "installed PHYZOME $version at $dest"
    elif [ "$previous" = "$version" ]; then
        say "replaced a different build of PHYZOME $version at $dest"
    else
        say "replaced PHYZOME $previous with PHYZOME $version at $dest"
    fi
    "$dest" --version || warn "$dest --version failed after installing"
    install_skill "$dest"
    # The licence texts and notices travel inside the binary, when it has them.
    if "$dest" --help 2>/dev/null | grep -q '| licences |'; then
        say "the licences of PHYZOME and of the code built into it: phyzome licences"
    fi
    cache_note
    case ":${PATH:-}:" in
        *":$dir:"*) ;;
        *) say "$dir is not on your PATH. Add it, e.g.: export PATH=\"$dir:\$PATH\"" ;;
    esac
}

{ main "$@"; }
