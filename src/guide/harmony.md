# Harmony

Chords, voicings, bass lines that follow them, and the chord suggester.

PHYZOME has no key or chord names: you write MIDI keys. `key` 60 is middle C, and each step is a semitone. `diagnose` reads pitch classes (the key modulo twelve, C as zero) but never names a chord or a mode.

## Writing chords

- A chord is several notes on one layer with the same `beat` and `len`: write one `insert` per note, in one batch: `[{"op":"insert","layer":"pad","note":{"beat":56,"len":8,"key":48,"vel":62}},{"op":"insert","layer":"pad","note":{"beat":56,"len":8,"key":55,"vel":62}},{"op":"insert","layer":"pad","note":{"beat":56,"len":8,"key":64,"vel":62}}]`. (`pattern` with `chord` plays the keys one at a time: a broken chord, below.)
- Spread the voicing: common practice puts a wide interval at the bottom and closer ones on top, since close intervals low down blur together.
- Common voice-leading practice keeps a shared note between chords and moves the other voices by small steps; `suggest` (below) finds octave moves that do that.
- Two notes a semitone apart that overlap make tension; `diagnose` lists them (`possible_semitone_clashes`). It can be the colour you want; if not, move one an octave.

## A bass that follows

`pattern` with `held` reads the keys another layer holds at each slot. With `octave` minus one and a low `range`, it plays the chord's notes an octave down. On a new layer (`{"op":"add_layer","id":"low","voice":"round"}`):

`{"op":"pattern","pattern":{"layer":"low","start":0,"end":16,"step":1,"held":"pad","octave":-1,"range":[36,52],"order":"up","vel":80}}`

`order` `up` walks up the held notes; a list such as `[0,0,1,0]` picks by index in the order they were played.

## Broken chords and arpeggios

The same `pattern` turns a held chord into a broken one on another layer: a short `step`, `held` pointing at the chord's layer, a `range` for its register. Where the chord already moves (a pulse, a slow filter gesture), decide whether the part needs a second clock. For a phrase played once and answered, the recipe `phrase_arp` captures and replays it (`phyzome guide recipes`).

## The suggester

`suggest` looks at one layer's chord at beat `at` and the chord before it at `from`, and proposes moving notes of the second chord by octaves so the voices move less. Only notes that start at `at` can move; held notes and keys shared with the first chord stay.

For example `phyzome suggest song.json '{"layer":"pad","from":0,"at":8,"range":[48,72]}'` compares the chord at beat 8 with the one at beat 0. It answers with:

- `decision` `option`: `ops` to preview with `diff`, `proposed` keys, motion before and after. Listen with the bass and next chord first; the original can be better.
- `decision` `no_change`: nothing to apply; `reason` says why.

It needs two to six notes sounding at both beats, a pitched layer without legato, and a range no wider than three octaves.

## Reading `diagnose` for harmony

Each window lists the pitch classes at its edges (`entry_classes`, `exit_classes`), the notes carried across the edge, how often the set changes (`class_changes`), a long low note under the window (`pedal_candidate`) and the thirds above the lowest note. They describe; none is a grade. See `phyzome guide diagnose`.

Deeper: `phyzome guide rhythm`, `phyzome guide memory`; `phyzome schema suggest`.

## Vocal thirds

Preview `harmony` with `phyzome diff FILE JSON`. Use a forward unsplit vocal at original speed and pitch. Snap requires `from` zero. Give `layer`, clip `index`, new `id`, `root` (C is zero), `scale` (`major` or natural `minor`), `interval` (three for thirds, negative down), `min_midi`, `max_midi`, `gain` and `pan`.

Apply alone with `phyzome edit FILE JSON`. The new audio layer folds octaves toward the previous target within range. Unsupported or chromatic notes leave gaps. Gaps reset that choice; a legato note change can count as one, so a leap may land an octave off, still in scale. Check levels. See docs/harmony.md.
