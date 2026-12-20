# Make an editable vocal part

In an empty disposable directory, print a synthetic monophonic line, import
it and place it on an audio layer named `vox` as in `phyzome guide audio`,
then preview a third above in C major. Here `jq` handles only JSON.

```sh
phyzome new line.json '{"title":"Line","bpm":120,"beats":5,"layers":[{"id":"lead","voice":"poly"}]}'
phyzome edit line.json '[{"op":"insert","layer":"lead","note":{"beat":0,"len":1,"key":60,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":1,"len":1,"key":62,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":2,"len":1,"key":64,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":3,"len":1,"key":65,"vel":90}},{"op":"insert","layer":"lead","note":{"beat":4,"len":1,"key":67,"vel":90}}]'
phyzome render line.json print
phyzome new song.json '{"title":"Song","bpm":120,"beats":14,"layers":[{"id":"vox","voice":"audio"}]}'
phyzome audio import song.json print/mix.wav > imported.json
phyzome edit song.json "$(jq -c '{op:"clip",layer:"vox",change:{action:"add",clip:{source,converted,start:0,to:.length_seconds}}}' imported.json)"
phyzome diff song.json '{"op":"harmony","layer":"vox","index":0,"id":"high","root":0,"scale":"major","interval":3,"min_midi":55,"max_midi":76,"gain":0.3,"pan":0.4}'
```

Check the proposed clips, then use `edit` instead of `diff`, optionally
appending `--if-match HASH` with the returned revision. One `undo` restores
the original score. For a second part repeat with a fresh id, for example
`low`, interval -3 and pan -0.4; where a third below the lead would fall under
`min_midi`, the octave fold puts that note above the lead instead. Use `set` for layer gain (0–2) and pan
(-1 left to 1 right); `clip` can change individual shifts, trims and fades.
Check `levels` and the mix: extra voices can trigger common overload trim.

All fields are required. Use a zero-based clip index, tonic pitch class
0 (C) through 11 (B), `major` or `minor` (natural), and signed intervals
±2 through ±15, counting the starting degree as one. The first target is
the nearest octave to the requested interval within inclusive MIDI bounds
0–127. Continuous notes prefer the closest octave to the previous target,
then the nominal interval, then lower. This can cross the lead. Gaps reset
the choice, and a note change inside a legato line can count as a gap: any
10 ms cell under confidence 0.8 ends the run, so a leap can come out an
octave away from the continuous answer. Each new note is still in the scale;
check the generated part before keeping it. Chromatic notes and unavailable pitch classes leave holes.

Use original forward playback, no split or motion. The detector works on
the verified 48 kHz trim, before layer processing, for at most the 120-second
score length. Snap corrections require `from` zero; an unsnapped trim can
start anywhere in the source. Within detected notes the detector requires
at least five consecutive 10 ms cells with confidence at least 0.8 and
mid-channel RMS at least 0.001. A quieter cell breaks the run, even inside
one detected note. Snap corrections affect the median source degree. Each new
clip shifts the original median to its target, retaining local pitch motion,
clip gain and formant setting, with new 5 ms fades. Placement is in seconds
at the current tempo, not linked to subsequent lead edits. The new layer
has independent dynamics. No voiced result, more than 256 clips, shifts
over 48 semitones, locked scores and batched edits are refused.
