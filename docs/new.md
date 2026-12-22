# Start a piece from nothing

Two commands let an agent start a piece without ever writing a project file by hand:

```
phyzome new FILE JSON      # a valid project with no notes, from a title, a tempo and a length
phyzome schema [NAME]      # JSON Schema (2020-12) for the project format and every command's JSON input
```

and three edit ops, `add_layer`, `remove_layer` and `length`, so that every step after `new` is a guarded, undoable edit. Every refusal of a wrong field now names the field, where it is and what is allowed.

## `new FILE JSON`

```json
{"title": "First light", "bpm": 96, "beats": 64, "seed": 7,
 "layers": [{"id": "pad", "voice": "pad", "gain": 0.6, "pan": -0.1},
            {"id": "bass", "voice": "round"},
            {"id": "lead", "voice": "pluck"}]}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `title` | yes | 1–256 UTF-8 bytes, not only whitespace, no control characters |
| `bpm` | yes | 30–300; initial constant tempo. Add a [tempo map](delivery.md) with `edit` after creation. |
| `beats` | one of `beats` or `bars` | the score's length in beats (quarter notes), at most `6 × bpm` (360 seconds). `fit JSON` proposes `bpm` and `score_beats`: pass them straight in |
| `bars`, `beats_per_bar` | one of `beats` or `bars` | `beats = bars × beats_per_bar`; `beats_per_bar` 1–16, default 4, only with `bars` |
| `seed` | no | any unsigned 64-bit integer; default **0**. Never random |
| `layers` | yes | 1–16 starting layers: `id` and `voice` required; `gain`, `pan`, `tone`, `space` optional |

The response is one JSON object:

```json
{"ok": true, "command": "new", "version": "<this binary's version>", "file": "song.json",
 "revision": "d75c6111…", "title": "First light", "bpm": 96.0, "beats": 64.0,
 "frames": 1920000, "seconds": 40.0, "seed": 7,
 "layers": [{"id": "pad", "voice": "pad", "gain": 0.6, "pan": -0.1, "tone": 0.43, "space": 0.51},
            {"id": "bass", "voice": "round", "gain": 0.37, "pan": 0.0, "tone": 0.38, "space": 0.0},
            {"id": "lead", "voice": "pluck", "gain": 0.63, "pan": 0.0, "tone": 0.26, "space": 0.3}]}
