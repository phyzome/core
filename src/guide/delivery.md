# Delivery

Fit length and markers in seconds, tempo maps, cue sheets and the finished WAV.

## Plan: `fit JSON`

`phyzome fit '{"seconds":30,"markers":[{"id":"drop","at":12}],"subdivision":4}'` seeks grid hits (`subdivision` lines per beat). Candidates give `bpm`, `score_beats` (use as `beats` in `new`), `bars`, each marker's `score_beat` and error, and `misses`. `all_land` means the first candidate misses nothing.

The search proposes constant tempos without editing. For misses, try finer `subdivision` or `bpm_step`, wider `tolerance_ms`, or `land` set to `note`.

## Change tempo within a piece

```sh
phyzome edit song.json '{"op":"tempo","bpm":96,"tempo_map":[{"beat":0,"bpm":96,"curve":"ramp"},{"beat":4,"bpm":120},{"beat":8,"bpm":96}]}'
phyzome cues song.json
phyzome undo song.json
```

This accelerates until beat four, holds, then steps back at eight. Default: `step`. A `ramp` changes BPM linearly in beats. Beats must increase within the score. Initial `bpm` must match beat zero. Each `tempo` replaces the map; omit `tempo_map` to clear it.

Use `cues`, not base `frames_per_beat`. Beat-placed clips follow the map, with split or repeat pieces (pieces earlier builds placed in seconds stay there); cuts, fades and pitch correction stay in audio time, so separately placed touching clips can gap or overlap. `gain_ranges` assumes constant tempo.

`cues` and `fit FILE JSON` include `tempo_map` when tempo varies. A map difference appears in `differs.project` in `take FILE list`. These three replies have no closed output schema.

## Check: `fit FILE JSON`

Check length, markers (`land`: `grid` or audible `note`) and loudness. Read `pass` and `checks`: failed checks exit 0. A nearby `note` may be quiet; see `layers_at_marker`.

## Cue sheet: `cues FILE`

`phyzome cues FILE` lists sections, bars, beats and note gates in beats, seconds and 48 kHz frames.

`phyzome cues song.json '{"beats_per_bar":4,"export":{"seek_frame":24000,"offset_frames":100}}'` exports note and clip events from frame 24000, shifted to 100. Negative offsets can yield negative frames. Earlier note starts drop out; crossing clips resume. Ends are exclusive. Match the revision to `transport prepare`. See docs/delivery.md.

## Video reference

`phyzome edit song.json '{"op":"video","path":"media/cut.mov","offset_ms":-500}'` stores a relative path. `cues` adds the offset to elapsed milliseconds. Metadata only. Remove with `clear_video`. See docs/delivery.md.

## Finish: `deliver FILE OUT.wav JSON`

Use the same request. Check `markers`: misses never stop delivery. See `phyzome guide endings` for `fade_seconds` (default one second).

- Choose `target_lufs` for integrated loudness or reuse the exact positive linear `gain` to keep level after edits. Omit both for unity.
- `ceiling_dbtp`: −1 by default even at unity (32× true peak). Separate `ceiling_dbfs`: −1 with a target, otherwise unset.
- Set `limiter` to true for linked limiting before quantization. Check `gain_reduction_db` and `limited_frames`. Unattained targets still refuse; use the measured retry JSON when offered.
- `"loudest":true` takes the loudest constant gain both ceilings allow; with a target, only when that does not fit, and the reply then says the target was not met. It excludes `gain`, and `limiter` without a target.
- Repeat to replace verified unchanged output. Without a matching hidden receipt, replacing a regular file requires explicit `overwrite` on `deliver` only. Avoid concurrent changes.

`phyzome deliver song.json final.wav '{"seconds":40,"target_lufs":-16}'`

## Levels over time in seconds

To lower a layer over ranges given in seconds (under a voice-over, before a hit), recipe `gain_ranges` writes one `gain` lane (`phyzome guide recipes`).

## What delivery does not do

No dither. For layer dynamics see `phyzome guide audio`. `fit` checks timing and loudness, not artistic suitability.

Deeper: `phyzome guide endings`, `phyzome guide takes`; `phyzome schema fit`, `phyzome schema fit_file`, `phyzome schema deliver`, `phyzome schema cues`.
