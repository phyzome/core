# Timing and delivery

Sometimes a piece has to last an exact time and hit certain moments: 30 s, with accents at 4.2, 9.5 and 21 s, at −18 LUFS. PHYZOME does the arithmetic and the finishing for that. It does not compose, and it does not know or care what the audio is for: a marker is an id and a time in seconds, nothing more.

| Command | What it does | Writes |
| --- | --- | --- |
| `fit JSON` | Proposes tempos and bar grids that put the markers on grid lines | nothing; reads no project |
| `fit FILE JSON` | Checks a score against the same request: length, every marker, and the loudness of the file `deliver` would write | nothing but [cache](cache.md) entries |
| `cues FILE [JSON]` | Lists sections, bars, beats and note starts; optionally exports note and clip events in sample frames | nothing |
| `deliver FILE OUT.wav JSON` | Writes the finished file: exact length, a controlled ending, gain to a target loudness | one new WAV |

Shaping levels over ranges given in seconds is a recipe, `gain_ranges` (`phyzome guide recipes`, `phyzome schema recipes`), which prints ordinary edit operations.

The [30-second recipe in COMMANDS.md](../COMMANDS.md#deliver-30-seconds-that-hit-five-moments) runs the whole flow: fit, write the score, shape two ranges, check, deliver, read the cues, change one layer and deliver again.

## One request for three commands

`fit JSON`, `fit FILE JSON` and `deliver` read the same JSON object, so the request that passed `fit FILE JSON` can be handed to `deliver` unchanged. Each command refuses the fields it cannot use, with a message naming the command that does. Unknown fields, duplicate fields and `null` are refused, and the request is at most 64 KiB. Errors exit 1 with `{"ok":false,"error":…}` on stderr; success prints one JSON object on stdout and nothing on stderr (unless `PHYZOME_CACHE_LOG=1`).

| Field | Meaning | Default | Used by |
| --- | --- | --- | --- |
| `seconds` | Target length, above 0 and at most 300 | required | all three |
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
| `ceiling_dbfs` | Sample peak the delivery must not exceed, −60 to 0 | −1 when `target_lufs` is given; otherwise none | `fit FILE JSON`, `deliver` |

**Frames.** A length in seconds is `round(seconds × 48000)` frames, halves rounded away from zero: 30 s is 1,440,000 frames and ⅓ s is 16,000. At constant tempo a beat position is `round(beat × 60 × 48000 / bpm)`. With a tempo map, round the accumulated elapsed frames at the requested beat, not each segment separately. Every time PHYZOME reports in seconds is a frame divided by 48,000, so it is exact for the file.

**Errors are whole frames.** A marker's frame is `round(at × 48000)`, as `deliver` counts; where it lands (a grid line or a note start) is a frame by the renderer's rounding. The error is the difference in frames, `error_frames`, and `error_ms` is that divided by 48, so errors are multiples of 1/48 ms. A marker is **within** the tolerance when `|error_frames| <= tolerance_ms × 48`: at 10 ms, 480 frames is within and 481 is not, whatever floating-point noise the times in seconds carry. `fit JSON` and `fit FILE JSON` decide it the same way.

## `fit JSON`: propose tempos

A calculation, not a composition. For every tempo from `bpm_min` to `bpm_max` in steps of `bpm_step` (at most 27,001 tempos), each marker goes to its nearest grid line, measured on the frames the renderer would use, and its **error** is the grid line's frame minus the marker's frame (positive: the grid line comes after the marker). A marker **lands** when it is within the tolerance **and** a note could sound there: its grid line is before the final barline (`in_score`; a note must start inside the score) and the note's first sample is inside the file. Anything else is a **miss**, listed in `misses` and explained in the marker's `reason`. `all_land` is true only when the top candidate has no miss.

**Ranking.** Fewest misses, then the smallest worst error, then the smallest total error, then the plainer tempo (whole BPM before halves, tenths and hundredths), then the final barline nearest the target end, then the slower tempo. Only one candidate per distinct grid is listed: the same grid lines for every marker and the same number of bars at another tempo is the same notation, so only its best tempo appears. With the default step of 1 BPM every candidate is a whole tempo; ask for 0.1 or 0.01 when no whole tempo lands everything.

**Bars.** Each candidate has whole bars whose final barline is at or before the target end (at least one bar, and never more than the 120 s a score may last). `ending_seconds` is the time from that barline to the target end: the score's 4 s tail covers it when `print_covers_target` is true, and `deliver` pads with silence otherwise. A marker on or after the final barline, in the tail or the padding, is a miss: `{"seconds":300,"markers":[{"id":"late","at":250}]}` gives `in_score:false`, `in_print:false` and a `reason` for every tempo, since no score lasts more than 120 s. So is a marker at the very end of the file: at best it is on the final barline.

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

CC1, lane and gesture points land at their mapped frames. Curves interpolate in elapsed time between those points, not in beats. Add a point at a tempo boundary if the control should change slope there. Space echoes use the base BPM, one constant tempo. A beat-anchored clip moves with the map but does not change playback speed; second-based anchors stay fixed. Splitting or repeating a beat-anchored clip keeps its beat and stores the rest as `beat_offset_frames`, so the pieces move together and stay joined. The right-hand pieces and repeat copies that earlier builds wrote stay placed in seconds and are not repaired. Separately beat-placed clips that touch can gap or overlap after a tempo change, because clip audio does not stretch with tempo. The `gain_ranges` recipe takes one `bpm` and reads no project, so it assumes a constant tempo.

## `fit FILE JSON`: check a score

Reads the score, builds in memory exactly the words `deliver` would write for the same request (from the [stem cache](cache.md), so only changed layers are synthesized) and reports a list of **checks**, each with its own `pass` and numbers, and one overall `pass`. A failed check is still a successful command: exit 0, `"pass":false`. Only an invalid request or an unreadable project is an error.

- **`length`**: passes when the print (score plus the 4 s tail) covers the target. It also says whether the score alone covers it, and what `deliver` would do at the end (the `ending` object below).
- **`marker`**, one per marker: `error_frames` and `error_ms` against what the marker must land on, a `reason` when no note could sound there (on or after the final barline, after the end of the file, or no audible note at all; the check then fails), and both candidates in full: `grid`, the nearest grid line of the score's tempo (bar, beat, frame, error), and `note`, the nearest start of a note on an audible layer (layer, note index, key, velocity, beat, length, frame, error), or null if there is none. A marker on the grid but on an empty beat passes with `land:"grid"` and fails with `land:"note"`: nothing starts there. Notes on muted, empty or zero-gain layers are not candidates. A note silenced by a gain lane still counts; `fit` reads the score, not the audio. Since the nearest note may be a quiet one, `layers_at_marker` lists every audible layer that starts a note within the tolerance (its voice, gain, how many notes, their keys and the highest velocity, and the nearest one's error), so you can judge whether something clearly happens there.
- **`loudness`**: the integrated loudness and sample peak of that delivery, `before_gain` (after the ending, before any gain), the `gain` and `gain_db` it applies, and `max_target_lufs`: the loudness **measured** at the largest gain the ceiling allows (`max_target_ceiling_dbfs`, the default −1 dBFS when no ceiling applies). Asking for exactly that figure delivers. The check fails where `deliver` would refuse (below), with the numbers (`lufs_at_ceiling` and `estimated_peak_dbfs_at_target`, or `closest_lufs` and `closest_gain_db`) and a `reason` that also names the layers with the highest sample peaks; a read-only command never says anything was written. `loudest_layers` gives those layers and peaks (at most three, after the common trim, before the delivery gain) in every loudness check: the layer to turn down first when the ceiling is what stops a target.