```

`revision` is the digest `inspect --revision` prints, so the next `edit … --if-match REVISION` needs no extra call. `seconds` is the score's length to the frame (`frames / 48000`, the renderer's rounding), before the 4 s tail; with `bars` the response also repeats `bars` and `beats_per_bar`. `version` is the **tool** version, whatever `phyzome --version` prints. The file's own `"version": 1` is the **project format** version, a different thing.

What `new` guarantees:

- **No music is invented.** Every layer has no notes, no automation, no lanes, gestures or performance, `mute` false, `width` 1 and `bass_mono_hz` 0 (both omitted from the file), and its voice's own patch written out: `synth` for `poly`, `round` and `velvet`, `drum` for `thump`, `rim` and `tick`, exactly as `params` lists under `patch_defaults`.
- **Deterministic.** The same request always writes the same bytes.
- **No overwrite.** Like `import`, `new` refuses existing files, paths inside exports or takes directories, and names with a leftover undo journal, redo file, takes directory or watch feed. Where atomic no-replace publication is unsupported (for example on FAT/exFAT), an interruption can leave an incomplete file at `FILE`. Inspect it before retrying.
- **Reserved names.** Do not use `.phyzome-export` or names ending in `.phyzome-undo`, `.phyzome-redo`, `.phyzome-takes` or `.phyzome-feed`. Delivery receipt names such as `.NAME.wav.phyzome-delivery` are also reserved: any filename starting with a dot and ending in `.phyzome-delivery` (ignoring ASCII case), even without `.wav`. A receipt beside `FILE` does not by itself block `new`.
- **Round trips.** The file's JSON content is exactly what `inspect` prints (the file is pretty-printed and `inspect` prints compactly, so the bytes differ, the values do not), and `new`, `midi`, `import` gives back the same bytes when `beats` is a whole number of MIDI ticks (any whole beat count is).

### Starting levels per voice

An omitted `gain`, `tone` or `space` takes the voice's starting value below; `pan` starts at 0 (centre) for every voice. Each value is the median of that voice's layers across finished pieces made with PHYZOME, rounded to two decimals: the level, brightness and room at which those pieces actually used the voice. They are **starting points for a balance, not rules**; set each layer by ear. Pan is not a property of a voice: finished pieces spread their parts around each other, which a new piece cannot know yet. `schema new` prints the same table under `defaults`.

| Voice | gain | pan | tone | space |
| --- | --- | --- | --- | --- |
| `kick` | 0.88 | 0 | 0.49 | 0.03 |
| `bass` | 0.59 | 0 | 0.27 | 0 |
| `hat` | 0.77 | 0 | 0.4 | 0.25 |
| `snare` | 0.73 | 0 | 0.41 | 0.34 |
| `pad` | 0.66 | 0 | 0.43 | 0.51 |
| `lead` | 0.77 | 0 | 0.54 | 0.62 |
| `pluck` | 0.63 | 0 | 0.26 | 0.3 |
| `poly` | 0.5 | 0 | 0.39 | 0.15 |
| `round` | 0.37 | 0 | 0.38 | 0 |
| `velvet` | 0.35 | 0 | 0.37 | 0.21 |
| `thump` | 0.79 | 0 | 0.39 | 0 |
| `rim` | 0.84 | 0 | 0.41 | 0 |
| `tick` | 0.67 | 0 | 0.36 | 0.03 |

`lead` rests on one layer and `kick`, `hat`, `snare` and `tick` on two each, so their values are thin evidence. Some of those pieces send room through `room_send` lanes and keep `space` at 0, which pulls the medians of `round`, `rim` and `thump` to 0.

### At least one layer

A project needs at least one layer in every version of the format, so `new` refuses an empty `layers` list rather than write a file that `render` and `undo` could not open:

```
invalid new request: layers: expected 1..=32 layers, got 0. A project needs at least one layer: start with one (for example {"id":"pad","voice":"pad"}) and add the rest with the add_layer edit
```

Start with the first part you know you need. To change your mind about it, `add_layer` the replacement and `remove_layer` the first in one edit.

## Layer, length and tempo ops

| Op | Example | Notes |
| --- | --- | --- |
| `add_layer` | `{"op":"add_layer","id":"bass","voice":"round","gain":0.4}` | Takes the same fields as a starting layer of `new`, with the same defaults; appends an empty layer at the end. |
| `remove_layer` | `{"op":"remove_layer","layer":"drums"}` | Removes the layer and its notes. Refused for the only layer. |
| `length` | `{"op":"length","beats":96}` | The score's length; every note, curve point, section and motif must still fit, and it is at most `6 × bpm`. |
| `tempo` | `{"op":"tempo","bpm":104}` | (existing) |

They are ordinary edits: one undo step per changed batch, checked by `diff`, guarded by `--if-match`, and refused under any lock (a lock protects tempo, length, seed and the set of layers). The refusal names the lock and the remedy: unlock it first, which can be an earlier op of the same batch, for example `[{"op":"unlock","id":"keep"},{"op":"remove_layer","layer":"bass"}]`, and lock again if it should stay protected. Sections and motifs name no layer, so `remove_layer` leaves them as they are; locks are the only memory entries that name a layer, and any lock refuses the removal. `set` with `param` `voice` (existing) changes a layer's voice and resets its patch.

## `schema [NAME]`

`schema` prints one JSON object:

| Key | Content |
| --- | --- |
| `version` | the tool version |
| `dialect` | `https://json-schema.org/draft/2020-12/schema` |
| `keywords` | the 27 keywords the schemas use (below) |
| `names` | `project`, `new`, `edit`, `recipes`, `suggest`, `preview`, `audition`, `fit`, `fit_file`, `deliver`, `cues`, `take_mix` |
| `format_version` | 1, the project format's `version` |
| `limits` | the limits that belong to no single field: layers, notes, automation and native points, points per curve, held seconds, score seconds, PPQ, project, edit and request sizes, edits per batch, sections, motifs, locks, motif notes |
| `notes` | the rules the keyword subset cannot state, in words |
| `inputs` | for each name, `usage` and `schema` (a complete, self-contained JSON Schema document with its own `$defs` and worked `examples`); `new` also has `defaults` |

