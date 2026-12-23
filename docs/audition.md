# Audition a range of the print

`audition FILE OUT.wav JSON` writes any beat range of a score's mix to a new WAV, optionally soloing or muting layers. It is built from the [stem cache](cache.md), so after a one-layer edit only that layer is synthesized. On a small desktop machine with four threads, four bars (10 s) of the six-layer example below took about 0.3 s with nothing changed and 0.4 s after a bass change.

An audition is **not an approximation**. It holds exactly the samples a `render` of the same score would hold in those frames:

- **Without `solo` or `mute`**, the WAV's sample data is byte-identical to the same frames of `render`'s `mix.wav`.
- **With `solo` or `mute`**, each sample is the integer sum of the 24-bit words of the selected layers' stems from that same `render`.

So what you hear in an audition is what the print contains. There is one sound, not a preview of it.

## Switch between two aligned WAVs

On a new score, saved as take `before` and then edited:

```sh
phyzome new song.json '{"title":"Pair","bpm":96,"bars":2,"layers":[{"id":"bass","voice":"round"}]}' > /dev/null
phyzome edit song.json '{"op":"insert","layer":"bass","note":{"beat":0,"len":4,"key":45,"vel":90}}' > /dev/null
phyzome take song.json save before > /dev/null
phyzome edit song.json '{"op":"set","layer":"bass","param":"tone","value":0.62}' > /dev/null
phyzome audition song.json pair '{"compare":["before","@current"],"aligned":true,"match":false}'
```

Use a fresh directory name. It is used as given, even with an extension: `pair.wav` would become a directory holding `A.wav` and `B.wav`. The files normally appear together. Where atomic no-replace publication is unsupported (for example on FAT/exFAT), PHYZOME reserves a new directory and copies the files into it. The directory can be visible during copying and remain incomplete after an error. Wait for success before using the pair. Neither method replaces an existing destination.

Start both at frame zero and switch at the same frame index. The same requested start beat is located independently in each version. Tempos can diverge: there is no stretching or truncation. The shorter excerpt receives trailing digital silence. Omit `gap_seconds`. Matching defaults to on and measures the source excerpts **before padding**; use `match:false` for silent or very short excerpts, or to preserve exact source samples.

Top-level `frames` and `seconds` describe **each** 48 kHz file. In `versions` (A then B), `frames` covers the source `[start_frame,end_frame)`; add `padding_frames` to get the file length. `file` names the WAV. Identify a side by `version` (take name or `@current`) and `revision` (project byte hash), not by sound alone: two takes can have identical bytes. `render_id` is the lowercase BLAKE3 hash of the complete WAV including padding. See `schema` → `outputs.audition_aligned`.

Single auditions return `source_version: "@current"`, `revision` and `render_id`; top-level `version` remains the CLI version. Neither mode selects a take, changes the score or consumes undo/redo. An `edit` that changes stored mute **does** create an undo step.

## Try it

With the installed `phyzome`, on an eight-bar score with six layers built first:

```bash
set -eu
work=$(mktemp -d)
echo "$work"
phyzome new "$work/take.json" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
phyzome edit "$work/take.json" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
# Bars 5-8: beats 16 to 32 at 96 BPM, 10 s.
phyzome audition "$work/take.json" "$work/before.wav" '{"start":16,"end":32}'
phyzome edit "$work/take.json" '{"op":"set","layer":"bass","param":"tone","value":0.62}'
phyzome audition "$work/take.json" "$work/after.wav" '{"start":16,"end":32}'
phyzome audition "$work/take.json" "$work/bass-alone.wav" '{"start":16,"end":32,"solo":["bass"]}'
```

The second audition reports `"synthesized":["bass"]` and lists the other five layers under `"reused"`. The third gives the bass's own sample peak over those bars in `layer_peaks_dbfs`.

## Request

One JSON object. Unknown fields, `null` values and anything but numbers and lists of strings are refused. At most 64 KiB.

| Field | Meaning | Default |
| --- | --- | --- |
| `start` | First beat, inclusive. `0 <= start <= beats` | `0` |
| `end` | Last beat, exclusive. `start < end <= beats` | the end of the print, including its tail: 4 s, or none when every layer is a dry audio layer |
| `solo` | Layer ids. Only these are summed | every layer |
| `mute` | Layer ids. These are left out | none |