```json
{"ok":true,"command":"fit","pass":false,"bpm":150.0,"frames_per_beat":19200.0,"seconds":30.0,"frames":1440000,"tolerance_ms":10.0,
 "checks":[
  {"check":"length","pass":true,"frames":1440000,"score_frames":1382400,"print_frames":1574400,"score_covers_target":false,"ending":{"kind":"fade","…":"…"}},
  {"check":"marker","id":"lift","at":4.2,"land":"note","pass":true,"error_frames":0,"error_ms":0.0,"tolerance_ms":10.0,"reason":null,
   "grid":{"score_beat":10.0,"bar":3,"beat":3.0,"frame":192000,"seconds":4.0,"error_frames":-9600,"error_ms":-200.0},
   "note":{"layer":"accent","index":1,"key":74,"vel":100,"beat":10.5,"len":0.5,"frame":201600,"seconds":4.2,"error_frames":0,"error_ms":0.0}},
  {"check":"marker","id":"turn","at":9.5,"land":"grid","pass":false,"error_frames":4800,"error_ms":100.0,"reason":null,"…":"…"},
  {"check":"marker","id":"end","at":30.0,"land":"grid","pass":false,"error_frames":0,"error_ms":0.0,
   "reason":"on or after the final barline: no note can start there","…":"…"},
  {"check":"loudness","pass":true,"target_lufs":-18.0,"ceiling_dbfs":-1.0,"gain":4.340411272227309,"gain_db":12.75061765382825,
   "before_gain":{"integrated_lufs":-30.75061765382825,"sample_peak_dbfs":-14.93591299401106},
   "integrated_lufs":-17.99999999720166,"sample_peak_dbfs":-2.18529519374512,"requantized":true,
   "max_target_lufs":-16.8147,"max_target_ceiling_dbfs":-1.0,
   "loudest_layers":[{"layer":"accent","peak_dbfs":-17.79},{"layer":"bass","peak_dbfs":-22.53},{"layer":"drone","peak_dbfs":-28.49}]}],
 "common_trim_db":0.0,"synthesized":[],"reused":["drone","bass","accent"],"silent":[]}
```

