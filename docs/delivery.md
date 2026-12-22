# Timing and delivery

Sometimes a piece has to last an exact time and hit certain moments: 30 s, with accents at 4.2, 9.5 and 21 s, at −18 LUFS. PHYZOME does the arithmetic and the finishing for that. It does not compose, and it does not know or care what the audio is for: a marker is an id and a time in seconds, nothing more.

| Command | What it does | Writes |
| --- | --- | --- |
| `fit JSON` | Proposes tempos and bar grids that put the markers on grid lines | nothing; reads no project |
| `fit FILE JSON` | Checks a score against the same request: length, every marker, and the loudness of the file `deliver` would write | nothing but [cache](cache.md) entries |
| `cues FILE [JSON]` | Lists sections, bars, beats and note starts; optionally exports note and clip events in sample frames | nothing |
| `deliver FILE OUT.wav JSON` | Writes the finished file: exact length, a controlled ending and checked level | WAV and hidden ownership receipt |

Shaping levels over ranges given in seconds is a recipe, `gain_ranges` (`phyzome guide recipes`, `phyzome schema recipes`), which prints ordinary edit operations.

The [30-second recipe in COMMANDS.md](../COMMANDS.md#deliver-30-seconds-that-hit-five-moments) runs the whole flow: fit, write the score, shape two ranges, check, deliver, read the cues, change one layer and deliver again.

## One request for three commands

`fit JSON`, `fit FILE JSON` and `deliver` read the same JSON object, so the request that passed `fit FILE JSON` can be handed to `deliver` unchanged. Each command refuses the fields it cannot use, with a message naming the command that does. Unknown fields, duplicate fields and `null` are refused, and the request is at most 64 KiB. Errors exit 1 with `{"ok":false,"error":…}` on stderr; success prints one JSON object on stdout and nothing on stderr (unless `PHYZOME_CACHE_LOG=1`).

| Field | Meaning | Default | Used by |
| --- | --- | --- | --- |
| `seconds` | Target length, above 0 and at most 600 | required | all three |
| `markers` | Up to 256 `{"id", "at", "land"?}`; `at` in seconds, `0 <= at <= seconds`; ids are 1–64 letters, digits, `_`, `.` or `-`, each used once | `[]` | all three (`deliver` checks and reports them, but never refuses for them) |
| `tolerance_ms` | How far a marker may be from where it lands, 0.1–1000 ms | 10 | all three |
| `subdivision` | Grid lines per beat: 1 beats, 2 halves, 3 thirds, 4 quarters | 1 | all three |
| `beats_per_bar` | For naming positions as bar and beat, 1–16 | 4 (the MIDI export declares 4/4) | all three |
| `land` | What markers must land on: `grid` (a grid line) or `note` (the start of an audible note). A marker's own `land` overrides it | `grid` | `fit FILE JSON` |
| `bpm_min`, `bpm_max` | Tempo search range, 30–300 | 60, 180 | `fit JSON` |
| `bpm_step` | Tempo resolution: 1, 0.5, 0.1 or 0.01 BPM | 1 | `fit JSON` |
| `count` | Candidates returned, 1–20 | 5 | `fit JSON` |
| `fade_seconds` | Length of the closing fade when the delivery ends before the print; 0 is a hard cut. Must not exceed `seconds` | 1, or the whole file if it is shorter | `fit FILE JSON`, `deliver` |
| `target_lufs` | Integrated loudness to reach with one constant gain, −70 to 0 | none: no gain | `fit FILE JSON`, `deliver` |
| `gain` | Positive linear factor; mutually exclusive with `target_lufs` | 1 (unity) | `fit FILE JSON`, `deliver` |
| `loudest` | As loud as both ceilings allow by one constant gain, without a target or instead of refusing one; excludes `gain` | `false` | `fit FILE JSON`, `deliver` |
| `ceiling_dbtp` | True-peak ceiling, −60 to 0 dBTP | −1, including at unity | `fit FILE JSON`, `deliver` |
| `ceiling_dbfs` | Sample peak ceiling, −60 to 0 dBFS | −1 when `target_lufs` is given or `loudest` is true; otherwise none | `fit FILE JSON`, `deliver` |
| `limiter` | Opt in to linked limiting before PCM conversion | `false` | `fit FILE JSON`, `deliver` |
| `overwrite` | Allow replacing an unverified regular file | `false` | `deliver` only |

**Frames.** A length in seconds is `round(seconds × 48000)` frames, halves rounded away from zero: 30 s is 1,440,000 frames and ⅓ s is 16,000. At constant tempo a beat position is `round(beat × 60 × 48000 / bpm)`. With a tempo map, round the accumulated elapsed frames at the requested beat, not each segment separately. Every time PHYZOME reports in seconds is a frame divided by 48,000, so it is exact for the file.

**Errors are whole frames.** A marker's frame is `round(at × 48000)`, as `deliver` counts; where it lands (a grid line or a note start) is a frame by the renderer's rounding. The error is the difference in frames, `error_frames`, and `error_ms` is that divided by 48, so errors are multiples of 1/48 ms. A marker is **within** the tolerance when `|error_frames| <= tolerance_ms × 48`: at 10 ms, 480 frames is within and 481 is not, whatever floating-point noise the times in seconds carry. `fit JSON` and `fit FILE JSON` decide it the same way.

## `fit JSON`: propose tempos

A calculation, not a composition. For every tempo from `bpm_min` to `bpm_max` in steps of `bpm_step` (at most 27,001 tempos), each marker goes to its nearest grid line, measured on the frames the renderer would use, and its **error** is the grid line's frame minus the marker's frame (positive: the grid line comes after the marker). A marker **lands** when it is within the tolerance **and** a note could sound there: its grid line is before the final barline (`in_score`; a note must start inside the score) and the note's first sample is inside the file. Anything else is a **miss**, listed in `misses` and explained in the marker's `reason`. `all_land` is true only when the top candidate has no miss.

**Ranking.** Fewest misses, then the smallest worst error, then the smallest total error, then the plainer tempo (whole BPM before halves, tenths and hundredths), then the final barline nearest the target end, then the slower tempo. Only one candidate per distinct grid is listed: the same grid lines for every marker and the same number of bars at another tempo is the same notation, so only its best tempo appears. With the default step of 1 BPM every candidate is a whole tempo; ask for 0.1 or 0.01 when no whole tempo lands everything.

**Bars.** Each candidate has whole bars whose final barline is at or before the target end (at least one bar, and never more than the 360 s a score may last). `ending_seconds` is the time from that barline to the target end: the score's 4 s tail covers it when `print_covers_target` is true, and `deliver` pads with silence otherwise. A marker on or after the final barline, in the tail or the padding, is a miss: `{"seconds":600,"markers":[{"id":"late","at":500}]}` gives `in_score:false`, `in_print:false` and a `reason` for every tempo, since no score lasts more than 360 s. So is a marker at the very end of the file: at best it is on the final barline.

```json
{"ok":true,"command":"fit","seconds":30.0,"frames":1440000,"tolerance_ms":10.0,"subdivision":2,"beats_per_bar":4,
 "searched":{"bpm_min":60.0,"bpm_max":180.0,"bpm_step":1.0,"tempos":121},"all_land":false,
 "candidates":[{"rank":1,"bpm":180.0,"frames_per_beat":16000.0,"beats_per_bar":4,"bars":22,"score_beats":88.0,
   "score_frames":1408000,"score_seconds":29.333333333333332,"ending_seconds":0.6666666666666666,
   "print_seconds":33.333333333333336,"print_covers_target":true,"worst_error_ms":33.333333333333336,"misses":["lift"],
   "markers":[{"id":"lift","at":4.2,"score_beat":12.5,"bar":4,"beat":1.5,"frame":200000,"seconds":4.166666666666667,
               "error_frames":-1600,"error_ms":-33.333333333333336,"within":false,"in_score":true,"in_print":true,"lands":false,"reason":null},
              {"id":"turn","at":9.5,"score_beat":28.5,"bar":8,"beat":1.5,"frame":456000,"seconds":9.5,
               "error_frames":0,"error_ms":0.0,"within":true,"in_score":true,"in_print":true,"lands":true,"reason":null},
              {"id":"peak","…":"…","lands":true}]},
  {"rank":2,"bpm":120.0,"bars":15,"…":"…"}]}
```

That request (4.2, 9.5 and 21 s on half beats within 10 ms) cannot be met by a whole tempo from 60 to 180 BPM, and `fit` says so: `all_land` is false and `lift` is named in `misses`. With `"subdivision":4` the same three markers and two more land exactly at 150 BPM. `score_beat` counts beats from 0; `bar` and `beat` count from 1, so beat 1.5 is the "and" of the first beat.

**Tempo maps.** `fit JSON` searches constant tempos without reading a score. Applying a candidate with `{"op":"tempo","bpm":120}` (for a 120 BPM candidate) clears any map but does not resize the score to the proposed bar count. `fit FILE JSON` checks the actual score without editing it. To change the grid, replace the whole map in one undoable edit. On a new four-bar score (the map needs at least eight beats):

```sh
phyzome new song.json '{"title":"Tempo map","bpm":120,"bars":4,"layers":[{"id":"lead","voice":"pluck"}]}' > /dev/null
phyzome edit song.json '{"op":"tempo","bpm":120,"tempo_map":[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240},{"beat":8,"bpm":90}]}'
phyzome cues song.json
phyzome undo song.json
```

This rises from 120 to 240 BPM over four beats, holds until beat eight, then steps to 90. The optional `curve` describes the interval **after** a point; the default is `step`. A ramp needs a next point and is linear in **beats**, not seconds. Before the first point the base `bpm` holds; a point at zero must match it. Use at most 128 strictly increasing positions inside the score, including its endpoints. Each tempo must be 30–300 BPM. A `tempo` edit without `tempo_map` returns to one tempo. Locks protect the entire map.

For a mapped score the constant frame formula above applies only before the first change. Integrate `2880000 / BPM(beat)` from beat zero, then round once per endpoint. A gate crossing a change lasts the difference of those rounded frames. `bpm` and `frames_per_beat` describe the base rate; use `cues` for positions.

The WAV is authoritative: MIDI approximates ramps with step events at ten-tick intervals and marker ticks. Import remains constant-tempo only. A step exactly at the end affects no samples and can round-trip in the embedded score. Changing the MIDI end tick or tempo discards that inert map on import.

CC1, lane and gesture points land at their mapped frames. Curves interpolate in elapsed time between those points, not in beats. Add a point at a tempo boundary if the control should change slope there. Space echoes and a delay set with `delay_sync_beats` use the base BPM, one constant tempo; an LFO set with `lfo_sync_beats` follows the map. A beat-anchored clip moves with the map but does not change playback speed; second-based anchors stay fixed. Splitting or repeating a beat-anchored clip keeps its beat and stores the rest as `beat_offset_frames`, so the pieces move together and stay joined. The right-hand pieces and repeat copies that earlier builds wrote stay placed in seconds and are not repaired. Separately beat-placed clips that touch can gap or overlap after a tempo change, because clip audio does not stretch with tempo. The `gain_ranges` recipe takes one `bpm` and reads no project, so it assumes a constant tempo.

## `fit FILE JSON`: check a score

Reads the score, builds in memory exactly the words `deliver` would write for the same request (from the [stem cache](cache.md), so only changed layers are synthesized) and reports a list of **checks**, each with its own `pass` and numbers, and one overall `pass`. A failed check is still a successful command: exit 0, `"pass":false`. Only an invalid request or an unreadable project is an error.

- **`length`**: passes when the print (score plus the 4 s tail) covers the target. It also says whether the score alone covers it, and what `deliver` would do at the end (the `ending` object below).
- **`marker`**, one per marker: `error_frames` and `error_ms` against what the marker must land on, a `reason` when no note could sound there (on or after the final barline, after the end of the file, or no audible note at all; the check then fails), and both candidates in full: `grid`, the nearest grid line of the score's tempo (bar, beat, frame, error), and `note`, the nearest start of a note on an audible layer (layer, note index, key, velocity, beat, length, frame, error), or null if there is none. A marker on the grid but on an empty beat passes with `land:"grid"` and fails with `land:"note"`: nothing starts there. Notes on muted, empty or zero-gain layers are not candidates. A note silenced by a gain lane still counts; `fit` reads the score, not the audio. Since the nearest note may be a quiet one, `layers_at_marker` lists every audible layer that starts a note within the tolerance (its voice, gain, how many notes, their keys and the highest velocity, and the nearest one's error), so you can judge whether something clearly happens there.
- **`loudness`**: reports measured loudness, peaks, gain and `max_target_lufs` for constant gain under both ceilings. That conservative maximum reserves two PCM words for rounding. A limiter may reach higher. On a measurable refusal, find the element of `checks` with `"check":"loudness"` and copy its `retry` object as the next request. It retains the ending, markers and explicit ceilings, but never grants overwrite permission. `loudest_layers` names up to three layers by sample peak before delivery gain.

