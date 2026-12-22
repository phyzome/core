# Stem cache

The cache log reports engine identification once in `engine_ms`, outside each layer's `ms`. A hit still includes keying, reading and checking the entry. Use `result` and `verified` to distinguish reuse from verification, not a time threshold.

An outline has at most 364 windows: the score limit is 360 seconds (six times the BPM in beats), plus up to four seconds of tail. Even on a hit, `levels` checks the project's audio assets first.

`levels FILE` stores compact one-second stereo peaks separately from audio, using a distinct key derived from the same layer and render inputs. The first request synthesizes active layers even if a full stem is cached. A warm outline hit skips both synthesis and scanning. Silent shortcuts need no entry. The same checks, disk budget and eviction apply; `PHYZOME_CACHE_LOG=1` shows `kind: "outline"` per layer on stderr. In normal mode `synthesized` lists the misses; verify mode also regenerates hits. The measurement excludes ducking and common trim so changing one gain does not change another layer's outline. Changing print length, tempo, seed or engine can invalidate all layers.

`render`, `preview` and [`audition`](audition.md) keep each layer's synthesized audio on disk, so a reprint only synthesizes the layers that changed. A cached print is **the same bytes** as an uncached one: the cache stores what the synthesizer produced for one layer before the common trim, and the trim, 24-bit quantization, stem files and mix are computed again on every print exactly as before.