Every field carries a one-line `description` with its unit and musical meaning (a beat is a quarter note, `key` 60 is middle C, `gain` 1 is the voice's own level, and so on), and every integer field says that PHYZOME wants an integer literal.

`schema NAME` prints the same for one input, with `name`, `usage`, `schema`, `keywords` and `notes`. An unknown name is refused with the list of names.

`edit` is the large one, so `schema edit` prints an index of at most 6 KB instead: `ok`, `command`, `version`, `name`, `usage`, `ops` (for each op its `required` and `optional` fields and what it `does`), three `examples` and `more`. `schema edit OP` gives one op's schema; `schema edit full` gives the whole document in the `schema NAME` form.

**Keyword subset.** `$schema`, `$defs`, `$ref`, `type`, `const`, `enum`, `properties`, `required`, `additionalProperties` (`false` or a schema), `items`, `minItems`, `maxItems`, `minProperties`, `maxProperties`, `minimum`, `maximum`, `exclusiveMinimum`, `minLength`, `maxLength`, `pattern` (only `^`, `$`, character classes and `{m,n}`), `oneOf`, `allOf`, and the annotations `$comment`, `title`, `description`, `default`, `examples`. `oneOf` either picks a branch by a property every branch fixes with `const` (`op` for edits, `param` for `set` and lanes) or by type.

**Generated from the code.** Voices, set params, lane and link params with each param's range, performance fields with their ranges, defaults and voices, curve names, lock kinds, LFO targets and waves, every layer, synth and drum limit, the tempo and length limits (and the outer bound of every beat position, 600 = 2 × 300 BPM), pattern orders, phases and limits, fit and delivery limits, recipe ids and spans, list limits, and the request sizes of `new`, `recipes`, `fit`, `deliver` and `cues` come from the constants the validators use.

**Typed, and tested against the code.** The field list of each object is typed in `src/schema.rs`; a test compares every one with the list serde itself accepts. `suggest`, `preview`, `audition` and `take mix` keep their request types inside their own modules: their request sizes and bounds (preview loops, block sizes, join and edit limits, the 32 s capture; the audition gap; the suggest span; the take-mix layer count) are typed in `src/schema.rs`, and each module's own tests compare them with its constants. The meanings in `description` are typed.

**Beyond the subset.** Rules that tie one field to another, or to the rest of the project, carry a `$comment` beginning `cross-field:` on the field and are summarised in `notes`: the length is at most `6 × bpm`; notes fit the length on 1/480-beat ticks and do not overlap on one key; patches, lanes, gestures and performance fields suit the voice; ids are unique and references exist; curve order and bezier controls; locks; pattern sources and velocity room; request windows. **Integers must be written as integer literals**: a standard validator accepts `1.0` as an integer, PHYZOME does not.

**Truth.** `cargo test` (`tests/schema.rs`) checks the schema against the binary with nothing but Rust and data the binary makes itself: the test scores in `tests/scores` (written by the binary) and every `examples` entry validate, and for every field a generated wrong value (wrong type, null, below and above its range, an unknown enum value, a pattern or length violation, an unknown field, a missing field) is refused by both, each boundary value is accepted by both, and a value far outside any open bound (±10⁹) is accepted by the binary unless the field's note says why not. A disagreement passes only where the field carries a `cross-field:` comment and the schema accepts a boundary value or a missing field that another field rules out; a type, enum or stated-range disagreement always fails. The same test checks that every refused wrong value names the field, where it is and what is allowed, and writes nothing.

## Errors

An error is still one JSON object on stderr, `{"ok":false,"version":"…","error":"…"}` (see [the contract](contract.md)), with exit status 1 and nothing on stdout. Its text now reads **where: what is wrong; what is allowed**, for example:

```
op 0 (set): layers[1] (bass): synth.drive must be in 0..=1, got 1.4
op 1 (insert): layers[1] (bass): invalid note 0 (notes[0]): vel must be in 1..=127, got 0
invalid edit: op 1 (insert): note.key must be in 0..=127, got 300 (at line 1, column 131)
invalid new request: layers[0] (pad): gain must be a number in 0..=2, got string "x" (at line 1, column 78)
invalid fit request: markers[0] (a): land: unknown variant "beat"; allowed: "grid", "note" (at line 1, column 57)
invalid project: layers[0] (pad): missing field `voice`; required: id, voice, gain, pan, tone, space, mute, notes, automation (at line 17, column 5)
```

A project file that parses but breaks a rule reads the same way, without the `invalid project:` prefix and line: `layers[2] (bass): synth.drive must be in 0..=1, got 1.4`.

- **Where**: `layers[i] (id)`, `notes[i]`, `lanes[i] (param)`, `gestures[i] (id)`, `memory.sections[i] (id)`, `markers[i] (id)`; in an edit, `op i (name)` first, the index counting from 0 in the batch.
- **What and what is allowed**: `must be in MIN..=MAX, got X`; `unknown variant X; allowed: …`; `unknown field `X`; allowed fields: …`; `missing field `X`; required: …`; `must be a number|an integer|a string|…, got …`.
- **One problem, one position.** When serde refuses a value (a wrong type, an unknown field or variant, a missing field, an integer such as `1.0` where an integer literal is wanted), PHYZOME finds the value or key at serde's line and column and describes the schema's finding **for that same place**; only then does it add `(at line L, column C)`. Where serde stops at the end of an object it read whole (an edit op), the first problem inside that object, in input order, is the one described. When there are several problems, this is the one serde met first; fix it and run again.
- **A key given twice** is reported as serde reports it, with its location in front: ``invalid new request: layers[0] (a): duplicate field `gain` at line 1 column 82``.
- **No tie, no position.** If no finding belongs to serde's position, serde's own words come first and the finding follows as a note without a position: `… at line 1 column 12; also: bpm must be a number …`. Input that is not JSON at all is called a JSON syntax error, never a field's problem: what the parser expected there and the usual slip behind it (an unclosed brace or bracket, a missing or trailing comma, a key or string not in double quotes), serde's own words with their line and column, and the text where it stopped, marked `<<HERE`; no field or op is named, since nothing could be read (a number too large for any float, such as `1e400`, is valid syntax and is said to be too large instead): ``invalid edit: JSON syntax error: an object key was expected here; a brace or bracket may be unclosed or misplaced (key must be a string at line 1 column 103); the text there: …``.
- **Echoes are short.** A value, field name or id repeated from the input is cut to 64 characters, and lists of what exists to 20 entries.

The old key words are kept inside the new messages (`must be in`, `unknown field`, `missing field`, `unknown variant`, `invalid note N`, `invalid or duplicate layer id`, `unknown layer`, `overlapping notes on the same MIDI key`, `velocity outside 1..=127`), so a check that matched them still matches.

## From nothing to a delivered piece

With the installed `phyzome` and Python 3. Every request below is built in the script from field names, op names and voices that `schema` prints; the project file is only ever written by `new` and `edit`. See the [command reference](../COMMANDS.md#start-a-piece-from-nothing) for the copyable recipe.

1. `fit JSON` with the target length and the moments that must land: take `bpm` and `score_beats` from the first candidate.
2. `new FILE JSON` with a title, that `bpm`, `beats` and the first layer.
3. One `edit`: `add_layer` for every other part.
4. `edit`: `pattern` ops for chords, held basslines and drums; `insert` for single notes; recipe ops from `recipes {"id":…}`; `lane` and `gesture` for movement; `set` for levels, pan, tone and space; `section` to name the parts.
5. `audition FILE OUT.wav {"start":…,"end":…}` to hear a range, `fit FILE JSON` to check the length and markers, `deliver` for the final WAV, `render` for stems and MIDI.
6. `undo` steps back one edit at a time, to the bytes `new` wrote.