## `cues FILE [JSON]`: where everything falls

Lists the tempo and frames per beat, the score and print lengths, every section in `memory.sections`, every bar and every whole beat inside the score, and every note start of every layer (sorted by start, each with its `index` in the layer, `key`, `vel`, `len`, `end_frame` and `end_seconds`). Every position has `beat` (from 0), `bar` and `beat_in_bar` (from 1), `frame` and `seconds`. Layers carry `audible: false` when they make no sound (muted, no notes, or zero gain without a gain lane). Read only.

The project has no time signature. Bars are 4 beats unless you pass `{"beats_per_bar": 3}` (1–16), which only changes how positions are named.

```json
{"ok":true,"command":"cues","rate":48000,"bpm":150.0,"frames_per_beat":19200.0,"beats_per_bar":4,
 "score":{"beats":72.0,"frames":1382400,"seconds":28.8},"print":{"frames":1574400,"seconds":32.8,"tail_seconds":4},
 "sections":[],
 "bars":[{"beat":0.0,"bar":1,"beat_in_bar":1.0,"frame":0,"seconds":0.0},{"beat":4.0,"bar":2,"beat_in_bar":1.0,"frame":76800,"seconds":1.6},"…"],
 "beats":[{"beat":0.0,"bar":1,"beat_in_bar":1.0,"frame":0,"seconds":0.0},{"beat":1.0,"bar":1,"beat_in_bar":2.0,"frame":19200,"seconds":0.4},"…"],
 "layers":[{"id":"accent","voice":"pluck","audible":true,"notes":[
   {"index":0,"key":74,"vel":100,"len":0.5,"beat":0.0,"bar":1,"beat_in_bar":1.0,"frame":0,"seconds":0.0,"end_frame":9600,"end_seconds":0.2},"…"]},"…"]}
```

