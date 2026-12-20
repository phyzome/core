---
name: phyzome
description: Make, change and deliver music with PHYZOME, a command-line instrument for WAV recordings, synthesizers and drums. Use it to compose, arrange, edit, mix, render, audition or compare a piece, fit music to an exact length or to moments in seconds, deliver a WAV at a target loudness, edit samples or work on a PHYZOME score or MIDI file.
---

# PHYZOME

Each command prints JSON on stdout, or an error object on stderr and exits non-zero; `phyzome skill` and `phyzome guide TOPIC` print Markdown. Output is 48 kHz stereo 24-bit WAV.

Start with `phyzome --version`. `phyzome guide` lists deeper topics; `phyzome schema` describes every input with its fields, limits and examples.

## Ground rules

- For recordings, stems, clip edits and music under speech, start with `phyzome guide audio`. Keep the sibling audio folder with the score and its takes.
- For bends and independent timing see `phyzome guide stretch`; for printed strikes and drones see `phyzome guide metal`.

- Never write or hand-edit the project file. `phyzome new` creates it, `phyzome edit` changes it, `phyzome inspect` reads it.
- Pass each JSON argument as one shell argument, in single quotes; for long or nested JSON, write it to a file and pass "$(cat FILE)" as that argument.
- Check the exit status first. An error names the field, where it is and what is allowed: fix that and run again.
- Every changing edit is one undo step: `phyzome undo FILE`. Never undo a response whose `changed` is false.
- Guard edits to files you share: `phyzome edit FILE JSON --if-match REVISION` with the `revision` of your last response. If it is stale, inspect again instead of retrying.
- An agent cannot listen. Report what you measured and where the files are; the person listens.
- Rendering caches stems in $XDG_CACHE_HOME/phyzome, by default ~/.cache/phyzome (at most 1 GB, safe to delete; `phyzome guide cache`).

## 1. Start a piece from nothing

1. Create the project with a title, tempo, length and its first layer.
2. Add the other layers in one edit.
3. Write notes: `insert` for chords (one op per note, same `beat` and `len`) and single notes; `pattern` for bass lines, broken chords and drums. Batch them: one edit is one undo step.
4. Render, then read the measurements.

Positions are in beats, a beat being a quarter note. In 4/4, bar N starts at beat (N − 1) × 4: bar 1 is beat 0, bar 5 is beat 16, bar 9 is beat 32. Pitches are MIDI keys: 60 is middle C (C4), and each step is a semitone, so 62 is D4 and 50 is D3. The chords below are D minor (D3 A3 D4 F4: keys 50, 57, 62, 65) and B♭ major (B♭2 F3 B♭3 D4: keys 46, 53, 58, 62), each held for four bars.

```sh
phyzome new song.json '{"title":"First light","bpm":96,"bars":16,"layers":[{"id":"pad","voice":"poly"}]}'
phyzome edit song.json '[{"op":"add_layer","id":"bass","voice":"round"},{"op":"add_layer","id":"lead","voice":"velvet","pan":0.2},{"op":"add_layer","id":"kick","voice":"thump"},{"op":"add_layer","id":"hat","voice":"tick"}]'
phyzome edit song.json '[{"op":"insert","layer":"pad","note":{"beat":0,"len":16,"key":50,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":0,"len":16,"key":57,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":0,"len":16,"key":62,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":0,"len":16,"key":65,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":16,"len":16,"key":46,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":16,"len":16,"key":53,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":16,"len":16,"key":58,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":16,"len":16,"key":62,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":32,"len":16,"key":50,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":32,"len":16,"key":57,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":32,"len":16,"key":62,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":32,"len":16,"key":65,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":48,"len":16,"key":46,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":48,"len":16,"key":53,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":48,"len":16,"key":58,"vel":64}},{"op":"insert","layer":"pad","note":{"beat":48,"len":16,"key":65,"vel":64}}]'
phyzome edit song.json '[{"op":"pattern","pattern":{"layer":"bass","start":0,"end":64,"step":2,"held":"pad","octave":-1,"range":[36,52],"vel":84}},{"op":"pattern","pattern":{"layer":"kick","start":0,"end":64,"step":1,"key":33,"rhythm":"Xxxx","vel":96,"accent":112}},{"op":"pattern","pattern":{"layer":"hat","start":0,"end":64,"step":0.5,"key":80,"rhythm":".x","vel":60}}]'
phyzome edit song.json '[{"op":"insert","layer":"lead","note":{"beat":8,"len":2,"key":69,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":10,"len":1,"key":72,"vel":80}}]'
phyzome render song.json take1
phyzome diagnose song.json take1/mix.wav
```