On a small desktop machine with four threads, reprinting the six-layer example score of [range audition](audition.md#try-it) (eight bars at 96 BPM, a 24-second print) took about 1.1 s with nothing changed, 1.2 s after a bass change and 1.5 s after a change to its pad, its costliest layer; with the cache off it took about 1.6 s. The saving is small on a short, light score like this one and grows with the score's length and the cost of its layers. A four-bar [`audition`](audition.md) of it took about 0.3 s, and 0.4 s after the bass change. [Takes](takes.md) of one score share their unchanged layers here, so an A/B of two takes synthesizes only the layers that differ. Times depend on the machine and the score.

## Settings

All settings are environment variables. An unknown value is refused with an error rather than guessed at.

| Variable | Values | Default |
| --- | --- | --- |
| `PHYZOME_CACHE` | `on`, `off`, `verify` | `on` |
| `PHYZOME_CACHE_DIR` | an absolute directory without `..` | `$XDG_CACHE_HOME/phyzome`, else `$HOME/.cache/phyzome` |
| `PHYZOME_CACHE_MAX_BYTES` | whole number of bytes | `1000000000` (1 GB) |
| `PHYZOME_CACHE_LOG` | `0`, `1` | `0` |

- **`off`** synthesizes every layer and writes the same bytes as a cached print. No cache directory is resolved, created or read. The other `PHYZOME_CACHE*` variables are still validated, so an invalid value is still an error.
- **`verify`** synthesizes every layer it found in the cache again and compares the two bit for bit, audio and meters. Any difference stops the command with an error naming the layer, the entry and the directory. Nothing is repaired silently. Use it after an upgrade, or whenever a print sounds wrong.
- An entry holds one layer's whole print as 32-bit stereo samples, about 384 KB per second of print: 9.2 MB for a 24-second print, 38 MB for a 100-second one. The default cap holds about 26 layers of a 100-second print.

### Several layers at once

Layers that the cache does not hold are synthesized side by side: up to four at a time, no more than the machine has cores, and only as many as fit in 512 MiB. Pitched and stretched recordings need more while they are made, so a print with one gets fewer. A print of two minutes gets four, one of six minutes two. They are still stored, reported and summed in the order of the score, so the bytes do not depend on how many there were. In the log, `ms` of such a layer is the time the print still had to wait for it, which can be close to nothing.

A print needs more memory for this. On a laptop with twelve cores and an empty cache, a song of two minutes and sixteen layers took 525 MB instead of 219 MB, and one of nearly six minutes 1.1 GB instead of 619 MB.

### When the cache fails the command, and when it only steps aside

- **The command fails, by design,** for an invalid value of any `PHYZOME_CACHE*` variable, and when the cache directory overlaps the work: inside an export, equal to the render destination or inside it, containing the destination, or containing the project file. `preview` applies the same rule to its output file. Nothing is written in these cases.
- **The command runs uncached and says why in the log's `notes`** when no location can be determined, the directory cannot be created, it is not one the cache may adopt (below), or the engine cannot be identified (on Linux, `/proc` cannot be read; on macOS, a required `sysctl` value or a system version file cannot be read). The print is then exactly the uncached print.
- **A single entry is not stored, with a note,** when it would leave less than the free-space reserve, when it would not fit under the cap, or when writing it fails (permission denied, disk full). The print is unaffected.

### Which directory the cache adopts

A cache directory holds files that decide what you hear, so it must be private and dedicated:

- **Created by PHYZOME.** A missing directory is created with mode `0700` (missing parents get the usual permissions) and tagged.
- **Or an existing directory that is owned by you, not writable by group or others, and either empty or already tagged by PHYZOME.** The tag is `CACHEDIR.TAG` with PHYZOME's exact contents. An empty directory is tagged on first use. Anyone who could write to the directory could plant an entry that passes every integrity check but holds the wrong audio, and a cache tag in a directory with other files would make backup tools skip them.
- **Anything else is left untouched:** nothing is written into it, and its permissions are not changed. `cache status` says why (`usable:false` and a `reason`) and `cache clear` refuses it.
- The rules apply to the real directory, so `PHYZOME_CACHE_DIR` or the default location may be a symlink. A symlink whose target does not exist is not followed; create the target first, private: `mkdir -m 700 TARGET`. A plain `mkdir` with a umask of `002` gives mode `0775`, which is refused.

### Free space

Before each entry is written, the cache's filesystem must have room for the entry plus a reserve of **1 GiB** (1,073,741,824 bytes), so the cache never takes the space an export needs. A print larger than that, up to the limit of 3 GiB, raises the reserve to its own size: one 24-bit stereo WAV takes 288,000 bytes a second, and a print has one per layer plus the mix. If free space cannot be read, nothing is stored.

## Seeing what happened

`PHYZOME_CACHE_LOG=1` writes one JSON line to **stderr** after a successful `render`, `preview` or `audition`. `render` prints it after the `PHYZOME_METERS` line if both are set; `preview` and `audition` print no meters line. `audition` also reports `synthesized`, `reused` and `silent` in its own response, in every mode, so a caller does not need the log for that:

```json
{"phyzome_cache":{"mode":"on","dir":"/…/phyzome","max_bytes":1000000000,"engine":"6f82…","engine_ms":4.8,
 "layers":[{"layer":"pad","pass":1,"key":"0aaa…","result":"hit","ms":42.8},
           {"layer":"bass","pass":1,"key":"21c5…","result":"miss","stored":true,"ms":603.3},
           {"layer":"snare","pass":1,"key":"c1a2…","result":"rejected","reason":"payload hash mismatch in chunk 3","stored":true,"ms":492.9},
           {"layer":"hat","pass":1,"result":"silent","ms":0.0}],
 "hits":1,"synthesized":["bass","snare"],"evicted":0,"temp_files_removed":0,"notes":[]}}
```

- `result` is `hit` (read from the cache and checked), `miss` (synthesized), `rejected` (an entry existed but was unusable; `reason` says why; synthesized again and replaced), `silent` (muted, no notes, or zero gain without a gain lane: nothing to synthesize or store) or `uncached` (no usable cache).
- `synthesized` lists every layer that was synthesized in this command. After a one-layer edit it should name only that layer.
- A layer can appear more than once in a pass: once for its own stem, and once for each duck that listens to it for its loudness. If a layer it ducks stands earlier in the score, its first line is that read. A duck with `length_ms` needs only the notes of its triggers and adds nothing here.
- `pass` is 2 for the second pass of a print that needed a common trim. That pass reads the first pass's entries back instead of synthesizing again.
- `stored:false` means the entry would not fit under the cap without evicting an entry this command is using.
- `verified:true` marks hits that verify mode re-synthesized and compared.
- `notes` reports problems such as an unwritable directory.

`phyzome cache status` prints the location, mode, entry count, bytes in use, cap and engine identity. When the engine cannot be identified it reports `usable:false`, `engine:null` and the reason, because every command then runs uncached. `phyzome cache clear` deletes every entry. Both use the same environment variables and never create the directory.

## What makes an entry

The **key** is BLAKE3 over:

- the cache format version;
- the **engine** (below);
- the layer exactly as loaded, every field included (`{:?}` of the in-memory layer after `store::load` normalization: defaults the JSON omits, `None` and `Some(default)` told apart, every float to the bit);
- the print length in frames, the exact frames-per-beat value (the tempo) and the project seed.

Other layers, the title, sections, memory and locks are not in the key: they cannot change one layer's synthesized audio. Changing any of them reuses the cached layers.

The **engine** identifies the code that makes the samples:

- a build revision computed by `build.rs`: a hash of every file in `src/`, `build.rs`, `Cargo.toml`, `Cargo.lock`, the `rustc -vV` output, the target, the profile and optimization level, `RUSTFLAGS` (without `--remap-path-prefix`, which only changes path strings) and target features. Any source change, even a comment, starts a new set of entries. Debug and release builds never share entries;
- at run time on Linux, the contents of the running executable and of every shared library mapped into the process (`libm` computes `sin`, `exp` and `powf` and picks CPU-specific code paths), the CPU model and flags, and `GLIBC_TUNABLES`;
- at run time on macOS, where `libm` lives in the dyld shared cache rather than in a file that can be hashed: the executable's contents, the OS build and kernel version (`kern.osversion`, `kern.version`), the system version files (including a security response's), the name, inode, size and modification time of every `dyld_shared_cache_*` file (on Apple silicon the arm64e cache and the x86_64 one used under Rosetta, each with its numbered subcaches and `.map`; not the `aot_shared_cache.*` files) in `/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld` (macOS 13 and later) or `/System/Library/dyld` (earlier), of which at least one must exist, else every command runs uncached; the CPU (`machdep.cpu.brand_string`, `hw.cpufamily` and related `sysctl` values) and any `DYLD_*` variable. A release links only system libraries, which the Mac build checks. Two weak points: the executable is read by path, so a binary replaced while a command runs is hashed instead of the running one (its build revision still differs unless it is the same source and toolchain), and a system update that changed `libm` without changing any of these would reuse stale entries. `verify` mode catches both;
- on any other system the engine is unknown and every command runs uncached.