### Export events for a playback client

On a new score with two notes:

```sh
phyzome new song.json '{"title":"Events","bpm":120,"bars":2,"layers":[{"id":"lead","voice":"pluck"}]}' > /dev/null
phyzome edit song.json '[{"op":"insert","layer":"lead","note":{"beat":0,"len":1,"key":60,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":4,"len":1,"key":64,"vel":90}}]' > /dev/null
phyzome cues song.json '{"beats_per_bar":4,"export":{}}'
phyzome cues song.json '{"beats_per_bar":4,"export":{"seek_frame":24000,"offset_frames":100}}'
```

Only these opt-in requests add `export` to the JSON reply. It contains `version: 1`, the project byte `revision`, both requested settings (default zero), and `events`. Match the revision to [transport prepare](transport.md) and use the prepared WAV's 48 kHz clock. After a seek, request events at the returned `elapsed_frames`. Discard stale transport tokens even if undo restores the revision. No device clock, latency compensation or audio trimming is involved.

Each row identifies `kind` (`note` or `clip`), `layer` id and zero-based `index` within that layer's notes or clips. `absolute_frame` is the original start in the full render. Rows include muted material and are ordered by output start, then project layer order and index. `frame` is inclusive and `end_frame` exclusive. For each endpoint subtract `seek_frame` and add `offset_frames` (signed 32-bit); keep negative results. This changes neither the regular sheet nor `video_ms`. The seek must be between zero and `print.frames` inclusive.