`render` writes `mix.wav`, one WAV per layer in `stems/` and `song.mid`; its response names each file and gives the length and the common trim. Deeper: `phyzome guide voices`, `phyzome guide rhythm`, `phyzome guide harmony`; `phyzome schema new`, `phyzome schema edit`.

## 2. Change one part and listen

1. Save the current version as a take.
2. Change one thing in one edit.
3. Audition the bars it affects; only the changed layer is synthesized again (the response lists it under `synthesized`).
4. Solo or mute layers in the audition to hear the part alone; that never changes the score.

```sh
phyzome take song.json save a
phyzome edit song.json '{"op":"set","layer":"bass","param":"tone","value":0.3}'
phyzome audition song.json bars-9-16.wav '{"start":32,"end":64}'
phyzome audition song.json bass-alone.wav '{"start":32,"end":64,"solo":["bass"]}'
```

One note: `modify` replaces note `index` (indexes from `phyzome inspect FILE`), `remove` deletes it (highest index first) and `velocity` adds `delta` to notes starting in a beat range:

```sh
phyzome edit song.json '[{"op":"modify","layer":"lead","index":1,"note":{"beat":10,"len":2,"key":74,"vel":84}},{"op":"velocity","layer":"hat","start":16,"end":24,"delta":-8}]'
```

Deeper: `phyzome guide mixing`, `phyzome guide space`, `phyzome guide motion`; `phyzome schema audition`.

## 3. Hit an exact length and marked moments

1. Ask `fit` for tempos that put every marker (seconds) on the beat grid. Take `bpm` and `score_beats` from the first candidate whose `misses` is empty.
2. Create the project with those values (`beats`, not `bars`) and start a note at each marker's `score_beat`. Below, a held D minor chord (keys 50, 57, 62) runs under the whole cue.
3. Check the score against the same request with `"land":"note"`; `pass` must be true. A failed check still exits 0, so read `pass`.

```sh
phyzome fit '{"seconds":30,"markers":[{"id":"drop","at":12}],"subdivision":4}'
phyzome new cue.json '{"title":"Thirty seconds","bpm":80,"beats":40,"layers":[{"id":"hit","voice":"pluck"},{"id":"drone","voice":"pad"}]}'
phyzome edit cue.json '[{"op":"insert","layer":"hit","note":{"beat":16,"len":1,"key":74,"vel":100}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":50,"vel":60}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":57,"vel":60}},{"op":"insert","layer":"drone","note":{"beat":0,"len":40,"key":62,"vel":60}}]'
phyzome fit cue.json '{"seconds":30,"markers":[{"id":"drop","at":12,"land":"note"}],"subdivision":4}'
```

`fit` proposes constant tempos. For steps and ramps, replace `tempo_map` with a `tempo` edit, then check with `phyzome fit FILE JSON`. See `phyzome guide delivery`.

`phyzome cues cue.json '{"beats_per_bar":4,"export":{}}'` exports note and clip timing in 48 kHz frames.

## 4. Deliver

1. `deliver` writes exactly the requested seconds with a closing fade, and one gain to reach `target_lufs`.
2. It refuses rather than clip: the error gives the loudest target that fits. Ask for that, or lower the loudest layers.
3. For stems and MIDI, `render` as well.

```sh
phyzome deliver cue.json cue.wav '{"seconds":30,"target_lufs":-20}'
```

**A loop.** There is no loop mode, and a `render` (score plus a fixed tail) does not repeat cleanly. Deliver exactly the score's length with `fade_seconds` zero: one pass with a hard cut. What rings at the cut is lost, so keep releases and `space` short at the end. More: `phyzome guide loops`.

