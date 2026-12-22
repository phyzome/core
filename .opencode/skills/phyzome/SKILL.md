---
name: phyzome
description: Make, change and deliver music with PHYZOME, a command-line instrument for WAV recordings, synthesizers and drums. Use it to compose, arrange, edit, mix, render, audition or compare a piece, fit music to an exact length or to moments in seconds, deliver a WAV at a target loudness, edit samples or work on a PHYZOME score or MIDI file.
---

# PHYZOME — quick start
Compose in a fresh folder (sh). Editing a copy? Use just the p assignment and Edit steps.
At constant tempo: beats = seconds × bpm / 60. For a tempo map check `fit`.
```sh
set -e
p="$HOME/.local/bin/phyzome"
change() {
  rev=$("$p" diff "$1" "$2" --revision) || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new ten.json '{"title":"Ten","bpm":120,"beats":20,"layers":[{"id":"a","voice":"pluck"}]}'
change ten.json '{"op":"pattern","pattern":{"layer":"a","start":0,"end":20,"step":1,"key":60}}'
"$p" deliver ten.json ten.wav '{"seconds":10,"target_lufs":-24}'
```
Edit: `"$p" inspect FILE --revision`, then `"$p" diff FILE JSON`. Check `changes`, `before`
and matching `revision`. Apply with `"$p" edit FILE JSON --if-match REVISION`.
Copy and repeat a passage with `capture`/`replay`; `phyzome guide recipes` has ready-made batches.

## Ground rules

- Review `warnings` on successful `diff` and `edit`: a saved control may be overridden. If validation fails, fix all reported ops and preview again; nothing was applied.
- Run the blocks in order in the same shell. Substitute your executable if installed elsewhere. Start with `phyzome --version`; `phyzome schema` lists inputs, `phyzome schema edit OP` narrows to one op's shape; `phyzome params` lists controls, `phyzome params --voice VOICE` narrows to one voice; `phyzome guide` lists topics. Check exit status: errors are JSON on stderr.
- Never hand-edit scores. Preflight every edit: the helper above takes `diff`'s `--revision` line and guards the edit with it (`--if-match`), then applies these known examples; it takes the JSON itself, not standard input (used up by the first call) or a file (which could change between the two). For unfamiliar changes preview with `diff` first and read `changes`. If stale, inspect and reconsider. Only undo if `changed` was true: `phyzome undo FILE --if-match REVISION` with the edit receipt's revision.
- Pass one quoted JSON argument: a bare edit object or array, no envelope. For long requests save just that JSON beside the project in a writable `ops.json`, then pass "$(cat ops.json)". Any JSON argument can instead read from a file, as `@ops.json` (a plain file with one link, not a symbolic link), or from standard input, as in `"$p" diff FILE -`.
- For recordings see `phyzome guide audio`, and `phyzome guide chop` to cut up a break; keep sibling audio with scores and takes. To treat drums or other layers as one, see `phyzome guide groups`. See also `phyzome guide stretch`, `phyzome guide metal`, `phyzome guide cache`. Agents report measurements and paths, not listening impressions.

## 1. Start a piece from nothing

Give each layer an `id` and a string `voice`, not a patch object. Quarter-note beats start at zero. MIDI middle C is 60. Notes take `beat`, `len`, `key`, `vel`; `decay_ms` belongs on a drum patch. `insert` adds one note; `notes` takes rows of `beat`, `len`, `key`, `vel` for several at once, with `key` as an array for a chord. `phyzome schema edit notes` shows the shape.