- Notes include `key` and `vel`. Skip earlier onsets, even for held notes. The end is gate-off, not the end of a release. Round both absolute endpoints on the score's tempo map before subtracting.
- Clips use the renderer's placement and playback length, not a beat-scaled source duration. Skip clips ending at or before the seek. Resume crossing clips at the seek: `trim_frames` counts skipped **rendered** frames, not raw source samples for reversed or transformed clips. For example, a clip at [23990,24010) in the second request yields [100,110) with trim 10.

### What "note start" means in the audio

A cue's frame is the frame the renderer starts the note at. Every voice's envelope is exactly zero on that frame, so **the first non-zero sample of a note is the next frame**, cue + 1. This holds for all 13 voices, on the plain render path and on the performance path (lanes, gestures or `performance` present), at awkward tempos (unit tests in `src/audio.rs`). Moving a note by one frame's worth of beats moves its first sample by exactly one frame. For every voice except `poly`, `round` and `velvet` the whole stem then moves by exactly one frame; those three run their LFO on the score's clock, so the shape differs slightly.

In the 24-bit print a slow attack can stay below half a step of the last bit for a few more frames. Measured on the five test scores in `tests/scores` (uncached prints), for the 49 notes with 10 ms of exact silence before them on their own stem:

| Voices | First non-zero word after the cue |
| --- | --- |
| `snare`, `thump`, `rim` | always cue + 1 (20 notes) |
| `lead` | cue + 1 (one note) |
| `bass` | cue + 1 or + 2 (15 notes) |
| `round` | cue + 3 to + 7, median + 4 (11 notes) |
| `velvet` | cue + 6 and + 7 (two notes) |

