# Changelog

What changed between public versions of PHYZOME. [The contract](docs/contract.md) says what stays the same.

## 0.7.7

23 December 2026. Repairs. Some scores sound a little different, on purpose; which ones, and why, is under "Sounds different". All others render identically.

### Sounds different

- **Recordings played faster than they were made** (a clip with `speed` above 1 and no pitch, stretch or curve; `chop` writes such clips when the score is faster than the break, and for a raised pitch, a climbing roll or a `speed` above 1). What the speed pushes above 24 kHz is now taken out. Before, it came back as wrong, metallic tones lower down. Normal and slower speeds are unchanged. A loud recording, limited to the top, can peak higher after this, and then the print turns the whole song down: by a decibel or two, by more for harsh noise. At a cut without a fade, up to a millisecond of what lies beyond the cut can be heard; a short `fade_in` or `fade_out` hides it. Such clips also take longer to render, about a third of a second for each minute of recording.
- **Recordings with echo, room or lanes, at the very end of the print.** The last quarter of a second fades to zero, as every instrument already did. Before, a room that still rang was cut off, which could click. Recordings without effects are unchanged.
- **Chorus, late in a long song** (`chorus_send`, and `poly` with `space`). Its movement had stood still on a third of all samples after 4:16 and on half of them after 5:50, which roughened bright sounds. It moves evenly now. Early in a song the difference is far below hearing.
- **Long notes on `round`, `poly` and `velvet`.** Their oscillators ran a little off pitch, by up to a quarter of a turn in six minutes, so that a gear locked to the note slowly faded against it. They hold now. In a short note the difference is far below hearing; the longer it is held, the more its waves shift in time.

### Changed

- **Project files say which version saved them.** Every save writes `saved_by`, such as `"saved_by": "0.7.7"`, as the contract promised for the first version that changes how scores sound. **PHYZOME 0.7.6 and older refuse a file with it**, so anyone you share a score with needs 0.7.7. For an older version, copy the file and delete that line in the copy. Files from before open as always and stay as they are until something in them changes. Undo brings back the exact file from before, without the line if it had none. `diff` does not list it. MIDI exports do not hold it.

### Fixed

- **Preview plays a loud single recording.** A score with one recording prints up to full scale; `preview` refused it above 0.94.

### Faster

- **Preview late in a long song.** Seven loops at 340 seconds of a layer with four lanes are ready in about 2.5 seconds instead of 7.

### For players built on the library

`model::Project` has a new field, `saved_by`. Code that builds a project field by field sets it to `None`; saving fills it in.

In `audio::live`, which stays experimental:

- `Setting::write` no longer puts a `bass_mono_hz` between 0 and 40 into a score, which then did not open. It writes the nearer of the two.
- A pulse width no longer jumps when it is first turned while a note sounds.
- The FM amount has two names, a lane and a field. The one turned last is heard. It could stop answering before.
- A layer that the score mutes has no number in `parts` when it ducks another by its notes, so the numbers after it move down.
- `Setting::read` gives no rate in Hz that is not heard when a gesture with one point sets the cycle in beats.
- An effect turned up over a score of nothing but dry recordings no longer fades the end of the recording.
- A part with many moving lanes takes less processor time, about a third less with twenty.

## 0.7.6

23 December 2026. For players built on the library: every number of a sound can be turned while it plays. The command line does not change, and existing scores render identically.

### New

- **Turning what plays.** `audio::live`, the experimental module that plays one layer block by block, takes every setting that is a number while notes sound: echo, room, chorus, EQ, filters, compressor, the drums, envelopes, wobbles, FM, glide and ducks. `shift` moves a control along with the line the score has for it.
- **Groups, ducked layers and recordings play in blocks too.** A part can be turned or muted wherever it plays: by itself, in a group, or as what ducks another.
- `Setting::write` puts a setting into a score's layer, for what has to be rendered again.

### Good to know

- The module stays experimental and may change in any release. Its `Setting` has other names than in 0.7.5, so a player built on that needs changes.
- A recording with voice processing is still rendered in one piece. So are choices such as a wave or a filter kind, and an echo, room or chorus that the layer does not have yet: those are edits.

## 0.7.5

22 December 2026. Faster prints, and effects you can switch off. Existing scores render identically.

### New

- **Effects off and on.** The edit op `effects` switches effects of a layer off or on, or removes them. An effect that is off keeps every setting, lane and gesture link, and the layer sounds as if they were not in the score. It costs no time. See `phyzome guide switches`.

### Changed