So a cache is specific to one build on one machine. Don't copy it between machines.

## What is checked

An entry is a fixed-layout file named `<key>.stem`:

| Bytes | Content |
| --- | --- |
| 0–7 | `PHYZSTEM` |
| 8–11 | format version (1), little-endian |
| 12–15 | frames per chunk (131,072, 1 MiB of payload) |
| 16–23 | frames |
| 24–55 | key |
| 56–67 | the layer's three meters as `f32` bit patterns |
| 68–71 | zero |
| 72… | BLAKE3 of each payload chunk, 32 bytes each |
| next 32 | BLAKE3 of all header bytes before it |
| rest | the pre-trim audio: left and right `f32`, little-endian, frame by frame |

Before any byte is used, the reader checks that the file has exactly the expected size, that the header hash matches, that the format, chunk size, frame count and key are the expected ones, and that every payload chunk matches its hash. Anything else is a rejection: the layer is synthesized again and the entry replaced. A later range read only needs to check the chunks it touches.

## Concurrency and eviction

- Entries are written to a temporary file in the cache directory and renamed into place, so a reader never sees a partial entry. Readers take no lock; an entry that disappears between lookup and read is a miss. Entries are not fsynced: integrity is checked on every read instead. Exports and project files keep their full durability.
- Writes and eviction hold an advisory lock on the `lock` file. A temporary file seen under the lock was left by a killed process and is deleted. Entries and the lock are opened without following links and without blocking, so a FIFO or device in their place is rejected rather than waited on.
- Eviction is least recently used: a hit updates the entry's modification time. Before writing, entries are evicted until the new one fits under the cap. An entry this command has read or written is never evicted by it. If evicting everything else would still not make room, nothing is evicted and the new entry is not stored. The cap counts every file directly in the directory: the entries, `lock` and `CACHEDIR.TAG` (an adopted directory holds nothing else). After each command the total is at or under the cap, unless the entries this command used are alone larger than the cap, which can only happen after the cap was lowered; the next command trims the rest.
- The directory also holds `CACHEDIR.TAG`, so backup tools can skip it.

## What is and is not guaranteed

- **Guaranteed:** every byte of cached audio used by a command was integrity-checked by that command. A missing, short, damaged or mismatched entry is never used.
- **Guaranteed:** with an intact cache, a print is byte-identical to the same build's uncached print, cold, warm and after a one-layer edit; `tests/cache.rs` and `tests/scores.rs` check it.
- **Not guaranteed by the integrity checks:** an entry that is internally consistent but holds the wrong audio for its key, for example one planted by hand or written by a build whose output depends on something outside the key. Only your account (or root) can write to an adopted directory, so planting one needs that access. `verify` mode catches it.
- **Not shareable:** entries are tied to one executable, its libraries and the CPU.

## Changing the engine

If a change can affect a layer's samples, nothing needs to be done: the build revision changes with any source file. Anyone adding an input to `layer_audio` beyond the layer, frame count, frames per beat and seed must add it to the key in `src/audio/cache.rs`.