`kick`, `hat`, `tick`, `pad`, `pluck` and `poly` notes in those scores always follow sound on the same stem, so they are not in the table; a slower attack takes longer to leave the last bit, and a note held at zero by a gain lane makes no sound until the lane opens.

No sound ever came on or before a cue frame where the layer was silent before. A note can still be inaudible where a gain lane holds the layer at zero; `cues` reports the score, not the audio.

## `deliver FILE OUT.wav JSON`: the finished file

Writes one 48 kHz stereo 24-bit WAV of **exactly** `round(seconds × 48000)` frames, from frame 0 of the print, all layers, built with `print_range` over the cached stems. `render` is unchanged; `deliver` is a separate file.

**The ending.** Instead of the fixed 4 s tail:

| Requested length | `ending.kind` | What happens |
| --- | --- | --- |
| shorter than the print, `fade_seconds` > 0 | `fade` | The last `round(fade_seconds × 48000)` frames are multiplied by a straight line that reaches **exactly zero** on the last frame: frame *n* of the last *f* gets `(f − 1 − n) / f`, rounded half away from zero. The default 1 s fade covers the whole file when the file is shorter than 1 s; an explicit `fade_seconds` longer than the file is refused |
| shorter than the print, `fade_seconds` 0 | `cut` | A hard cut: exactly that prefix of `mix.wav` |
| equal to the print | `print` | The print, ending with its own 250 ms fade |
| longer than the print | `padded` | The whole print, then digital silence; `padded_frames` says how much |

