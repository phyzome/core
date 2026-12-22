# Project changes · watch v1

`phyzome watch song.json` returns one JSON response and exits. It starts
tracking the current project, not prior undo history. This is not `cues`:
there are no playback, note or clip notifications.
Use `watch_version:1` for this protocol.

1. On `resync:true` (first call, unknown or expired cursor, lost feed or
   detected external revision), discard cached state. `events` is empty.
   Read `inspect song.json --revision` and check that its revision matches
   the watch response; if not, restart without a cursor. Save the snapshot
   and watch cursor together.
2. Poll `phyzome watch song.json --since CURSOR` with that opaque 64-character
   lowercase hex token. `revision` is the current project byte hash, **not**
   a cursor. At the head, `resync:false` and `events:[]` mean nothing changed.
3. Apply `events` oldest first. Each gives `command`, `previous_revision`,
   `revision`, `affected_layers` and its own `cursor`. Persist each cursor
   atomically with the consumer's update, or commit the whole batch with the
   response cursor. A retry from an older cursor intentionally replays the
   same IDs. Deduplicate by cursor, never by hash: undo can return to an
   earlier hash. Independent readers do not consume each other's events.

Exactly one record per committed byte transition, including a multi-edit
batch, `undo`, `redo`, `take restore` or `take mix`. Failed preconditions,
no-ops, take saves, auditions and renders produce none. Publication counts
even if a later history or metadata write fails. Sorted layer IDs cover
changed, added, removed or repositioned layers and direct duck dependents;
tempo, length or seed changes invalidate all layers. Project-only changes
can have an empty list (for example, title or memory). These IDs describe
score dependencies, not which printed WAVs differ: a new common trim
derived from the whole mix can also change otherwise untouched stems.

Tracking needs a writable project directory. PHYZOME uses the writer lock
and a private `.song.json.phyzome-feed` (1 MiB limit, last 64 commits plus
one staged intent). It verifies the staged revision against published bytes
before exposing it. No changes to project, undo or audio formats. Preserve
the sidecar with history. On corruption PHYZOME refuses tracking and changes;
preserve the files and restart on a fresh project copy. Only cooperating
PHYZOME writers are covered: external changes between polls that return to
the same bytes cannot reliably be observed. Start a new baseline after
manual replacement or restoring backups.

A poll takes the same exclusive, non-blocking lock as a writer, on the
project's folder, not the file. So polls and writers on any project in
that folder can refuse each other, and each other's polls: the poll or
the writer that arrives second exits 1 with `cannot lock output parent`
and writes nothing (`render` first waits up to sixty seconds). Retry with the same cursor.
