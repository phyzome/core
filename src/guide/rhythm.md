# Rhythm

Writing pulses, drum parts and broken chords with the `pattern` op, and shaping a groove with velocity, swing and rests.

`pattern` writes ordinary notes on one layer, once. It does not keep running, and leaves existing notes in place; with `cut` they end where a new note takes their key.

## One clock, one source

Required: `layer`, `start`, `end` (beats; the end is not included), `step` (beats between slots) and exactly one pitch source:

- `key`: one repeated key, for drums and pedals.
- `chord`: a list of keys, cycled in the chosen `order`.
- `held`: another layer's id; the pattern picks from the keys that layer holds at each slot.

A beat is a quarter note. `step` of one beat is quarters, half a beat eighths, a quarter of a beat sixteenths.

`{"op":"pattern","pattern":{"layer":"hat","start":0,"end":16,"step":0.5,"key":82,"rhythm":"xX","vel":56,"accent":72}}`

## The rhythm string

`rhythm` repeats over the slots: `x` plays, `X` plays an accent at `accent` velocity, `.` rests. A rest waits and does not move the pitch order on.

- Four on the floor: `Xxxx` at one beat per step.
- Backbeat on a snare: `.x` at one beat per step.
- Offbeat hats: `.x` at half a beat per step.
- `euclid` spreads hits evenly: `[3,8]` puts three hits in eight slots. `rotate` shifts where the masks start.

## Length, feel and variation

- `gate` is the fraction of a step each note lasts, above zero up to one; a shorter gate ends each note sooner.
- `vel` and `accent` set the two velocity levels. Velocity mostly sets level, and on every voice it also adds a little brightness.
- `vary` adds a small, seeded random change to each normal hit's velocity; `omit` drops normal hits with a probability, keeping the pitch order going. Both use `seed`, so the result is the same every time.
- `phase` `reset` starts the pattern at `start`; `continue` keeps it aligned to beat zero, as if it had always been running.

For chords, `order` is `played`, `up`, `down`, `up_down`, `down_up`, or a list of indexes. `octave` shifts the source and `octaves` adds copies above; `range` keeps only keys inside it.

## Shaping an existing part

- The `velocity` op adds to the velocity of the notes that start in a beat range: `{"op":"velocity","layer":"hat","start":8,"end":16,"delta":-10}`. With `delta_to` the amount goes evenly from `delta` to it, for a growing roll or a crescendo.
- Change one note with `modify`, which replaces note `index` with a whole note: `{"op":"modify","layer":"lead","index":1,"note":{"beat":10,"len":1,"key":71,"vel":84}}`. Indexes are array positions, as `phyzome inspect FILE` prints them.
- Remove single hits with `remove` (highest index first, since later indexes shift down).
- Leaving something out is also a move: a bar without hats, a kick that skips a beat before a change.

## Swing and loose timing

`groove` moves notes already written. Do it last and once: a second pass moves them again.

`{"op":"groove","layer":"hat","start":8,"end":16,"swing":0.62,"late_ms":8,"spread_ms":4,"seed":3}`

- `swing` places the second of two eighths: one half is straight, two thirds a triplet. For sixteenths, `step` is a quarter of a beat.
- `late_ms` lays a part back; below zero it pushes.
- `spread_ms` loosens each note a little, by `seed`.

## Drums and bass together

Write the kick and the bass from the same grid, and let the bass start just after the kick or leave the kick's beat free (`phyzome guide bass` says why). See `phyzome guide drums` and `phyzome guide bass`.

The recipe `soft_anchor` writes a soft pulse with an accent every fourth step (`phyzome guide recipes`). For a chord broken into notes, see `phyzome guide harmony`. Every field and limit: `phyzome schema edit OP`.