Deeper: `phyzome guide delivery`, `phyzome guide endings`; `phyzome schema deliver`.

## 5. Compare versions and keep one

1. Save the version you have as a take, make one change, save the result as a second take.
2. Audition both over the same beats: A, a short gap, then B, matched in loudness so you compare the music, not the level.
3. Keep one: restore a take, or combine whole layers from takes with `take mix`. Either is one undoable edit.

```sh
phyzome take song.json save before
phyzome edit song.json '{"op":"set","layer":"pad","param":"space","value":0.3}'
phyzome take song.json save after
phyzome audition song.json before-after.wav '{"start":0,"end":32,"compare":["before","after"]}'
phyzome take song.json restore before
phyzome take song.json list
```

The response gives `difference_lu_before` (how far apart the two were) and `difference_lu` (after matching). `phyzome take FILE mix JSON` takes whole layers from different takes. Deeper: `phyzome guide takes`; `phyzome schema take_mix`.

## 6. Work on someone's existing score

1. Never edit their file. Copy it to a working file, or `phyzome import THEIR.mid work.json` for MIDI.
2. `phyzome inspect FILE`: use their layer ids, voices and note indexes, never names from an example.
3. Preview the smallest change with `phyzome diff FILE JSON`; check `changes`, then apply with `--if-match` and that `revision`.
4. Prove it: render before and after into two folders. Only the changed layer's stem should differ; if every stem changed, compare the two responses' `common_trim_db`.
5. A refusal that names a lock means someone protected that part: ask before `unlock`.

Deeper: `phyzome guide errors`, `phyzome guide memory`, `phyzome guide midi`.

## The sound in one page

Starting points, not rules. Reference ranges are the middle half of what finished pieces made with PHYZOME used. For words such as warm, soft, punchy, wide or distant, `phyzome guide words` turns each into first moves on real controls.

**Register first.** Where the notes sit changes the sound more than any patch setting: on a low test line, an octave down lowered every band but the lowest by about eight to eleven decibels and raised the lowest by about eight (`phyzome guide bass`).

**Synths.** `poly` suits chords and drifting stereo parts, `velvet` thick pads and leads, `round` bass (mono). `tone` sets brightness, `drive` saturation, `detune_cents` the spread between oscillators; the LFO (`lfo_hz`, `lfo_depth`) moves the filter or pitch. Reference ranges: `poly: tone 0.31–0.43`, `round: tone 0.27–0.44`, `velvet: thickness 0.48–0.78`. Set `voice` first: changing it resets that layer's patch.

**Defaults are not the reference.** `new` and `add_layer` write each voice's default patch, more detuned than finished pieces were and with the LFO moving: `round: detune_cents 3`, `poly: detune_cents 7`, `round: lfo_depth 0.12`, `poly: lfo_depth 0.28`. Finished pieces used `round: detune_cents 0.85–1.4` and `poly: detune_cents 2.54–4.5`. `phyzome guide synths` compares every field.

**Drums.** `thump` (kick), `rim` (snare) and `tick` (hat) take `noise`, `strike`, `damping`, `decay_ms`, `body` and `tune_semitones`. For less hiss, more `damping` lowered the top band by five to eight decibels on every kit voice tested; less `noise` did more on `rim` and `thump`, and on `tick` it depends on the key (`phyzome guide drums`).

**Levels.** `new` and `add_layer` start each voice at a level from finished pieces. Balance by turning parts down: when stems would clip, every stem is lowered by one common trim, so raising one gain can make everything else quieter.

**Common mistakes.**

- Changing `voice` after shaping a patch: the patch resets.
- Changing tempo to change length: use the `length` op.
- Expecting an effect from a control that is off: a rate with zero depth, `eq_hz` with zero `eq_db`, a compressor with zero `comp_mix`.
- Long releases or `space` on the last notes: the fixed tail can cut them (`phyzome guide endings`).
- Judging a change on the full mix: measure the layer's own stem (`phyzome guide measure`).