Here `lift` passes on its note even though the whole-beat grid line is 200 ms away; `turn`, checked against whole beats by default, fails by 100 ms (the score was written on sixteenths, so the request should say `"subdivision":4`); and `end` is exactly on a grid line, but that line is after the score's final barline, so nothing can happen there.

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

**Loudness.** With `target_lufs`, one constant gain is applied to the whole file **after** the ending is shaped, and the words are requantized to 24-bit by rounding half away from zero (no dither). The gain is found by **measuring**: each candidate gain is applied, the resulting words are metered, and the next gain is the current one times the remaining difference, bracketed between the loudest gain found too quiet and the quietest found too loud (at most 12 measurements). This matters for quiet material: loudness is not exactly proportional to gain where 400 ms blocks that were under the −70 LUFS gate enter the measurement once lifted. The test score `tests/scores/ensemble.json` at 0.0025 times its gains (−69.4 LUFS) reaches −20 LUFS only with 51.28 dB of gain, not the 49.43 dB one extrapolation would give. The search stops within 0.05 LU of the target. If the ceiling stops it short of that, the request is refused (below). If gating jumps alone make 0.05 LU impossible, the closest gain within 0.5 LU is used; beyond that the request is refused with the closest loudness reached. Without `target_lufs` no gain is applied: the words are the print's, apart from the ending. `requantized` is true when any word was multiplied and rounded: by a fade or a gain.

