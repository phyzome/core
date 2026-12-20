# Check and apply a scale correction

In an empty disposable directory, print the synthetic line from `phyzome guide pitch`
and propose a correction. The five-second print includes the instrument tail.
Here `jq` handles only JSON.

```sh
phyzome new tone.json '{"title":"Pitch","bpm":120,"beats":2,"layers":[{"id":"lead","voice":"poly"}]}'
phyzome edit tone.json '{"op":"insert","layer":"lead","note":{"beat":0,"len":2,"key":57,"vel":90}}'
phyzome render tone.json print
phyzome audio snap print/mix.wav '{"root":0,"scale":"minor"}' > proposal.json
jq '.observations[] | {start_frame,midi,confidence,target_key}' proposal.json
phyzome new line.json '{"title":"Line","bpm":120,"beats":12,"layers":[{"id":"vox","voice":"audio"}]}'
phyzome audio import line.json print/mix.wav > imported.json
phyzome edit line.json "$(jq -c '{op:"clip",layer:"vox",change:{action:"add",clip:{source,converted,start:0,to:.length_seconds}}}' imported.json)"
```

Check `correction_cents` first. Replace any unwanted shifts with zero.
The curve is a manual edit, not a live binding: check the source hash before
applying (the `jq -e` line fails if the hashes differ). The same directory continues:

```sh
jq -e -s '.[0].source == .[1].source' imported.json proposal.json
phyzome edit line.json "$(jq -c '{op:"clip",layer:"vox",change:{action:"set",index:0,correction_cents}}' proposal.json)"
phyzome render line.json tuned
phyzome undo line.json
```

To keep vowel colour closer to the source, include `"formant_preservation":0.8`
in the clip change alongside `correction_cents`, not in the snap proposal options.
The default is zero. Cells with zero correction still play the exact source.

## Hard or gentle

The `audio snap` line above snaps immediately. For a gentler proposal, run this
instead, in the same directory:

```sh
phyzome audio snap print/mix.wav '{"root":0,"scale":"minor","retune_ms":50,"strength":0.65,"vibrato":0.8}' > proposal.json
```

The hold decision precedes the correction limit. A held target outside the limit
leaves that cell dry rather than switching early. With `max_cents` lowered below
its default of 120, a line that hovers near the limit can flip between corrected
and dry from one cell to the next. For boundary slides, inspect
the proposed targets and monitor for abrupt transitions. The controls shape
the checked curve, not the detector, targets, clip clock or project format:

- `vibrato` (0–1, default 0) blends the nearest-cent correction toward its
  local mean (ten preceding cells, current and nine following, truncated
  at dry gaps and target changes). At 1, steady 5 Hz vibrato around a stable
  pitch is largely retained. Slides and drift can also come through. This
  does not synthesize vibrato or preserve formants.
- `strength` (0–1, default 1) scales that correction. Zero yields an all-zero
  array and byte-identical dry playback; use `[]` to remove the curve itself.
- `retune_ms` (integer 0–500, default 0) smooths the correction with a trailing
  average. A sustained step ramps linearly over this many milliseconds. Each
  10 ms cell stores the rounded mean of the ramp: a 50 ms rise from 0 to
  100 cents gives 10, 30, 50, 70, 90 then 100. Overlapping steps superpose;
  short notes may never settle. Dry gaps cut the filter immediately and the
  next voiced run starts from zero. Spectral windows blur audible transitions;
  these timings describe the curve, not sample-accurate output pitch.
