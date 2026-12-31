# PHYZOME

> **PHYZOME has moved.** Version 1.0 is a new program, with Studio, a plugin and a web SDK beside it: **[phyzome/phyzome](https://github.com/phyzome/phyzome)**.
> This repository holds the older program, 0.7.7 and before. It stays here to read and to build, and gets no new versions. Songs and commands of 0.x do not work in 1.0.

PHYZOME is a music instrument played from the command line. You describe a piece as a JSON score (layers of notes played by built-in synthesizer and drum voices, or of WAV clips) and PHYZOME renders it to WAV: a stereo mix, one stem per layer or group of layers, and a MIDI file. It is made for AI agents that can run commands, and for people who like to work the same way. There is no user interface, no audio device and no network use: every command reads its arguments, does its work and exits. `phyzome skill`, `phyzome guide TOPIC` and `phyzome licences` print text, `diff FILE JSON --revision` prints a bare revision, and every other command prints one JSON object.

Version 0.7.7. Licensed under MIT or Apache-2.0.

Use `phyzome guide stretch` to change a clip's duration without retuning it, or retune it without moving the end. On solo vocals, try `formant_preservation` to keep vowel resonances closer to their original frequencies. `phyzome guide metal` turns a printed synth note into a layered strike, drone and reverse sweep. The more extreme settings deliberately allow grain and smearing.

For WAV recordings or printed stems run `phyzome guide audio`. `phyzome audio probe SOURCE.wav` measures a recording. `phyzome audio import PROJECT.json SOURCE.wav` stages immutable assets beside the project. Use `edit` to place clips and duck music under speech. Keep the sibling `PROJECT.audio/` folder with the project, undo history and takes. See [Audio layers](src/guide/audio.md).

## Install

**The line below now installs 1.0, and only on a Mac.** For this older program, on Linux too, take the files of [the 0.7.7 release](https://github.com/phyzome/core/releases/tag/v0.7.7) or [build it from source](#build-from-source). The rest of this section describes the installer as it was for 0.x.

Linux on x86_64 with glibc 2.34 or newer (Ubuntu 22.04, Debian 12, RHEL 9 or newer), or macOS on Apple silicon:

```sh
curl -fsSL https://phyzome.com/install | sh
```

This puts `phyzome` in `~/.local/bin` after checking the download's SHA-256, prints the version, and writes the agent skill for Claude Code, Codex or OpenCode if their folders exist in your home. Then run `phyzome skill`: it prints the working instructions, for you or for your agent.

If your shell says `phyzome: command not found`, `~/.local/bin` is not on your `PATH`: the installer prints the line to add to your shell's startup file, or run it as `~/.local/bin/phyzome`. Run the install line again to upgrade. [docs/install.md](docs/install.md) says exactly what it does and what it trusts. Other systems: [build from source](#build-from-source).

## Something to listen to

PHYZOME's website is <https://phyzome.com>. The binary itself carries no example scores: the quickest way to hear PHYZOME is the first piece below, which makes sound from nothing in a few commands.

## A first piece in five minutes

Paste this into a shell. It makes a 20-second piece from nothing in a new folder, and prints the folder's name:

```sh
cd "$(mktemp -d ~/phyzome-first.XXXXXX)" && pwd
# An empty project: a title, a tempo, a length, a first layer (8 bars at 96 BPM is 20 s).
phyzome new song.json '{"title":"First piece","bpm":96,"bars":8,"layers":[{"id":"chords","voice":"poly"}]}'
# Three more layers in one edit.
phyzome edit song.json '[{"op":"add_layer","id":"bass","voice":"round"},{"op":"add_layer","id":"kick","voice":"thump"},{"op":"add_layer","id":"hat","voice":"tick"}]'
# Notes: broken chords (D minor, then B-flat), a bass on each chord's root, kick and hats.
phyzome edit song.json '[{"op":"pattern","pattern":{"layer":"chords","start":0,"end":16,"step":0.5,"chord":[50,57,62,65],"order":"up","vel":70}},{"op":"pattern","pattern":{"layer":"chords","start":16,"end":32,"step":0.5,"chord":[46,53,58,62],"order":"up","vel":70}},{"op":"pattern","pattern":{"layer":"bass","start":0,"end":16,"step":2,"key":38,"vel":90}},{"op":"pattern","pattern":{"layer":"bass","start":16,"end":32,"step":2,"key":34,"vel":90}},{"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":33,"rhythm":"Xxxx","vel":96,"accent":112}},{"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":80,"rhythm":".x","vel":60}}]'
# Hear the first two bars, then deliver exactly 20 seconds at -16 LUFS with a fade.
phyzome audition song.json first-bars.wav '{"start":0,"end":8}'
phyzome deliver song.json first-piece.wav '{"seconds":20,"target_lufs":-16}'
# Stems and MIDI too, and a measurement of the mix.
phyzome render song.json first-render
phyzome diagnose song.json first-render/mix.wav > first-render/diagnose.json
```

Play `first-piece.wav` in that folder. `first-render/` holds `mix.wav`, one WAV per layer in `stems/` and the notes in `song.mid`; a render is the score plus a four-second tail for echoes to die away (24 s here; a score of dry WAV clips alone gets no tail), while `deliver` writes exactly the seconds you ask for, with a fade. Every edit was one undo step (`phyzome undo song.json`), and every command printed what it wrote. To change one part, edit and audition again: only the changed layer is synthesized again, so that takes about a second.

That speed comes from the stem cache, which keeps each layer's audio in `$XDG_CACHE_HOME/phyzome`, by default `~/.cache/phyzome`. One long render can put hundreds of megabytes there; it never grows past 1 GB (`PHYZOME_CACHE_MAX_BYTES` changes the cap), and `phyzome cache clear` empties it at any time. See [the stem cache](docs/cache.md).

The [command reference](COMMANDS.md) has longer recipes: an exact length with moments that must land on given seconds, comparing two versions at matched loudness, editing an existing score or MIDI file.

## How an agent learns it

The binary carries its own instructions, so an agent needs nothing but the installed `phyzome`:

- `phyzome` or `phyzome --help` says, in one line, to run `phyzome skill`.
- `phyzome skill` prints the working instructions, by task: start a piece, change one part and listen, fit a length and marked moments, deliver, compare versions.
- `phyzome guide` lists deeper topics (voices, mixing, space, rhythm, harmony, endings, loops, measuring and more) and `phyzome guide TOPIC` prints one.
- `phyzome schema` describes the project file and every command's JSON input as JSON Schema, with limits and examples. A wrong field is refused with an error that names it, where it is and what is allowed.
- The installer writes the same skill to `~/.claude/skills/phyzome/SKILL.md` (Claude Code; OpenCode reads it too), to `~/.agents/skills/phyzome/SKILL.md` when `~/.codex` exists (Codex), or to OpenCode's own folder when it is the only one present. `phyzome skill install AGENT` does it on request; `phyzome skill targets` shows where.

To try it, tell your agent: "Use the phyzome command to make a 30-second piece and deliver it as a WAV."

## What it does and does not do

- **Does:** synthesized voices and WAV clips (cut, stretched, retuned, ducked under speech), patterns and recipes for writing parts, automation, per-layer effects, tempo changes within a piece, undo and redo, named takes, loudness-matched A/B auditions, exact-length deliveries at a target loudness, MIDI export and import, and for a recording: loudness and cut-point measurements, sung-pitch detection, scale correction and harmony parts.
- **Does not:** overwrite source recordings, write MP3 or any audio format but WAV (48 kHz, 24-bit, stereo), play live to a sound card, or show a user interface.
- **What is measured, and what is not.** Loudness is ITU-R BS.1770 integrated loudness. `deliver` checks sample peak and 32× estimated true peak (default ceiling −1 dBTP) and refuses rather than clip. Linked limiting is opt-in. Renders are deterministic: the same score gives the same bytes with the same build on the same machine, and a cached reprint gives the same bytes as a full one. Nobody has run formal listening tests: the guidance gives measured starting points, not judgements of how good something sounds. An agent cannot listen, so the person should.

## Platforms

- **Released binaries:** Linux on x86_64 with glibc 2.34 or newer (for example Ubuntu 22.04, Debian 12, RHEL 9 and newer), and macOS 11 or newer on Apple silicon. The installer refuses older systems rather than install a binary that will not run. Intel Macs, Windows and musl-based Linux get no binary.
- **Bytes across machines:** both the Linux and the macOS binary use the system's math library, so the same binary can render different bytes on machines with different system libraries (a glibc or macOS version) or CPUs; each machine is consistent with itself, render after render and cached or not ([details](docs/install.md#the-same-binary-different-machines)).
- **From source:** Linux and macOS with Rust 1.100 or newer. The minimum may rise in any minor release, with a note in the changelog. Other systems are untested.

## Build from source

In a copy of this repository:

```sh
cargo build --release --locked
./target/release/phyzome --version
cargo test --locked
```

The library also compiles for web pages: [the browser build](docs/browser.md). The tests need nothing but Rust and the crate's locked dependencies. A debug build synthesizes about twenty times slower than a release build, so the tests that render whole pieces run in `cargo test --release --locked`.

## The contract

The promises start with 0.5.1 and hold through 0.7.x: command names and their arguments, the JSON fields of every input and output (none removed, renamed or retyped; new ones may appear) and the exit statuses stay as they are, and every JSON output carries `version`. A project file saved by 0.5.1 or later opens and renders in every later 0.x version; if the format has to change before 1.0, the newer version converts the old file rather than refuse it. The same version renders the same file to the same bytes on the same machine; later versions aim to keep files sounding the same, not bit for bit, and say so when they don't. Exported WAV and MIDI files are standard. Error wording, the text of the skill and guides, timing and the exact bytes of audio across machines are not promised. [docs/contract.md](docs/contract.md) is the full statement; a test pins the commands and outputs. [CHANGELOG.md](CHANGELOG.md) lists what each version changed and how to upgrade.

## Licence

PHYZOME is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option. The licences of the Rust packages built into the binaries are in [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES); `phyzome licences` prints all of them from the installed binary, and the release folders carry the same files beside the binaries.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