**It refuses rather than clips.** No written word may exceed the ceiling: `ceiling_dbfs`, or −1 dBFS when a target is given. The check is made on the final words, separately for each sign, because the signed 24-bit range is asymmetric: at a 0 dBFS ceiling a word may be −8,388,608 but at most +8,388,607. The largest gain that fits is found on the words themselves (a product exactly half a step below the limit rounds away from zero, so the gain steps down until every word fits). If the target needs more, nothing is written, and the error gives the loudness measured at the ceiling, the loudest target that fits (measured, then rounded down to 0.01 LU, so asking for it delivers), an estimate of the peak the target would need, and the layers with the highest sample peaks over the delivered frames, which are the ones to turn down for more room. On the score of the [30-second recipe](../COMMANDS.md#deliver-30-seconds-that-hit-five-moments):

```json
{"ok":false,"error":"deliver: -16.00 LUFS needs a peak of about -0.19 dBFS (sample peak, estimated), above the ceiling of -1.00 dBFS; at the ceiling the delivery measures -16.81 LUFS. Refusing rather than clipping or limiting: the loudest target that fits is -16.82 LUFS (measured -16.8147 at the largest gain the ceiling allows). The layers with the highest sample peaks in these frames (after the common trim, before any delivery gain): accent -17.79 dBFS, bass -22.53 dBFS, drone -28.49 dBFS; lowering the loudest of them leaves room; nothing written"}
```

Levels compared in a refusal are printed with enough decimals (2 to 6) to differ. Without a target, the ceiling is only checked if you give one; the print itself never exceeds −0.54 dBFS, the renderer's limit. There is no limiter and no clipping, and a value is never wrapped: every command writes WAV words through one checked conversion that refuses anything outside the signed 24-bit range.

**Output.** As for [`audition`](audition.md#output-file): `OUT.wav` must end in `.wav`, must not exist, must not be inside an export, and these checks run before any synthesis, so a refused request writes nothing, not even a cache entry. Refusals for loudness come after the stems are read, so they may leave cache entries but never an output file, and the project and its journal are never touched.

```json
{"ok":true,"command":"deliver","version":"0.6.0","seconds":30.0,"frames":1440000,"file_seconds":30.0,"score_frames":1382400,"print_frames":1574400,
 "ending":{"kind":"fade","fade_frames":48000,"fade_seconds":1.0,"cut_frames":134400,"padded_frames":0,"print_tail_audible":false,"print_tail_in_file":false,
           "last_second_peak_dbfs":-20.890159471732147,"last_100ms_peak_dbfs":-66.67703914248216,"ends_at_zero":true},
 "target_lufs":-18.0,"gain":4.340411272227309,"gain_db":12.75061765382825,"integrated_lufs":-17.99999999720166,"sample_peak_dbfs":-2.18529519374512,
 "ceiling_dbfs":-1.0,"before_gain":{"integrated_lufs":-30.75061765382825,"sample_peak_dbfs":-14.93591299401106},
 "requantized":true,"dither":false,"common_trim_db":0.0,
 "markers":[{"check":"marker","id":"lift","at":4.2,"land":"note","pass":true,"error_frames":0,"error_ms":0.0,"…":"…",
             "layers_at_marker":[{"layer":"accent","voice":"pluck","gain":0.4,"notes":1,"keys":[74],"max_vel":100,"error_frames":0,"error_ms":0.0}]},"…"],
 "synthesized":[],"reused":["drone","bass","accent"],"silent":[]}
```

`markers` holds the same checks `fit FILE JSON` makes, one per marker in the request; a failed one does not stop the delivery, so read its `pass`. Every level in the response is measured on the words written; `gain` is the exact factor applied, so each word is `round(print word × fade × gain)`. `synthesized`, `reused` and `silent` cover every layer, as for `audition`: after a one-layer edit, `synthesized` names only that layer, and the re-delivery is byte-identical to a delivery made with a cold cache or with `PHYZOME_CACHE=off`.

## The loudness meter

`src/loudness.rs` implements ITU-R BS.1770-4 integrated loudness for 48 kHz stereo: the standard's two K-weighting biquads at 48 kHz, mean squares over 400 ms blocks every 100 ms (75% overlap), only complete blocks, an absolute gate at −70 LUFS and a relative gate 10 LU below the mean of the blocks that passed it. Left and right have weight 1. It works in `f64` on samples given as fractions of 24-bit full scale, and also reports the **sample peak** in dBFS. It does not compute true peak (no oversampling), so no figure from PHYZOME is labelled dBTP.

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

- **No true peak**, only sample peak. Inter-sample peaks can exceed the ceiling slightly after conversion.
- **No dither** when a gain is applied: words are rounded.
- **No limiter, compressor or clipping.** A target that does not fit is refused.
- **No automatic tempo changes.** `fit` checks a mapped score but never writes a map.
- **No video processing or playback**, and no brief format. Markers are ids and times.
- **No composing.** `fit` proves timing and loudness, not that the music suits its purpose. That still needs a person.
- **A note is not a sound.** `fit FILE JSON` and `cues` read the score; a note silenced by a gain lane still counts as a note start.

## What it costs

`fit JSON` takes milliseconds (27,001 tempos and 256 markers is the bound). `fit FILE JSON` and `deliver` cost what an [`audition`](audition.md#what-it-costs) of the whole print costs: every layer is read from the cache or synthesized, plus one pass of the meter.