- **Faster prints.** Up to four layers that the stem cache does not hold are synthesized at once, and effect settings are worked out again only when a control moves. With an empty cache, two songs of two to three minutes printed in well under half the time, and one of nearly six minutes in about 60% of it. A print with everything in the cache is hardly faster.
- **More memory while printing.** The layers made at once hold up to 512 MiB, so a long song gets fewer of them. The song of nearly six minutes took 1.1 GB at its peak instead of 619 MB. See [the stem cache](docs/cache.md#several-layers-at-once).
- In the cache log, `ms` of a layer is the time the print waited for it.

### Good to know

- The project format stays version 1, but 0.7.4 and earlier refuse a project with an effect switched off.
- The browser build makes one layer at a time, as before.

## 0.7.4

22 December 2026. A browser build, and faster changes in songs that duck. Existing scores render identically.

### New

- **A browser build of the library.** Core compiles to WebAssembly, so a web page can make the sound of a score itself. `player::Player` holds a score in memory, takes edits and returns samples and cue times. It opens no recordings, and refuses a score too large for a browser's memory. Commands and existing renders do not change. See [the browser build](docs/browser.md).

### Changed

- **Ducks reuse their triggers.** A layer that others duck under was synthesized again for every one of them, on every print. When the stem cache holds it, it is now read back instead. The rendered bytes are the same. `PHYZOME_CACHE_LOG` lists these reads, and a trigger can stand earlier in `synthesized`, `reused` and `silent`. Ducks with `length_ms` never needed that audio, and with the cache off nothing changes in speed.

## 0.7.3

22 December 2026. Wobbles that keep time, ducks that keep their length, and vowels. Existing scores render identically.

### New

- **LFO in beats.** The lane `lfo_sync_beats` sets the length of one LFO turn in beats and follows a tempo map. With `hold` points each note can have its own speed. See `phyzome guide wobble`.
- **LFO restarted by notes.** `lfo_restart` in `performance` starts the first LFO again on every new note, `lfo_start` says where in its cycle.
- **Faster LFOs.** `lfo_hz` and `lfo2_hz` go up to 30 Hz instead of 12.
- **Ducks with a length and more triggers.** `length_ms` in `duck` holds the layer down for a set time from the start of each trigger note, however long the drum rings. The dip is smooth and starts slightly early, so with an `attack_ms` of 5 to 10 it is there on the hit and does not tick on a deep bass. `also` names up to seven more triggers.
- **Vowels.** The lanes `vowel_sound` and `vowel_mix` send any layer through a mouth that says "a", "e", "i", "o" and "u" and what lies between.

### Fixed

- The documents on `new` and on takes said 16 layers where the limit is 32.

### Good to know

- A `duck` with a very short attack or release on very low notes can tick, and now gives a warning. What it sounds like has not changed.
- The project format stays version 1, but 0.7.2 and earlier refuse a project that uses one of these, or an LFO above 12 Hz.

## 0.7.2

22 December 2026. Longer and fuller songs, breaks cut from a line of text, and parts that share their effects. Existing scores render identically. One command prints something else: `schema edit`, below.

### New

- **Chopping.** The edit op `chop` cuts any recording into slices and writes them as clips from lines such as `0/4 4/4r 8/4*8^ 12/4t`: reverses, rolls, pitch steps and tape stops, from an even grid, a list of times or names. See `phyzome guide chop`.
- **Groups.** A layer with the voice `group` plays the layers put in it (`group`, `clear_group`), so they share its compressor, drive, filters, level and duck. A print holds the group's stem in place of theirs. See `phyzome guide groups`.
- **Filters on any layer.** The lanes `low_pass_hz`, `high_pass_hz` and `pass_resonance`, recordings included. See `phyzome guide filter`.
- **Longer songs.** Up to six minutes instead of two, 32 layers instead of 16, 2,048 clips in a layer instead of 256 and 4,096 in a score. A print of more than 3 GiB is refused before any work. 16,384 notes and 16,384 lane points instead of 8,192 of each. 1 GiB of converted recordings instead of 512 MiB. The project file still holds 4 MiB, which a song near several of these at once reaches first.
- **Near and far.** The lanes `dry`, `delay_level` and `room_level` set the direct sound and what the sends bring back, so a part can stand far away and a thrown echo can be loud. See `phyzome guide space`.
- **Swing and loose timing.** The edit op `groove` moves notes already written: `swing` for eighths or sixteenths, `late_ms` to lay back or push, `spread_ms` for a small seeded looseness. It writes ordinary notes. See `phyzome guide rhythm`.
- **Repeated keys.** `"cut":true` in `notes` and `pattern` ends an earlier note where a new one takes its key, instead of refusing.
- **Fixed sends and inserts.** `set` takes `room_send`, `eq_db` and every other lane control that had no field, and keeps it as a lane with one point.
- **Velocity ramps.** `delta_to` in the `velocity` op goes evenly from one amount to another, for a roll that grows or a long crescendo.
- **Loudest delivery.** `deliver` takes `loudest` for the highest level that fits under the ceilings, without a target or instead of refusing one.
- **Shorter schema.** `schema edit` prints an index of under 6 KB instead of the whole document (157 KB in 0.7.1), which is now `schema edit full`. `schema edit OP` still gives one operation.

### Fixed

- `limited_frames` counts the frames the limiter turned down. It could report the whole file when only a last constant trim, now told apart as `limiter_trim_db`, had touched the rest. The audio was right.
- Recordings over the total a project can hold are refused as that, not as a broken file.
- An LFO on a noise bed without notes, which has no effect, now gives a warning.

### Good to know

- Renders into one folder no longer refuse each other. Two to the same `DIR`: the one that finishes last stays. A `DIR` named `.phyzome-stage-*` is refused.
- `fit JSON` for more than 124 seconds proposes grids up to the new length, so its answers there differ. A delivery may last ten minutes instead of five.
- MIDI export puts layers past the sixteenth on a second port, and import reads port numbers.
- Building the source as a library shows a new module, `audio::live`, for playing one layer block by block. It is experimental: the command line does not use it, and it may change or go in any release.
- The project format stays version 1, but 0.7.1 and earlier refuse a project that uses a group or one of the new lanes, or that is over their own limits.

## 0.7.1

21 December 2026. New sounds: more ways to shape and move a synth note, a kit that can be tuned, and rougher or rhythmic effects. Nothing was removed, renamed or retyped, and existing scores render identically.

### New

- **Filter.** `set` takes `cutoff_hz` and `resonance`, until now only lanes, and `filter_mode`: `low`, `band` or `high`. The `performance` option `cutoff_tracking` makes a set cutoff follow the key. See `phyzome guide filter`.
- **Oscillators.** `osc_wave` chooses `saw`, `pulse`, `triangle` or `sine`; `pulse_width` sets the pulse on `poly` and `velvet`, fixed or with a lane.
- **LFOs.** A second LFO (`lfo2_hz`, `lfo2_depth`, `lfo2_wave`, `lfo2_target`), the shapes `square`, `sample_hold` and `smooth_random`, and the targets `level`, `pan` and `pulse_width`. See `phyzome guide modulation`.
- **An envelope in each note.** `mod_attack_ms`, `mod_decay_ms`, `mod_sustain` and `mod_release_ms` move pitch, cutoff, resonance, FM index or level. Velocity can move the cutoff, the FM index and the envelope's reach.
- **Bells and breath.** `fm_index` is also a `performance` option, and an envelope on it strikes bright and settles to a sine. `mod_filter` sends the operator through the filter. `noise_level` adds noise inside each note.
- **Drums.** `sweep_semitones` and `sweep_ms` bend each strike of `thump`, `rim` and `tick`. `resonators` takes up to eight modes instead of five, and `resonator_key` lets the bank follow the key.
- **Effects.** The lanes `crush`, `fold` and `hard_clip` on every voice; `delay_sync_beats` sets the echo in beats and `ping_pong` alternates its sides. `noise_resonance` adds a peak to the `continuous` noise bed.
- **Undoing a set filter or width.** The value `"auto"` gives `cutoff_hz`, `resonance` and `pulse_width` back to the voice.
- **Guidance.** New topics `filter` and `modulation`, and a recipe in the skill for transposing a layer in place.

### Good to know

- `band` and `high` make a part quieter, often by 6 dB or more, and are not corrected: use `gain_db`.
- `crush`, `fold` and `hard_clip` alias by design. `fold` and `hard_clip` also add level.
- `delay_sync_beats` follows the base tempo, not a tempo map, and its time is held within 10 to 1500 ms.
- The project format stays version 1, but 0.7.0 and earlier refuse a project that uses any of these additions.
- Refusals that list the allowed controls or values now include the new ones.

## 0.7.0

21 December 2026.

### New and changed

- **Argument forms.** `-` for standard input and `@file` for a file, at every argument that takes JSON. `@file` reads a regular file with exactly one hard link: not a symbolic link, a directory or a device. Both routes read at most one byte over the largest command's own size limit, so a request that `audio snap` accepts as a plain argument — the one position with no size limit of its own — can still be refused through `-` or `@file`; and a live preview reads its edits from standard input, so its request cannot also come from `-`. Those two exceptions aside the three routes are interchangeable, and [the command reference](COMMANDS.md#interface) states the limits in one place.
- **Narrower catalogs.** `params --voice VOICE` lists one voice's controls instead of all of them; `schema edit OP` lists one edit op's shape instead of the whole edit schema.
- **A bare revision.** `diff FILE JSON --revision` prints the bare revision, for guarding an edit without reading the reply.
- **Batched controls.** A `set` op's `values` field changes several of one layer's controls in one operation, with the same result as those controls set one at a time, and refuses what they refuse: an unknown control, a control this layer's voice does not have, a value out of range. It refuses a repeated control, and a repeated `by` inside one control's entry. Every refusal names the control it belongs to, and a value out of range also names the layer. Two things it does not take: `voice`, which resets the layer's patch and so wants an operation of its own, and `gain` together with `gain_db`, which both set the same thing.
- **The `notes` op.** Rows of `beat`, `len`, `key` and `vel`, with `key` as an array for a chord. Rows keep the order they were written in, and the indexes `inspect` prints follow that order.
- **The skill, rewritten around these.** A guarded edit now needs no scripting tool, and `capture`, `replay` and `recipes` are named on the first screen.
- **Two refusals reworded.** A `set` op that names no control asks for `` `param` or `values` ``, and the lists of edit operations a refusal prints now include `notes`. No other refusal of 0.6.1 changed its words.
- **Building from source.** The minimum Rust is now 1.100. The minimum may rise in any minor release.
- **No project-format change.** Existing scores render identically.

## 0.6.1

20 December 2026.

### New and changed

- **Saving on FAT-family drives.** New project files, journals, takes and fresh exports have a fallback for drives without the usual atomic file operations (tested on exFAT, not physical FAT). Existing projects on filesystems with atomic replacement retain that behavior. Where a safe replacement cannot be established, PHYZOME refuses and recommends a new directory; a fallback copy can be visible or incomplete if interrupted, and is not silently cleaned up. Unrecognized companion files remain protected.
- **Deliveries.** `deliver` can replace its own verified, unmodified output without an overwrite flag. Other existing files require `overwrite:true`; foreign receipts, links and conflicting project/media files are still refused. Existing receipts are proof of file identity and contents, not signatures. Replacement writes and syncs the WAV before its receipt, so receipt failure can leave a new WAV unverified.
- **Delivery level and peak safety.** Use a previous delivery's positive linear `gain` instead of `target_lufs` to keep the gain. Omit both to use unity gain; there is no automatic loudness target. Delivery reports true peak measured with 32× oversampling. The default −1.0 dBTP ceiling applies even at unity, separately from the default −1 dBFS sample ceiling with a target. A refusal can offer a reachable loudness retry; it does not accept that retry automatically. Limiting is opt-in with `limiter:true`, and reports maximum gain reduction and affected frames. The bounded search and measured ceiling are not an analog guarantee. This 32× measurement adds work in `deliver` and `fit FILE` compared with 0.6.0, especially during limiter trials.
- **Delivery compatibility note.** In a check of 19 scores delivered near the old ceiling, 4 deliveries changed bytes at the same request, 10 were refused and offered reachable retries, and 5 were unchanged. Even a unity-gain delivery can now be refused if it exceeds the true-peak ceiling. These are delivery changes, not render changes.
- **Parameters and edits.** `params` now includes the 14 previously omitted duck, clip and tempo controls, with their scope and domains. For batches that pass request-level checks, `edit` and `diff` report failing operations in order and save nothing if any operation fails. Successful previews and edits can warn when a requested control has no effect in the final configuration; warnings are advisory, not a complete detector of inaudibility.
- **Relative controls.** A `set` operation on a named layer accepts exactly one of absolute `value` or numeric `by` for `gain_db` and `tone`. Relative `gain_db` multiplies the current linear gain by `10^(by/20)` (zero stays zero; positive gain must stay positive and at most 2). Relative `tone` adds to the current tone within 0–1. Stored score fields are unchanged in form. This does not add wildcard, tempo-factor, transpose or length-relative edits. Floating-point boundary checks can reject a decimal-looking sum just above a limit.
- **Guidance.** The skill now starts with a compact task card, teaches `diff` as read-only preflight before a guarded edit, and clarifies delivery, control and tone/gain guidance. `gain_db` remains an absolute, capped setting unless the relative `by` form is explicitly used.

## 0.6.0

20 December 2026. Nothing that 0.5.1 promised was removed, renamed or retyped. Everything below is an addition.

### New

- **Recordings.** A layer can play WAV clips beside the synth layers. `audio probe` measures a file and `audio import` stages it with the project. The `clip` edit adds, moves, trims, splits, repeats and removes clips, with fades, gain, reverse and tape speed. Pitch and length can also change independently, with curves and an optional vowel correction. See `phyzome guide audio` and `phyzome guide stretch`.
- **Music under speech.** `duck` lowers one layer while another plays. `voice_processing` adds a de-esser and a peak limiter to a recorded layer.
- **A sung line.** `audio pitch` reports the pitch of a single voice. `audio snap` proposes a correction to a scale, hard or gentle, which you apply as an ordinary edit. `harmony` writes a second part as editable clips. See `phyzome guide pitch`, [docs/snap.md](docs/snap.md) and [docs/harmony.md](docs/harmony.md).
- **Cutting.** `audio slices` proposes hit and loop points in a recording. See `phyzome guide slices`.
- **Tempo that changes.** `tempo` takes a `tempo_map` of steps and ramps. `cues` can export note and clip events in frames from any seek point, and a project can carry a `video` reference. See [docs/delivery.md](docs/delivery.md).
- **Synth additions.** A pitch lane in semitones, continuous seeded noise with filter lanes, amplitude, frequency and ring modulation at audio rate, a second oscillator locked to the first at a ratio of two whole numbers, and editable resonators on the kit. See `phyzome guide motion`, `phyzome guide voices` and `phyzome guide drums`.
- **Working on a project.** `summary` prints a short description of a project and `levels` each layer's peaks and gain; `set` takes `gain_db`; `audition` can write two versions as a pair of aligned files to switch between ([docs/audition.md](docs/audition.md)). `watch` reports each saved change with a cursor a program can resume from ([docs/watch.md](docs/watch.md)), and `transport` keeps a play position against a client's clock ([docs/transport.md](docs/transport.md)).

[COMMANDS.md](COMMANDS.md) and `phyzome schema` list every command, edit and field.

### Known limits

- `audio pitch` can report a note an octave too high, with high confidence, when the fundamental is about 30 dB or more below a strong second harmonic. `audio snap` and `harmony` accept that reading, so check the detected octaves first.
- In `harmony`, a note change inside a legato line can count as a gap, and the new part can then land an octave away from where the line before it would lead. Each note is still in the scale. Check the generated part.
- With `max_cents` lowered in `audio snap`, a line that hovers near the limit can alternate between corrected and uncorrected.
- The `ceiling_dbtp` of `voice_processing` is an estimate rather than a bound: an extreme burst near the top of the spectrum measured up to 1.6 dB over it.
- The vowel correction (`formant_preservation`) is partial and lowers the level.
- `audio slices` can place a hit up to about 2 ms early in a file that is not at 48 kHz, and can miss quiet hits that fall in the decay of louder ones.
- `watch` and `transport` lock the project's folder, not the file. Two programs working on projects in the same folder can refuse each other; the second one exits 1 and can try again.
- Splitting or repeating a clip that is placed by beat now keeps the pieces together when the tempo changes (the clip field `beat_offset_frames`). Pieces that an earlier build split or repeated stay where they were and are not repaired. Clips placed separately that only touch can still gap or overlap after a tempo change, because recorded audio does not stretch with tempo.

### Upgrading from 0.5.1

- Run the install line again; it installs the latest version ([docs/install.md](docs/install.md)).
- A project saved by 0.5.1 opens in 0.6.0. In a comparison of 22 projects on one machine, with the same kind of build, 0.6.0 rendered each to the same bytes as 0.5.1.
- A project that uses anything new cannot be opened by 0.5.1, which refuses the fields it does not know. That includes a project in which 0.6.0 has split or repeated a clip placed by beat. A project that uses nothing new still opens in 0.5.1.
- New files appear beside a project only when you use what makes them: `watch` and `transport` create a hidden `.NAME.phyzome-feed`, `audio import` creates the `NAME.audio` folder, and saving a take adds a small file to the takes folder. Keep them with the project.
- The stem cache from 0.5.1 is not reused. The first render of each layer builds it again.
- The install address serves 0.6.0 only. The installer can no longer install 0.5.1; to run it, build it from the source of that version.

## 0.5.1

17 December 2026. The first public release.
