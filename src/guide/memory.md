# Memory

Sections, captured phrases, locks and preferences: naming parts of a piece and protecting them.

Memory lives in the project file and is changed with edit ops. It never plays or generates anything by itself.

## Sections

`section` names a span of beats: `{"op":"section","section":{"id":"verse","start":0,"end":32}}`. Sections may overlap. They label the piece for you, `cues` and `diagnose`; renaming or removing one moves no notes. `remove_section` deletes a label.

## Capture and replay

- `capture` stores the notes of one layer in a window, rests included, as a motif: `{"op":"capture","id":"call","layer":"lead","start":8,"end":12}`.
- `replay` writes it back as ordinary notes at another `start`, on the same or another layer: `{"op":"replay","id":"call","layer":"lead","start":24}`. `transpose` (semitones) and `velocity_delta` change it; `omit` leaves out notes by their index in the motif, keeping the rhythm of the rest.
- Replaying into a window that already has notes is refused unless `replace` is true.
- `omit`, `transpose` and `velocity_delta` give a varied return of the same motif; whether it should vary is the piece's choice.

## Locks

A lock refuses every later edit that would change what it protects, including edits in the same batch:

| `kind` | Protects |
| --- | --- |
| `layer` | the whole layer: notes, settings, patch, lanes |
| `notes` | the notes (optionally in a window), but settings may change |
| `harmony` | keys, timing and voice, but velocity and settings may change |
| `time` | the notes in a window and all settings, on one layer or all |

`{"op":"lock","lock":{"id":"keep_bass","kind":"layer","layer":"bass"}}` locks a layer; `{"op":"unlock","id":"keep_bass"}` removes the lock. Any lock also protects the tempo, the length, the seed and the set of layers.

When you work on someone's score and an edit is refused because of a lock, the refusal names it. That is their protection: ask before you unlock it, and lock again afterwards if it should stay.

Locks guard PHYZOME's own edits, not the audio: a release tail or an echo from an unlocked part can still change what you hear in a locked passage.

## Preferences

`preferences` records the person's own references and tags (`references`, `prefer`, `avoid`) in the project. PHYZOME never infers them and never acts on them; they are notes for whoever works on the piece next. `reset_preferences` clears them.

Deeper: `phyzome guide harmony`, `phyzome guide errors`; every field and limit: `phyzome schema edit OP`.
