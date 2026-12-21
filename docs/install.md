# Install PHYZOME with one command

In a terminal:

```sh
curl -fsSL https://phyzome.com/install | sh
```

`https://phyzome.com` (below, "the address") is where the installer and the release files are served.

- **Supported:** Linux on x86_64 with glibc 2.34 or newer (for example Ubuntu 22.04, Debian 12, RHEL 9 and newer; [which glibc](#which-glibc)), and macOS on Apple silicon (the binary is built for macOS 11 or newer). Anything else, including Intel Macs, Windows, musl-based Linux and older glibc, is refused with a message and nothing is installed; [build from source](../README.md#build-from-source) there (Rust 1.100 or newer; Linux and macOS are the systems the source is tested on).
- **Needs:** a POSIX `sh`, `curl`, and `sha256sum` or `shasum`. No Rust toolchain, no `sudo`, no network after installing. Renders keep a cache of up to 1 GB by default ([the stem cache](cache.md)).
- **Where:** `~/.local/bin/phyzome`, mode 0755. Set `PHYZOME_INSTALL_DIR` to an absolute directory to install elsewhere. Nothing is written outside that directory and the skill folders of the agents found in your home (below), and nothing needs `sudo`. If the directory is not on your `PATH`, the installer prints the line to add.
- **Upgrade:** run the same line again. It installs the latest version, or says it is already installed and changes nothing.
- **Pin a version:** `curl -fsSL https://phyzome.com/install | sh -s -- 0.6.1`. The address serves the current release, so a pinned version installs only if the address serves it; if it does not, the installer says that version is not published and installs nothing. For an older version, build it from source at that version in the repository ([build from source](../README.md#build-from-source)).
- **The agent skill:** see [below](#the-agent-skill).

The installer prints the installed version by running `phyzome --version`. `phyzome licences` prints the licences of PHYZOME and of the code built into it.

## What it does

1. Detects the system with `uname`. An Apple silicon Mac running a Rosetta shell still gets the native build. Intel Macs are refused: no Intel Mac build is made.
2. Checks where it will install, before downloading anything (see [the install directory](#the-install-directory-and-an-existing-phyzome)).
3. Finds the version: the argument, or `releases/latest` at the address.
4. Downloads `releases/<version>/SHA256SUMS` from the address. A file it cannot understand (each line must be a lowercase SHA-256, two spaces and a file name; a CRLF file, uppercase digests or an HTML page are not) is refused as such. Then it finds the line for `phyzome-<version>-<target>`. No line for a Mac means no Mac build of that version has been published yet: it says so and exits with status 1.
5. On Linux, reads `releases/<version>/REQUIRES` for the glibc the binary needs and refuses an older glibc, or a system without glibc (musl), before downloading the binary.
6. If `~/.local/bin/phyzome` is already a file with the published SHA-256, stops: nothing to do.
7. Downloads the binary to a hidden temporary file in the install directory, checks its SHA-256 with `sha256sum` or `shasum -a 256` (it refuses if neither exists), runs it once (`--version` must report the version asked for), then renames it over `phyzome`. A mismatch, a failed download or an interrupt removes the temporary file and leaves any installed binary as it was.
8. Installs the skill (below) and says where renders will keep their cache.

Every download gives up when it moves less than 1 KB/s for 30 seconds or takes over 5 minutes, and says that it stalled. curl retries twice, so a stalled server costs about a minute and a half before the message.

The script is all function definitions; the last line, `{ main "$@"; }`, calls them. A download cut short anywhere is incomplete shell and runs nothing. It uses `set -eu`, quotes every expansion, never `eval`s anything it downloads, gives a message for every failure, and is plain POSIX `sh`: checked with `shellcheck`, and run under `dash`, `bash --posix` and macOS's `/bin/sh` (bash 3.2). Only `kill -9` during the download can leave a hidden `.phyzome-download.*` file behind, never a partial `phyzome`.

### The install directory and an existing `phyzome`

Checked before anything is downloaded:

- **The install directory** must be a directory you can write. If it is a link to a directory, the installer installs there and says where the link leads. A file, a link to nothing or a directory you cannot write is refused with a message saying which.
- **An existing `phyzome`** may be a file (replaced) or a link to a file. A link is replaced by the binary, and the file it pointed to is left alone; the installer says so (for example a developer's link into `target/release`: recreate it to go back). A link to nothing is replaced the same way. A directory, a link to a directory, a named pipe, a device or anything else is refused with a message saying what is there; move it away and run the installer again.

## Settings

| Variable | Meaning | Default |
| --- | --- | --- |
| `PHYZOME_INSTALL_BASE` | where releases are served | the address the installer was served from |
| `PHYZOME_INSTALL_DIR` | install directory (absolute) | `~/.local/bin` |
| `PHYZOME_INSTALL_SKILL` | `0` skips the skill step | `1` |

## The agent skill

Every installed binary carries its own instructions. `phyzome help`, `phyzome --help` and a bare `phyzome` say in one line to run `phyzome skill`, which prints the skill (how to work with PHYZOME, by task), and `phyzome guide` lists deeper topics. That works for any agent that can run commands, with nothing copied anywhere. The skill file the installer writes is an extra, for agents that load skills from a folder.

The installer asks the binary to write it: `phyzome skill install detected`. That writes the skill into the folder of every agent whose own directory already exists in your home, and nowhere else:

| Agent | Found by | Skill file | Read by |
| --- | --- | --- | --- |
| Claude Code | `~/.claude` | `~/.claude/skills/phyzome/SKILL.md` | Claude Code ([personal skills](https://code.claude.com/docs/en/skills)); OpenCode (global Claude-compatible folder) |
| Codex | `~/.codex` | `~/.agents/skills/phyzome/SKILL.md` | Codex (user skills); OpenCode (global agent-compatible folder) |
| OpenCode | `~/.config/opencode` | `~/.config/opencode/skills/phyzome/SKILL.md`, only when neither file above exists | OpenCode |

- **Nothing is written for an agent that is not there.** A home with none of the three directories gets no skill file; the installer says that any agent reads the instructions with `phyzome skill`. To install for an agent anyway, `phyzome skill install claude --create-home` (or `codex`, `opencode`), or `phyzome skill install --dir DIR` for any skills folder.
- **Folders it creates** (the skill's folder, and for Codex `~/.agents` and `~/.agents/skills`) are named in the installer's output and in `skill install`'s `created_folders`; `skill uninstall` removes the skill file and every folder above it that is left empty, up to but never including the agent's own directory or the home directory.
- **One copy per agent.** OpenCode reads `~/.claude/skills` and `~/.agents/skills` as well as its own folder, so it gets its own copy only when neither of those has one, and a marked copy in its own folder is removed once one of them does. With Claude Code and Codex both present, OpenCode sees the skill in two folders, the same text in both; its V2 documentation says the later source wins, and its V1 documentation asks for unique names, so V1 may warn about it.
- **The Codex folder:** OpenAI's Codex documentation ([Build skills](https://learn.chatgpt.com/docs/build-skills), [customization overview](https://learn.chatgpt.com/docs/customization/overview)) gives `~/.agents/skills` for a user's skills and `.agents/skills` for a repository's; it does not use `~/.codex/skills`.

The skill must keep a front matter `name` equal to the folder name (`phyzome`) and a `description` of at most 1,024 characters, which OpenCode V1 requires.

### The marker rule

The file written is exactly what `phyzome skill` prints, followed by one marker line, `<!-- phyzome-skill: … -->`. PHYZOME (the installer or `phyzome skill install`) replaces or removes only a `SKILL.md` whose last line is that marker or the earlier installer's `<!-- phyzome-installer: … -->` line, in every folder; a marker-like line anywhere else does not count:

- **No file:** written, atomically (a temporary file in the same folder, renamed into place), mode 0644. The skill's folder is created; an agent's own directory is not, unless `--create-home` is given.
- **A marked file:** replaced when the text differs, left untouched (same modification time) when it is the same.
- **A file without the marker, or a link:** never changed or removed by the installer, which says it left the file alone. `phyzome skill install AGENT --force` replaces it and reports what it replaced (size and skill name, or where a link pointed; the link's target is left alone). To keep your own edits to an installed skill, delete the marker line.
- A skill folder that is itself a link is never written through.

### Older binaries

- A binary whose usage names no `skill` (a build older than the skill) cannot install its skill: the installer says "this version has no built-in skill" and removes the marked copies in the three folders, since they describe another version. Unmarked files stay.
- If `phyzome --help` fails, names `skill` but not `skill install`, or `skill install` fails or takes over 20 seconds, every existing skill file is kept and the installer prints a warning saying what happened. The binary is still installed.
- `PHYZOME_INSTALL_SKILL=0` skips the skill step.

### The render cache

The installer's last line says where renders will keep their cache of each layer's audio: `PHYZOME_CACHE_DIR`, else `$XDG_CACHE_HOME/phyzome`, else `~/.cache/phyzome`, at most 1 GB by default, safe to delete at any time (`phyzome cache clear`). `PHYZOME_CACHE_DIR` moves it and `PHYZOME_CACHE=off` turns it off. See [the stem cache](cache.md).

## Trust model

The SHA-256 check protects against **corruption, truncation and a mismatched or swapped file**: a damaged download, a binary from another version or another machine, or a stale file on the server. Any of these is refused before anything is replaced.

It does **not** protect against a compromised server. The script, the checksum file and the binary all come from the same address, so whoever controls that address can serve a bad script or a bad binary with a matching checksum. Running `curl | sh` trusts the address completely. If you would rather not, download the script, read it, and run it with `sh`; or [build from source](../README.md#build-from-source). The address is HTTPS and serves only the files listed below.

## What is served

The address serves:

| Path | Content |
| --- | --- |
| `/install` | the installer, with the address filled in |
| `/releases/latest` | the version a plain install gets |
| `/releases/<version>/SHA256SUMS` | one line per published file, `sha256sum` format |
| `/releases/<version>/REQUIRES` | the glibc each Linux binary needs |
| `/releases/<version>/phyzome-<version>-x86_64-unknown-linux-gnu` | the Linux binary |
| `/releases/<version>/phyzome-<version>-aarch64-apple-darwin` | the Mac binary |
| `/releases/<version>/phyzome-<version>-source.tar.gz` | the version's source: the public files needed to build and test it |
| `/releases/<version>/THIRD-PARTY-LICENSES`, `LICENSE-MIT`, `LICENSE-APACHE` | the licence texts and notices that go with the binaries |

Only `latest`, each version's `SHA256SUMS` and `REQUIRES`, and the files `SHA256SUMS` lists are published, each checked against its digest first. No example scores are distributed: `phyzome new` starts a piece from nothing ([start from nothing](new.md)).

## Which glibc

The Linux binary links the system's glibc dynamically, including its math library (`libm`). The oldest glibc it runs on is set by the most recent `GLIBC_x.y` version among the symbols it imports, and each release's `REQUIRES` file states it; the installer compares it with `getconf GNU_LIBC_VERSION` before downloading anything and refuses an older glibc with a message naming both versions.

The floor is **glibc 2.34**: Ubuntu 22.04, Debian 12, RHEL 9 and its rebuilds, and anything newer. It comes from `__libc_start_main` and the thread and loader functions that moved into libc in that release; the math functions need at most 2.29. Older systems, and musl-based ones, can [build from source](../README.md#build-from-source).

### The same binary, different machines

**The same PHYZOME binary can produce different bytes on machines with different system math libraries, and each machine is consistent with itself.** PHYZOME calls the system's `sinf`, `cosf`, `tanf`, `tanhf`, `expf`, `exp2f`, `powf` and their 64-bit forms while it synthesizes. Their results can differ in the last bits between glibc versions, and even between CPUs, because glibc picks CPU-specific code paths at run time. The macOS binary uses the math library that comes with macOS in the same way, so its results can differ between macOS versions too. A last-bit difference changes the rendered bytes, not how a piece sounds.

On any one machine:

- two renders of a score are identical;
- a cached render is identical to an uncached one;
- the stem cache identifies its engine by the executable, the system's libraries and the CPU (on Linux every library mapped into the process, `libm` included, and glibc's tunables; on macOS the system version and its shared library cache), so it never reuses audio across a library or system upgrade or between machines.

musl is not used: it brings its own math library, and so different bytes everywhere.
