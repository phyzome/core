# Recipes

Ready-made edit batches for common moves: what each one writes and how to use it.

`phyzome recipes` lists them. A recipe reads no project: you ask for one with your layer, times and values, and it prints an `ops` array of ordinary edits. Preview that array with `diff` on your file, then apply it with `edit`. Only the array goes to `diff` or `edit`.

`phyzome recipes '{"id":"tone_answer","layer":"lead","start":4,"end":8,"values":{"from":0.4,"to":0.62,"remaining":0.25}}'`

| Recipe | Writes | Use it when |
| --- | --- | --- |
| `felt_poly` | `poly` with a slower attack, a longer release, a set `tone` and detune, and the LFO off | a chord part sounds hard or busy |
| `dim_echo` | one-point lanes for a dark, quiet echo | a part needs depth without a wash |
| `tone_answer` | a `gesture` on `tone` that eases up, holds, and returns partway | a returning phrase should brighten once |
| `echo_answer` | the same shape on `delay_send` | a phrase end should throw an echo |
| `soft_anchor` | a soft one-key pulse with an accent every fourth step | the piece needs a quiet clock |
| `phrase_arp` | three chord tones written, captured and replayed with one note left out | an empty line should answer itself |
| `gain_ranges` | one `gain` lane that dips a layer over ranges given in seconds | a part should make room for a voice-over or a moment |

## Using one well

1. Find it: `phyzome recipes '{"tags":["arp"]}'`, or by `kind`, `role`, `character`.
2. Ask for it adapted: `id`, then `layer`, `start`, `end` and the `values` you want to change. Missing values keep their defaults.
3. Preview the ops with `phyzome diff FILE JSON` on a copy. Check each `before` and after, including what a lane or gesture on the same control replaces and whether a voice change resets the patch.
4. Apply with `phyzome edit FILE JSON --if-match REVISION`, using the diff's `revision`: one guarded edit. One undo removes the whole batch.
5. For a long `ops` array, save it beside the project as `ops.json`, then pass `@ops.json` to `diff` and `edit` instead of inlining it, or read it from standard input, as in `phyzome edit FILE -`.

The gestures hold their end values outward: match `from` to the layer's current value so nothing jumps.

## `gain_ranges`

It reads no project. Supply the tempo and the layer's current linear `gain`. Use `inspect` or read `before` at the gain path in a proposed change from `diff`. A no-op has no such row. Preview the final ops again before applying:

`phyzome recipes '{"id":"gain_ranges","layer":"pad","bpm":96,"ranges":[{"start":4,"end":9.5}],"values":{"gain":0.5,"depth_db":-9}}'`

The layer is fully down over each range, with fades outside it. If the layer already has a gain lane, pass its points as `points` to merge; otherwise `diff` refuses rather than replace another gain writer. Gesture ids beginning with phyzome_ are reserved for recipes.

## When not to

A recipe is a starting point, and adding one is not required: a passage can stay as it is. Edit the returned ops directly for anything the values do not cover.

Deeper: `phyzome guide motion`, `phyzome guide rhythm`, `phyzome guide delivery`; `phyzome schema recipes`.
