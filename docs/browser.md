# The browser build

The library compiles for `wasm32-unknown-unknown`, so a web page can turn a score into sound without a server and without audio files. There is no command line in that build, and no installer for it: a host links the crate and passes text and samples across. The Rust interface below is new and may change in any 0.x version. [The contract](contract.md) covers the command line, not this.

`phyzome::player::Player` holds one score in memory:

- `open(json)` checks a project as every command does.
- `edit(json)` takes one edit or an array, as `phyzome edit` does: all of them, or an error and no change. Warnings are not returned.
- `cues(beats_per_bar)` returns what `phyzome cues` prints.
- `mix()` returns the samples of `mix.wav`, and `wav()` its bytes.
- `score()` returns the project as `edit` would save it.

It also works in a native build, where `wav()` equals the file `render` writes.

## What is left out

- **Recordings.** A score with clips is refused, and so is an edit that adds one.
- **Files:** saving, undo, takes, the disk cache and exports. The audio of each part is kept in memory instead, so an edit synthesizes only the parts it changes, and the triggers of ducks.
- **`harmony` edits**, which read a project file.
- **Threads.** Parts are made one after another.

## Limits

- **Memory.** Every sounding part is kept whole. In the browser build, a score that would need more than 1536 MiB is refused: about 26 parts of two minutes, or 3 parts of six.
- **The whole mix is made before the first sample is known**, because the common trim depends on all of it. A long song with many parts takes tens of seconds.
- **Not the same bytes as a native build.** The two use different maths functions. On 18 scores, three of them two minutes long, the largest difference was -94.6 dBFS, and in no tenth of a second above -60 dBFS was it less than 81 dB below the music. The browser build repeats its own samples exactly.

## Build it

```sh
rustup target add wasm32-unknown-unknown
cargo build --release --lib --target wasm32-unknown-unknown
```

This compiles the library. A page needs a small `cdylib` crate around it that exports the functions it calls. The project's automatic checks do not build this target yet.
