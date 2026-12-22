# Chop a recording

Cut a break, a voice or any other recording into slices and play them in a new order, with rolls, reverses and tape stops, from one short line per bar.

`chop` writes ordinary clips on an `audio` layer, once. Nothing keeps running: move, trim or fade a clip afterwards as in `phyzome guide audio`. Import the recording first. Then edit with its source and converted hashes in place of HASH and PCM, and its length in seconds as END:

    {"op":"chop","chop":{"layer":"break","source":"HASH","converted":"PCM","to":END,"bpm":140,"bar":16,"pattern":["0/4 4/4 8/4 12/4","0/6 10/2 12/4r 8/4*8^"]}}

## Where the slices are

- Even steps: give the recording's own tempo as "bpm". Slice zero starts at "from", and each following number one step later. A step is a sixteenth note unless "step" says otherwise, so slice sixteen is the second bar of the break. The slices also follow the score's tempo, by tape speed; "speed" sets another one.
- A list: "at" holds the start of each slice in seconds, counted from zero. Take the times from `phyzome audio slices SOURCE.wav` (`phyzome guide slices`). Without a tempo the recording keeps its own speed.
- Names: "names" adds slices you call by name, such as {"K":0,"S":0.429}, and works with both.

"to" is the end of the part you use. A slice that would run past it stops there.

## The line

Each token says which slice, and after the slash for how many steps it plays; without a slash it lasts one step. The slice runs on through the recording for that long, so half a bar of the untouched break is 0/8. A minus is a rest. Marks follow the length, in any order:

    0/4       slice 0 for four steps
    -/2       a rest of two steps
    0/4r      backwards
    0/4t      a tape stop: it slows down until it almost stands still
    0/4p-3    three semitones lower, and slower with it
    0/4v0.5   half the level
    0/4*8     a roll: eight even hits from the start of the slice
    0/4*8^    the roll climbs an octave; with _ it falls
    0/4*8<    the roll swells; with > it fades

A stutter is the same token twice, or a short roll. The bend and the swell of a roll combine, bend first: a long snare roll with both leads into a drop.

## Working with it

- With "bar", every line must fill exactly that many steps, and a refusal names the line. Keep it on: a miscounted line would shift everything after it.
- Run it again to change a passage. It replaces the clips of the same recording that start between its first and its last step, and leaves the others alone. One `phyzome undo FILE` takes it back.
- "beat" places the first line. Write the verse and the drop as two ops, each with its own level in "gain".
- Slices fade in and out over a few milliseconds so that cuts do not click. For a harder attack set "fade_in" to zero.
- Vary the last quarter of every fourth bar and leave the first beat alone: the ear needs it to follow the rest.
- Pitch and speed move together here. To keep the length, change the pitch of the finished clip (`phyzome guide stretch`).

Every field and limit: `phyzome schema edit chop`.
