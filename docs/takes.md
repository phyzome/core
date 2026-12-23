# Takes, redo and the A/B audition

Try two versions of a passage, hear them at the same loudness, keep the one you prefer (or layers of each), and always get back to where you were:

| Command | What it does |
| --- | --- |
| `take FILE save NAME [--if-match HASH]` | Copy the project's exact current bytes to a named take. Touches neither the project nor its undo journal. |
| `take FILE list` | Every take: its revision, size, whether it equals the project, tempo, length, layers, locks and which layers differ from the project. |
| `take FILE restore NAME [--if-match HASH]` | Make the project equal to the take's bytes, as one guarded, reversible edit. |
| `take FILE mix JSON [--if-match HASH]` | Build a version from whole layers of several takes, as one guarded, reversible edit. |
| `redo FILE [--if-match HASH]` | Re-apply the state the last `undo` left. |
| `audition FILE OUT.wav JSON` with `compare` | One WAV holding version A, a short silence, then version B over the same beats, the louder one turned down to match. |

The project file and its undo journal stay the only musical state. Takes and redo history are plain files beside the project; no process holds anything. See [interruptions](#interruptions) before retrying a save.

The copyable recipe is [Compare two takes and keep one](../COMMANDS.md#compare-two-takes-and-keep-one).

## On disk

For a project `DIR/song.json`:

| Path | Format | Written by |
| --- | --- | --- |
| `DIR/song.json` | the project, version 1 JSON | every changing command |
| `DIR/.song.json.phyzome-undo` | v1 undo journal `{"phyzome_undo_v1":[...],"head":...}`, at most 16 snapshots and 16 MiB. | `edit`, `undo`, `redo`, `take restore`, `take mix` |
| `DIR/.song.json.phyzome-redo` | `{"phyzome_redo_v1":[...],"head":...}`: earlier states `undo` left, the next to redo last; `head` is the BLAKE3 revision they apply to. At most 16 snapshots and 24 MiB ([why](#limits-nothing-is-dropped)). Removed when its last state is redone or a change clears it. | `undo`, `redo`; removed by `edit`, `take restore`, `take mix` |
| `DIR/.song.json.phyzome-takes/NAME.json` | the project's exact bytes when the take was saved | `take save` only |

PHYZOME stages and syncs replacements, renames them into place and syncs the directory. A take is always saved under a new name, never over another take. Keep these files with the project when you copy it.

Output names ending in `.phyzome-undo`, `.phyzome-redo`, `.phyzome-takes` or `.phyzome-feed` are reserved. So are hidden delivery receipt names such as `.NAME.wav.phyzome-delivery`: the filename must start with a dot and end in `.phyzome-delivery` (ignoring ASCII case), with no `.wav` required. A new project, MIDI file or WAV is refused where an undo journal, redo file, takes directory or feed already exists for its name. A neighboring receipt alone does not block fresh output; [`deliver`](delivery.md) checks receipts separately.

You cannot direct output **inside** a takes directory, at any depth: `edit .song.json.phyzome-takes/a.json` and `new .song.json.phyzome-takes/sub/new.json '{…}'` are refused. Reading a take is fine: `inspect` or `audition` it like any project.

**Long file names.** A project name can be up to 241 bytes (its journal `.NAME.phyzome-undo` then has the system's maximum of 255). The redo file's name is exactly as long as the journal's, so redo always works where undo does. The takes directory's name is one byte longer: for a 241-byte name it cannot exist, so it counts as absent (every other command works), `take list` shows no takes and `take save` is refused before anything is written, asking for a shorter name. From 242 bytes, `new`, `import`, `midi` and WAV outputs fail on the journal name.

## Takes

A take is a named copy of the project's exact bytes. Take names follow the id rule `[a-z][a-z0-9_]{0,31}`: no dots, slashes, capitals or spaces. `@current` is not a take name; it means the project itself in `mix` and `audition` requests.

- **Immutable.** Saving under an existing name is refused (`take a already exists; takes are immutable, so choose a new name`). There is no overwrite and no delete command; a person can remove a file by hand. No PHYZOME command changes a take's bytes.
- **Validated.** `save` refuses a project that does not load. `restore` and `mix` require the exact filename shown by `list`: `B.json` cannot supply take `b`, even on a case-insensitive disk. An exact match that cannot be loaded is refused (`take x is damaged: ...`).
- **Limits.** At most 64 entries in the takes directory, each take at most 4 MiB (the project limit), 64 MiB in all. Everything counts except the separately bounded selection file.
- **Free for the cache.** Takes share unchanged layers, and the [stem cache](cache.md) is keyed by layer content, so auditioning two takes synthesizes only the layers that differ, and switching back costs nothing while both sets of entries are cached. Take commands never touch the cache.
- `save` with `--if-match HASH` saves only if the project is still the revision you inspected.

### List

```json
{"ok":true,"command":"take list","revision":"cf175391…712e","directory":"/work/.take.json.phyzome-takes",
 "takes":[{"name":"a","revision":"27faa699…2677","bytes":18451,"current":false,
   "title":"Eight bars","bpm":96.0,"beats":32.0,"seed":0,
   "layers":["pad","bass","lead","kick","snare","hat"],"locks":[],
   "differs":{"layers":["pad","bass"],"only_in_take":[],"only_in_project":[],"project":[]},
   "mixable":true},"…"],
 "damaged":[],
 "limits":{"takes":64,"bytes_per_take":4194304,"bytes_total":67108864}}
```

- `revision` is the same BLAKE3 digest `inspect --revision` prints for those bytes. `current` is true when the take's bytes equal the project's.
- `differs.layers` names layers present in both whose content differs. `differs.project` names any of `title`, `bpm`, `tempo_map`, `beats`, `seed` and `memory` that differ. `mixable` is false when tempo, length or seed differ, since such a take cannot lend layers to the project.
- Takes are sorted by name. Anything else in the directory is listed under `damaged` with a reason, never skipped: a file that is not `NAME.json`, a take that does not load, a link or subdirectory, or a `.partial-*` file an interrupted save left (safe to delete).

### Restore

`take FILE restore NAME` makes the project the take's exact bytes. Changes go through the undo journal, honor `--if-match`, clear redo and return `changed`, `revision`, `layers_changed`, `layers_added` and `layers_removed`. With identical bytes the guard still applies, but only the selection can change: `changed:false`, history untouched.

### Identity

`summary FILE` returns `summary_version:1` independently of the tool version. `layers` lists IDs in score order. `duration_frames` includes the renderer's tail (none for dry audio); `duration_seconds` divides by `sample_rate`. This reads the score, not the media. See `schema` → `outputs.summary`.

The immutable name identifies a take within this project. `current` remains byte equality, possibly true for several takes. Exactly one match has `active:true`; `active_take` in both list and summary names it, or is null without a match. Save and restore select by name for that revision. Undo, redo and edits returning to those bytes see the latest selection for them. The bytes include `saved_by`, the version that saved the file: after an edit there and back in another version than the take was saved by, `differs` is empty but the take is not `current`; undo or restore bring it back. A revision guards project bytes, **not** selection; refresh after save or restore even if the digest did not change.

Legacy projects need no rewrite: absent a matching selection, the first matching name in ASCII order wins. Only the exact on-disk spelling counts, even on case-insensitive volumes. For example, `B.json` is damaged, not a match for `b`. Links cannot be active.

Keep `.active-v1` in the takes directory (up to 8192 bytes, `phyzome_active_v1` maps up to 64 revision hashes to names). Invalid metadata is refused, not overwritten. Selection is published atomically **after** the take or project; if interrupted between writes, the musical change stands and the old preference or fallback applies. Inspect before retrying; restore the desired name rather than saving it again.

### Mix

```json
{"base":"a","layers":{"pad":"b"}}
```

reads "everything from take `a`, except the pad from take `b`". `base` is a take or `@current` (the default). `layers` maps layer ids to the take (or `@current`) each comes from; it needs 1 to 32 entries, each id once.

- A named layer replaces the **whole** layer of the same id in the base: notes, patch, mix settings, lanes, gestures and performance. The id must exist in both. Layer order is the base's.
- Tempo, length and seed belong to the project, not to a layer, and every layer's sound depends on all three. A source whose `bpm`, `tempo_map`, `beats` or `seed` differ from the base is refused, naming them (`cannot take bass from fast: its bpm differs from the base a (bpm 96 against bpm 80)`), rather than producing a layer that no longer sounds as it did in that take.
- Memory (sections, motifs, locks, preferences) comes from the base.
- The result is validated and saved like an edit (normalized JSON), then committed as one guarded, reversible step. A mix whose result equals the project is a no-op.
- The response names the `base` and `from`, and, against the project before the mix, `layers_changed`, `layers_added` and `layers_removed` (a base take may have other layers than the project).

Mixing `{"base":"a","layers":{"bass":"b"}}` when `b` is `a` plus a bass edit gives exactly the bytes the bass edit alone gives on `a`.

## Locks

Restore and mix are checked exactly like an `edit`: the transition from the **current** project to the result must pass every lock the current project holds (`phyzome guide memory`). A refused restore or mix names the lock and writes nothing:

```json
{"ok":false,"error":"mix refused: lock pedal protects layer root; nothing was written"}
{"ok":false,"error":"cannot restore take r: lock pedal protects layer root; nothing was written"}
```

- **A take that differs where a lock protects** is refused, whatever the take's own locks say. Mix only the layers the locks allow, or remove the lock first with an explicit `{"op":"unlock","id":"pedal"}` edit.
- **A take without a lock the project has** is refused with `explicit unlock required: ID`, exactly as an edit that drops a lock without `unlock`. Restoring or mixing never removes a lock implicitly. Unlock first; the restore then brings back whatever locks the take holds.
- **A take with extra locks** may be restored: adding a lock is always allowed, as in an edit.
- `undo` and `redo` are not checked against locks. Each replays a transition the history records: `undo` returns to the state the project held before the last change, and `redo` applies only when the project is exactly the revision the redo file was recorded for, so it repeats a change made from these very bytes, which was checked then (an explicit `unlock` included). Checking again would refuse the redo of an `unlock`.
- **Hand-written history is trusted like a hand-edited project.** The journal and redo file are plain JSON beside the project. A person (or another program) who writes one by hand can put any valid project in it, locks or not, exactly as they could write that project into the file itself. Locks guard PHYZOME's own changes, not access to the files.

## Redo

`undo` now records the state it left in the redo file; `redo` re-applies the most recent one.

- `redo` pushes the current state onto the undo journal like an edit, so `undo` after `redo` works, in both directions, as often as you like. The response adds `redo_left`.
- Any changing `edit`, `take restore` or `take mix` clears the redo history. A no-op leaves it alone. `take save` does not touch it.
- `nothing to redo` is a clean error when there is none.
- **Redo applies exactly when the project's bytes are the revision the redo file records** (its `head`). Otherwise `redo` refuses with `the redo history is stale: ...` and applies nothing. That happens when something that knows nothing of redo (another program, or a hand edit) changed the project in between, or someone replaced the file. However the project got back to that revision, redo then replays a real earlier transition.
- The stale file is **kept**, so `redo` keeps refusing the same way rather than silently forgetting; the next `undo` replaces it and the next changing edit removes it. A damaged redo file, or one holding a state that is not a valid project, is refused naming the file: remove it to discard the redo history; the undo journal is unaffected.

### Limits: nothing is dropped

`undo` never discards a state that `redo` could otherwise restore, and never does so silently: whatever the journal holds, undoing all of it and redoing all of it returns to the exact starting bytes.

- The undo journal keeps 16 snapshots and 16 MiB, oldest dropped first when an edit, restore, mix or redo pushes past them. That is how far back you can go.
- The redo file holds at most 16 snapshots and 24 MiB (16 MiB + 2 × 4 MiB). Every state in it was the project or in the journal at the last change, so it can outgrow the journal only by the last change's project, which escapes to at most 8 MiB inside a JSON string (a 4 MiB project whose every byte is a quote or newline), minus the state the project holds. 24 MiB is therefore never too small, unless a redo history was revived (next point).
- Nothing ever trims the redo file. A revived redo history could need more: a change made without redo can leave the recorded revision and come back to it with more journal entries in between, and so can an interrupted change that lands on it (see [interruptions](#interruptions)). Then `undo` refuses, names the limit and changes nothing. `redo` first, or remove the redo file to discard that history.

## Interruptions

Replacements are atomic: the file is either old or new. New files normally appear complete. Where atomic no-replace publication is unsupported (for example on FAT/exFAT), PHYZOME creates the final name exclusively and writes there. The file can be visible while incomplete and remain so after interruption. Inspect it before retrying.

- An incomplete first undo journal or redo file fails validation instead of being applied. The project has not yet changed.
- An incomplete take can occupy its final `NAME.json`. `take list` reports damaged entries; `take save` will not overwrite them.

For interruptions **between completed writes**, the order matters:

- **edit, restore, mix, redo:** journal (current state pushed), then project, then redo file. Killed after the journal: the project is unchanged and the next command drops the pushed snapshot. Killed after the project: the change is complete; a redo file the edit did not get to remove normally no longer matches the project and is refused as stale.
- **undo:** if the journal still held a snapshot an interrupted command left (the next command always drops it), the journal is first stored as reconciled: a consistent journal without the leftover snapshot (if the interrupted change had trimmed the oldest entry at the limit, that entry stays gone). Then the redo file (current state pushed), then the project, then the journal. Killed after the redo file: its newest entry equals the project, so it is dropped and the earlier redo history is intact. Killed after the project: the journal's newest entry equals the project and is dropped.
- That first write matters for a **second** interruption: an edit killed after its journal write, then an undo killed after its project write, would otherwise leave a journal matching neither state.
- No order applies a snapshot twice. Two edge cases revive a redo history an interrupted edit, restore or mix did not get to remove, and both replay real earlier transitions: the change produced **exactly** the redo file's newest state (indistinguishable on disk from an interrupted `redo` of it, so the history continues as after a redo), or **exactly** the revision a stale redo file was recorded for (the file then applies again, by the rule above).

The intermediate states are constructed on disk and checked in `tests/takes.rs`.

## A/B audition

```json
{"start":16,"end":32,"compare":["a","b"]}
```

on an eight-bar score at 96 BPM writes one WAV: bars 5 to 8 of take `a`, half a second of digital silence, then the same bars of take `b`. Each version is a take of FILE or `@current`, the project itself.

| Field | Meaning | Default |
| --- | --- | --- |
| `compare` | `[A, B]`, two different versions | (plain audition) |
| `start`, `end`, `solo`, `mute` | as for a [plain audition](audition.md), applied to each version | |
| `match` | bring the louder version down to the quieter one | `true` |
| `gap_seconds` | digital silence between A and B, 0 to 5 s | `0.5` |

- **Same beats, not the same seconds.** The range is in beats of each version, so two tempos give two halves of different lengths; both are reported. Each layer id in `solo` or `mute` must exist in both versions.
- **Matching.** Each half is measured with the core BS.1770 meter ([delivery](delivery.md)). The louder one is scaled **down** to the quieter one's integrated loudness: never a boost, so nothing can clip. Each word is multiplied and rounded half away from zero, without dither, and the gain is refined on measurements of the rounded words until the halves are within 0.1 LU (the remaining difference is typically below 0.0001 LU). If either half has no measurable loudness (shorter than 400 ms, silent, or below −70 LUFS), matching is refused; set `"match":false`.
- **A matched A/B is not print-exact.** The gained half differs from the print by the gain. The other half, and both halves with `"match":false`, are byte-identical to a plain audition of that version. The response says which.
- `match` and `gap_seconds` are refused without `compare`. A plain audition request and its bytes are unchanged.

Response (the eight-bar example of [range audition](audition.md#try-it), bars 5–8, take `b` = a brighter bass and a quieter pad, cold cache; some fields shortened):

```json
{"ok":true,"command":"audition","compare":["a","b"],"start":16.0,"end":32.0,
 "match":true,"print_exact":false,
 "note":"matched: one half was turned down, so it is not print-exact; \"match\":false gives two print-exact halves",
 "gap_frames":24000,"gap_seconds":0.5,"b_start_frame":504000,"frames":984000,"seconds":20.5,
 "difference_lu_before":0.0824,"difference_lu":5.3e-10,
 "versions":[
  {"version":"a","revision":"27faa699…","bpm":96.0,"wav_start_frame":0,
   "start_frame":480000,"end_frame":960000,"frames":480000,"seconds":10.0,
   "before":{"integrated_lufs":-18.218,"sample_peak_dbfs":-3.845},"gain_db":-0.0824,
   "after":{"integrated_lufs":-18.3004,"sample_peak_dbfs":-3.927},"print_exact":false,
   "synthesized":["pad","bass","lead","kick","snare","hat"],"reused":[],"silent":[], "…":"…"},
  {"version":"b","revision":"cf175391…","bpm":96.0,"wav_start_frame":504000,
   "frames":480000,"gain_db":0.0,"print_exact":true,
   "before":{"integrated_lufs":-18.3004,"sample_peak_dbfs":-4.011},
   "synthesized":["pad","bass"],"reused":["lead","kick","snare","hat"],"silent":[], "…":"…"}]}
```

- `b_start_frame` is where B starts in the WAV (A's frames plus the gap). Split there to compare the halves in another tool.

To run it, on the score of [range audition](audition.md#try-it):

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
phyzome take "$work/take.json" save a
phyzome edit "$work/take.json" '[{"op":"set","layer":"bass","param":"tone","value":0.62},{"op":"set","layer":"pad","param":"gain","value":0.4}]'
phyzome take "$work/take.json" save b
phyzome audition "$work/take.json" "$work/ab.wav" '{"start":16,"end":32,"compare":["a","b"]}' > "$work/ab.json"
python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["b_start_frame"]==504000, r; print("B starts at frame", r["b_start_frame"])' < "$work/ab.json"
```
- Per version: the frames of its own print, `common_trim_db`, the layers summed, which layers were `synthesized`, `reused` or `silent` for that version, loudness `before` and `after` matching, and `gain_db`. `difference_lu` is measured on the written words of each half.

## Format

The undo journal is format version 1 (`phyzome_undo_v1`) and the redo file `phyzome_redo_v1`. Project files and undo journals saved by earlier builds open as they are.