For `pattern` choose exactly one source: `key`, `chord` or `held` (another layer's id). No keys or pitch_bend fields. Rhythm: `x` hit, `X` accent, `.` rest. Repeats use `pattern`, not `notes` rows.

```sh
"$p" new song.json '{"title":"First light","bpm":96,"bars":16,"layers":[{"id":"pad","voice":"poly"}]}'
change song.json '[{"op":"add_layer","id":"bass","voice":"round"},{"op":"add_layer","id":"lead","voice":"velvet","pan":0.2},{"op":"add_layer","id":"kick","voice":"thump"},{"op":"add_layer","id":"hat","voice":"tick"}]'
change song.json '{"op":"notes","layer":"pad","rows":[[0,16,[50,57,62,65],64],[16,16,[46,53,58,62],64],[32,16,[50,57,62,65],64],[48,16,[46,53,58,65],64]]}'
change song.json '[{"op":"pattern","pattern":{"layer":"bass","start":0,"end":64,"step":2,"held":"pad","octave":-1,"range":[36,52],"vel":84}},{"op":"pattern","pattern":{"layer":"kick","start":0,"end":64,"step":1,"key":33,"rhythm":"Xxxx","vel":96,"accent":112}},{"op":"pattern","pattern":{"layer":"hat","start":0,"end":64,"step":0.5,"key":80,"rhythm":".x","vel":60}}]'
printf '%s\n' '[{"op":"insert","layer":"lead","note":{"beat":8,"len":2,"key":69,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":10,"len":1,"key":72,"vel":80}}]' > ops.json
"$p" diff song.json @ops.json
"$p" diff song.json - < ops.json
change song.json "$(cat ops.json)"
"$p" deliver song.json song.wav '{"seconds":40,"target_lufs":-24}'
"$p" render song.json take1
"$p" diagnose song.json take1/mix.wav
```

Deliver `song.wav` as the finished file. The optional `render` directory adds a tail, `stems/` and `song.mid`. Diagnose this score's `take1/mix.wav`, not the delivered WAV. See `phyzome guide voices`, `phyzome guide rhythm`, `phyzome guide harmony`.

## 2. Change one part and listen

Save a take. Change one thing, or several of one layer's controls at once with `values`, and audition the affected bars. Solo and mute never change the score.

```sh
"$p" take song.json save a
change song.json '{"op":"set","layer":"bass","values":{"tone":0.3,"gain_db":{"by":3}}}'
"$p" audition song.json bars-9-16.wav '{"start":32,"end":64}'
"$p" audition song.json bass-alone.wav '{"start":32,"end":64,"solo":["bass"]}'
```

One note: `modify` replaces note `index` (see `phyzome inspect FILE`), `remove` deletes it (highest index first), `velocity` adds `delta` to notes starting in a beat range:

```sh
change song.json '[{"op":"modify","layer":"lead","index":1,"note":{"beat":10,"len":2,"key":74,"vel":84}},{"op":"velocity","layer":"hat","start":16,"end":24,"delta":-8}]'
```

Transpose a layer in place (up to 256 notes): capture the full score length, replay it over itself, drop the motif. `phyzome schema edit replay` shows the shape.

```sh
change song.json '[{"op":"capture","id":"all","layer":"lead","start":0,"end":64},{"op":"replay","id":"all","layer":"lead","start":0,"transpose":12,"replace":true},{"op":"remove_motif","id":"all"}]'
```

Deeper: `phyzome guide mixing`, `phyzome guide space`, `phyzome guide motion`; `phyzome schema audition`.

## 3. Hit an exact length and marked moments

1. Ask `fit` for tempos that put every marker (seconds) on the beat grid. Take `bpm` and `score_beats` from the first candidate whose `misses` is empty.
2. Create the project with those values (`beats`, not `bars`) and start a note at each marker's `score_beat`.
3. Check the score against the same request with `"land":"note"`; `pass` must be true. A failed check still exits 0, so read `pass`.

```sh
"$p" fit '{"seconds":30,"markers":[{"id":"drop","at":12}],"subdivision":4}'
"$p" new cue.json '{"title":"Thirty seconds","bpm":80,"beats":40,"layers":[{"id":"hit","voice":"pluck"},{"id":"drone","voice":"pad"}]}'
change cue.json '[{"op":"insert","layer":"hit","note":{"beat":16,"len":1,"key":74,"vel":100}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":50,"vel":60}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":57,"vel":60}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":62,"vel":60}}]'
"$p" fit cue.json '{"seconds":30,"markers":[{"id":"drop","at":12,"land":"note"}],"subdivision":4}'
```

`fit` proposes constant tempos. For steps and ramps, replace `tempo_map` with a `tempo` edit, then check with `phyzome fit FILE JSON`. See `phyzome guide delivery`.

`phyzome cues cue.json '{"beats_per_bar":4,"export":{}}'` exports note and clip timing in 48 kHz frames.

## 4. Deliver

`deliver` writes the requested seconds with a closing fade. Choose `target_lufs`, reuse exact linear `gain`, or omit both for unity. The true-peak ceiling defaults to −1 dBTP; limiting is opt-in. Review retry JSON when offered. Verified unchanged deliveries can be replaced; keep the hidden receipt.

```sh
"$p" deliver cue.json cue.wav '{"seconds":30,"target_lufs":-20}'
```

**A loop.** There is no loop mode, and a `render` (score plus a fixed tail) does not repeat cleanly. Deliver exactly the score's length with `fade_seconds` zero: one pass with a hard cut. What rings at the cut is lost, so keep releases and `space` short at the end. More: `phyzome guide loops`.

Deeper: `phyzome guide delivery`, `phyzome guide endings`; `phyzome schema deliver`.

## 5. Compare versions and keep one

Save two takes and audition the same beats, loudness matched. Restore the preferred take.

```sh
"$p" take song.json save before
change song.json '{"op":"set","layer":"pad","param":"space","value":0.3}'
"$p" take song.json save after
"$p" audition song.json before-after.wav '{"start":0,"end":32,"compare":["before","after"]}'
"$p" take song.json restore before
"$p" take song.json list
```

The response gives `difference_lu_before` (how far apart the two were) and `difference_lu` (after matching). `phyzome take FILE mix JSON` takes whole layers from different takes. Deeper: `phyzome guide takes`; `phyzome schema take_mix`.

## 6. Work on someone's existing score

1. Never edit their file. Copy it to a working file, or `phyzome import THEIR.mid work.json` for MIDI.
2. `phyzome inspect FILE`: use their layer ids, voices and note indexes, never names from an example.
3. Preview the smallest change with `phyzome diff FILE JSON`; check `changes`, then apply with `--if-match` and that `revision`.
4. Render before and after into two folders. Independent unedited stems should match unless common trim changes. Check `common_trim_db` and ducking dependencies.
5. A refusal that names a lock means someone protected that part: ask before `unlock`.

Deeper: `phyzome guide errors`, `phyzome guide memory`, `phyzome guide midi`.

## The sound in one page

Reference ranges are the middle half of settings in finished pieces. See `phyzome guide words` for moves like warmer or wider.

**Register first.** Try shifting an octave before reshaping the patch (`phyzome guide bass`).

**Synths.** `poly` suits chords and drifting stereo parts, `velvet` thick pads and leads, `round` bass (mono). `tone` sets brightness, `drive` saturation, `detune_cents` the spread between oscillators; the LFO (`lfo_hz`, `lfo_depth`) moves brightness, pitch, level, pan or pulse width (`phyzome guide modulation`). Reference ranges: `poly: tone 0.31–0.43`, `round: tone 0.27–0.44`, `velvet: thickness 0.48–0.78`. Set `voice` first: changing it resets `synth`/`drum` (so `drive`, `detune_cents` and the LFO), but not `tone`.

**Defaults are not the reference.** `new` and `add_layer` write each voice's default patch, more detuned than finished pieces were and with the LFO moving: `round: detune_cents 3`, `poly: detune_cents 7`, `round: lfo_depth 0.12`, `poly: lfo_depth 0.28`. Finished pieces used `round: detune_cents 0.85–1.4` and `poly: detune_cents 2.54–4.5`. `phyzome guide synths` compares every field.

**Drums.** `thump` (kick), `rim` (snare) and `tick` (hat) take `noise`, `strike`, `damping`, `decay_ms`, `body` and `tune_semitones`. For less hiss, more `damping` lowered the top band by five to eight decibels; less `noise` did more on `rim` and `thump`, and on `tick` it depends on the key (`phyzome guide drums`).

**Small moves.** For `set`, use exactly one of `value` (absolute) or numeric `by` (relative, only for `gain_db` and `tone`). `{"op":"set","layer":"bass","param":"gain_db","by":3}` adds three decibels: `gain 0.42` becomes about `gain 0.593266`. Maximum ≈+6.02 dB; use "silence" for zero. For brightness try `{"op":"set","layer":"bass","param":"tone","by":0.05}` to go from `tone 0.40` to `tone 0.45`. Stay within `tone 0–1`. Out-of-range results are refused, not clamped. Common trim can lower all stems when one gets louder.

**Common mistakes.**

- Changing `voice` after shaping a patch: the patch resets.
- Changing tempo to change length: use the `length` op.
- Expecting an effect from a control that is off: a rate with zero depth, `eq_hz` with zero `eq_db`, a compressor with zero `comp_mix`.
- Long releases or `space` on the last notes: the fixed tail can cut them (`phyzome guide endings`).
- Judging a change on the full mix: measure the layer's own stem (`phyzome guide measure`).