The default fade is 1 s. Every delivery's `ending` carries `print_tail_audible`, the print's own `tail_risk` (some layer was still above −80 dBFS in the print's last two seconds), whatever the ending. It concerns the file only when `print_tail_in_file` is true, for `print` and `padded`: then the print's own fade may cut an echo that the silence exposes, and to keep a longer tail you add empty beats to the score. With `fade` or `cut` the print's end is not in the file, so `print_tail_audible` true needs no action; judge that ending by the peaks below. `ending` also reports `last_second_peak_dbfs`, `last_100ms_peak_dbfs` and `ends_at_zero`, so you can see whether the end is clean.

**Loudness and gain.** Metering follows the ending. With neither field, gain is unity. To keep the same multiplier after an edit, copy the exact positive linear `gain` from the first receipt instead of repeating `target_lufs`. To keep integrated loudness instead, repeat the target. The constant-gain search measures quantized candidates, aiming within 0.05 LU. A ceiling shortfall beyond that refuses. If the loudness gate causes jumps, the closest result within 0.5 LU can be used.

**Ceilings.** True peak defaults to −1 dBTP, including at unity. The independent sample-peak ceiling defaults to −1 dBFS with a target or `loudest`, otherwise none. With `"limiter":true`, a peak refusal triggers linked stereo limiting of boosted floating-point samples before conversion to PCM, even at unity. A bounded search must reach the target within 0.05 LU or it still refuses. `gain_reduction_db` gives maximum attenuation and `limited_frames` counts the frames the limiter turned down. A last correction, usually far below a hundredth of a decibel, can lower the whole file by one constant: `limiter_trim_db` gives it, `gain_reduction_db` includes it and `limited_frames` does not count it. All three are zero on exact bypass.

**The loudest that fits.** `"loudest":true` applies the largest constant gain both ceilings allow, the one `max_target_lufs` is measured at, and reports the measured result in `integrated_lufs`. With `target_lufs` as well, a target that fits gives the same file as without `loudest`; one that does not is delivered at the loudest instead of being refused. With `"limiter":true` and a target, the limiter is tried first and the constant gain is the fallback; `limiter` with `loudest` and no target is refused. The response and the loudness check of `fit FILE JSON` add `target_met`: true, false, or null without a target. `"loudest":false` is the same as leaving it out. A file with no measurable loudness is still refused, and so is a target that the −70 LUFS gate makes unreachable below the loudest.

No requested level is silently attenuated. Unattained targets and ceiling violations refuse rather than clip, unless `loudest` asks otherwise.

**Output.** Checks precede synthesis. `.NAME.wav.phyzome-delivery` binds the destination, file identity and digest. Repeating the command replaces an unchanged regular single-link output. Foreign files, including legacy deliveries without proof, require `"overwrite":true`. A foreign receipt blocks either mode. Never use the score, its audio directory, a link or a render tree. Use a trusted directory without concurrent modifications: the lock only coordinates PHYZOME writers. A level refusal leaves the prior WAV intact but may populate cache. Publication and receipt are separate writes: if saving the receipt fails after publication, inspect the new WAV; it may require explicit overwrite next time.

`markers` holds the same checks `fit FILE JSON` makes; a failed marker does not stop delivery. Without limiting, each word is `round(round(print word × fade) × gain)` (halves away from zero). `synthesized`, `reused` and `silent` cover every layer; the result is the same with `PHYZOME_CACHE=off`.

## The loudness meter

`src/loudness.rs` measures ITU-R BS.1770-4 integrated loudness on 48 kHz stereo using K-weighting, complete 400 ms blocks every 100 ms, the −70 LUFS absolute gate and a relative gate 10 LU below the surviving mean. Delivery also measures `true_peak_dbtp` on final words at 32× with a 96-tap Blackman-windowed sinc, both channels and zero extension beyond the boundaries. Silence reports null. This is a finite-grid estimate, not an analog guarantee.

When no block passes the absolute gate (shorter than 400 ms, digital silence, or below −70 LUFS throughout) the integrated loudness is undefined; libebur128 reports −∞, and PHYZOME reports `null`. `deliver` refuses a `target_lufs` for such a file.

It is used by `fit FILE JSON` and `deliver`, by `diagnose FILE MIX.wav`, which now also reports `loudness` (integrated loudness and sample peak of the whole file, tail included), and by the loudness-matched [A/B audition](takes.md#ab-audition).

It was checked against libebur128 1.2.6 on the `mix.wav` of each of the test scores in `tests/scores`:

| Score | libebur128 | PHYZOME |
| --- | ---: | ---: |
| `ensemble` | −19.2353 | −19.2353 |
| `analog` | −16.7559 | −16.7559 |
| `motion` | −17.8128 | −17.8128 |
| `hot` | −12.1093 | −12.1093 |
| `memory` | −18.7958 | −18.7958 |

PHYZOME and libebur128 differ by less than 0.000001 LU on every print, and agree on the sample peak, on excerpts of 0.3 s and 0.399 s (both undefined), 0.4 s (one block), 1, 3 and 10 s, and on silent files.

## Video reference

To line up a score with a cut, store one optional `video` object in the project. On a new score:

```sh
phyzome new song.json '{"title":"Picture","bpm":120,"bars":2,"layers":[{"id":"lead","voice":"pluck"}]}' > /dev/null
phyzome edit song.json '{"op":"video","path":"media/Scene 01.mov","offset_ms":-500}'
phyzome cues song.json
phyzome edit song.json '{"op":"clear_video"}'
```

Both fields are required. `offset_ms` is a signed 32-bit integer. **Video seek time = elapsed timeline time + offset**, in milliseconds. With −500, the first half-second of music precedes the picture; at 500 ms seek to zero. With +250, start 250 ms into the picture. This never shifts the music.

`cues` includes `video` and adds `video_ms` to bar and beat positions, section endpoints and note starts. It takes whole elapsed milliseconds from the tempo-aware frame position (round down), then adds the offset. A negative result is `null`, not frame zero. There is no end-of-video check. Without a reference these fields are absent.

The path is relative to the score's directory. PHYZOME records the name, not the file: it never opens, copies or plays the video. Move the relative media tree with the project. Like other project metadata, the name travels in native MIDI patch data and takes. `take mix` keeps the base reference. Use `diff`, `undo` and `redo` as for other edits.

Use 1–255 ASCII bytes total. Separate nonempty names with `/`. Each name allows letters, digits, `.`, `_`, `-` and internal spaces. No trailing dots, `.` or `..` segments, absolute paths, backslashes or Windows device names (including COM0–9 and LPT0–9, even with extensions). No extension is required.

## What it does not do

- **No dither.** Converted words are rounded.
- **No silent attenuation.** An unattained target is refused, or reported with `"target_met":false` under `loudest`.
- **No automatic tempo changes.** `fit` checks a mapped score but never writes a map.
- **No video processing or playback**, and no brief format. Markers are ids and times.
- **No composing.** `fit` proves timing and loudness, not that the music suits its purpose. That still needs a person.
- **A note is not a sound.** `fit FILE JSON` and `cues` read the score; a note silenced by a gain lane still counts as a note start.

## What it costs

`fit JSON` searches at most 27,001 tempos. `fit FILE JSON` and `deliver` read cached or synthesized layers, then measure loudness and true peak. The 32× true-peak measurement adds work compared with 0.6.0, especially when the optional limiter tries several gain settings. The cost depends on the signal.
