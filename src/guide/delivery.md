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

Check length, markers (`land`: `grid` or audible `note`) and, with `target_lufs`, predicted delivery loudness. Read `pass` and `checks`: failed checks still exit 0. A marker's nearest `note` may be quiet; `layers_at_marker` lists all layers starting notes there.

## Cue sheet: `cues FILE`

`phyzome cues FILE` lists sections, bars, beats and note gates in beats, seconds and 48 kHz frames.

`phyzome cues song.json '{"beats_per_bar":4,"export":{"seek_frame":24000,"offset_frames":100}}'` exports note and clip events from frame 24000, shifted to 100. Negative offsets can yield negative frames. Earlier note starts drop out; crossing clips resume. Ends are exclusive. Match the revision to `transport prepare`. See docs/delivery.md.

## Video reference

`phyzome edit song.json '{"op":"video","path":"media/cut.mov","offset_ms":-500}'` stores a relative path. `cues` adds the offset to elapsed milliseconds. Metadata only. Remove with `clear_video`. See docs/delivery.md.

## Finish: `deliver FILE OUT.wav JSON`

`deliver` takes the same request and writes one WAV of exactly that length:

- the ending: a fade (`fade_seconds`, one second by default), a cut, the whole print, or padding (`phyzome guide endings`);
- with `target_lufs`, one constant gain to that integrated loudness, found by measuring;
- never above `ceiling_dbfs` (minus one by default with a target). If the target needs more, nothing is written and the error gives the loudest target that fits, measured, and the layers with the highest peaks: ask for that target, or lower one of those layers.
- `markers` never stop a delivery: the response reports each under `markers`, checked as `fit FILE JSON` checks it. Read `pass` there, or run `fit FILE JSON` first.

`phyzome deliver song.json final.wav '{"seconds":40,"target_lufs":-16}'`

## Loudness

The meter is integrated loudness by ITU-R BS.1770 (LUFS) with sample peak in dBFS, not true peak. PHYZOME sets no target. Finished PHYZOME pieces measured about −19 to −15.6 LUFS as rendered, a place to start; a client's or platform's own target comes first.

## Levels over time in seconds

To lower a layer over ranges given in seconds (under a voice-over, before a hit), recipe `gain_ranges` writes one `gain` lane (`phyzome guide recipes`).

## What delivery does not do

Delivery adds no true-peak processing, dither, limiter or compressor. For layer dynamics see `phyzome guide audio`. `fit` proves timing and loudness, not that the music suits its purpose: a person decides.

Deeper: `phyzome guide endings`, `phyzome guide takes`; `phyzome schema fit`, `phyzome schema fit_file`, `phyzome schema deliver`, `phyzome schema cues`.