- `{}` is the whole mix, tail included. `{"start":24}` on the example above (32 beats) is its last two bars plus the tail. `{"start":32}` (the score's length) is the tail alone.
- Beats become frames exactly as the renderer places notes: `round(beats × 60 × 48000 / bpm)`, halves rounded away from zero. A range shorter than one frame is refused.
- Each id in `solo` and `mute` must be a layer of the score and listed once. An id in both lists, or a selection that leaves no layer, is refused. With both lists, `mute` only removes layers that `solo` named.
- Solo and mute exist only in the audition. They never change the project, its undo journal or anything else on disk except the new WAV and the cache.
- There are no fades, loops, gain or times in seconds. A range starts and stops on the frames you ask for. For a finished file of an exact length in seconds, with a fade and a target loudness, use [`deliver`](delivery.md).

## Why a muted layer still counts toward the trim

When the sum of all layers would overload, the print scales every stem by one **common trim** (`common_trim_db` in `render`'s response; `phyzome guide mixing`). An audition always uses the trim of the **full score with all its layers**, including layers left out by `solo` or `mute`. That is what makes an audition comparable with the print: a soloed bass is the bass stem you would get from `render`, at the level it has in the mix.

This differs from muting a layer **in the score** with `edit` (`{"op":"set","layer":"rim","param":"mute","value":true}`). A score mute changes the print itself: the layer becomes silent, and if it was pushing the mix over the limit, the trim of every other stem can change. A layer muted in the score is silent in an audition too, exactly as in the print. It can still be soloed; the result is silence, and the response lists it under `silent`.

## When a selection is refused for its level

Every stem of a print, and the mix, are below full scale. A **subset** of the stems can still sum higher than the mix where the layers left out were cancelling them: at a moment where the bass swings negative and the pad positive, muting the bass raises the pad's share of the sum. If any sample of the selection over the range would fall outside the signed 24-bit range, the audition **refuses** with the level and the first frame, instead of clipping or wrapping. Here two loud bass layers and two copies of them half a period later (the test score of `tests/audition.rs`, whose full mix needs no trim) are auditioned without the copies, `{"mute":["c","e"]}`:

```json
{"ok":false,"error":"audition: the selected layers sum to +0.16 dBFS at frame 453, beyond 24-bit full scale; the layers left out cancel them there in the print. Refusing rather than clipping: select other layers"}
```

This cannot happen without `solo` or `mute`. It is rare in practice: it takes layers that cancel each other, typically in a score loud enough to need the common trim.

## Response

One JSON object on stdout. stderr stays empty unless `PHYZOME_CACHE_LOG=1`, which adds the cache's per-layer log line as for `render`.

```json
{"ok":true,"command":"audition","version":"0.7.7","source_version":"@current",
 "revision":"7250c30ff5ce605154ecb559b11e1619d900e802e99896cbe2fa555148e99581","start":16.0,"end":32.0,
 "start_frame":480000,"end_frame":960000,"frames":480000,"seconds":10.0,
 "print_frames":1152000,"includes_tail":false,"common_trim_db":0.0,
 "render_id":"9c2230aa93ade0b9fd84ede154c4366583b8784f477547b4407b013ffcaab475",
 "layers":["pad","bass","lead","kick","snare","hat"],"layer_peaks_dbfs":null,
 "synthesized":["bass"],"reused":["pad","lead","kick","snare","hat"],"silent":[]}
```

- `start_frame` and `end_frame` are frames of the print; the WAV holds `frames` frames.
- `print_frames` is the length of the full print; `includes_tail` says whether the range reaches past the score into the 4 s tail. A score whose layers are all dry audio layers (voice `audio`, `space` 0, no lanes or gestures) has no tail.
- `common_trim_db` is the whole score's trim, the same figure `PHYZOME_METERS=1 render` reports.
- `layers` are the layers summed, in score order: a group, not the layers in it.
- `layer_peaks_dbfs`, with `solo` or `mute`: each selected layer's sample peak over these frames, in dBFS (null for a layer silent there), so the loudest part of a selection can be named. Null for the whole mix, whose peak is the file's own.
- `synthesized`, `reused` and `silent` cover **every** layer of the score, selected or not, because the trim needs them all. `reused` layers were read from the cache and checked; `silent` layers had nothing to synthesize (muted in the score, no notes, or zero gain). After a one-layer edit, `synthesized` should name only that layer. With `PHYZOME_CACHE=off`, every audible layer is `synthesized`.

## Output file

For a single WAV, `OUT.wav` must end in `.wav` and must not exist. Before synthesis, `audition` rejects paths inside an export or takes directory and names with an existing undo journal, redo file, takes directory or watch feed.

The WAV is 48 kHz stereo 24-bit PCM, like `render`'s. It normally appears atomically. Where atomic no-replace publication is unsupported (for example on FAT/exFAT), PHYZOME creates the file exclusively at its final name. It can be visible during writing and remain incomplete after an error. Inspect it before retrying; `audition` never overwrites it.

## The cache

An audition uses the cache exactly as `render` does: `PHYZOME_CACHE=off|on|verify`, `PHYZOME_CACHE_DIR`, `PHYZOME_CACHE_MAX_BYTES` and `PHYZOME_CACHE_LOG`, the same directory rules, and the same fallback to running uncached when the cache is unavailable. Every cached byte used is integrity-checked; a damaged entry is re-synthesized and replaced. With the cache off, an audition gives the same bytes, only slower.

A changed layer is synthesized **in full** on first use and stored, even for a short range. Synthesizing only up to the end of the range would leave the common trim unknown, since it depends on the peak of the whole score. The next audition or `render` then reuses it.

## What it costs

The common trim needs the peak of the whole score, so an audition reads (or synthesizes) every layer in full, even for one beat. What it saves against `render` is everything else: one short WAV instead of seven full ones, no MIDI file, no export fingerprints. Reading the next layer from the cache, or synthesizing it, runs on a second thread while the current one is quantized and summed; the order of the sum is unchanged, so the result does not depend on thread scheduling. `render` and `preview` share that code and are a little faster for it.

## Compare two versions

Add `"compare":["a","b"]` to the request to hear two [takes](takes.md) (or a take and `"@current"`, the project) over the same beats in one file: A, half a second of digital silence, then B. By default the louder half is turned down to the quieter one's BS.1770 loudness, within 0.1 LU, so you judge the music rather than the level. That gain makes the matched half **not** print-exact; `"match":false` writes two halves that are each byte-identical to a plain audition of that version. `start`, `end`, `solo` and `mute` apply to both, in each version's own beats. The response gives `b_start_frame` and, per version, the loudness before and after, the gain and which layers were synthesized or reused. See [the A/B audition](takes.md#ab-audition).

A plain request, without `compare`, is unchanged: same fields, same response, same bytes. `match` and `gap_seconds` without `compare` are refused.

## For later commands

`print_range` in `src/audio.rs` produces the exact printed words of a selection over a frame range, separate from request parsing and WAV writing. [`deliver`](delivery.md) (exact length, ending and loudness) and the A/B audition build on it; `Excerpt::loudness` meters such words with the core BS.1770 meter.
