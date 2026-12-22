# Cached render transport v1

`transport` tracks a client's immutable render. It never opens an audio
device or streams audio. The client supplies a monotonic clock and owns
playback. See `musician` → `transport` and `schema` → `outputs.transport`.

For a writable project and a **new** WAV path, with Python 3:

```python
import json, subprocess

def command(*args):
    return json.loads(subprocess.check_output(["phyzome", "transport", "song.json", *args]))

p = command("prepare", "cached.wav")
for action, us, extra in [
    ("play", 0, []), ("position", 125000, []), ("pause", 250000, []),
    ("seek", 300000, ["0"]), ("play", 400000, [])
]:
    p = command(action, p["render_id"], p["token"], str(us), *extra)
    print(p["playing"], p["elapsed_frames"], p["total_frames"],
          p["elapsed_seconds"], p["total_seconds"])
```

Prepare uses the same cached stems, trim and tail as `audition FILE OUT.wav
'{}'` and starts paused at zero. It also starts change tracking for the
project, as a first `watch` does: it creates the `.song.json.phyzome-feed`
sidecar if it is missing. `render_id` is the lowercase BLAKE3 hash
of the **entire** stereo PCM24 WAV. Keep those bytes or verify the hash
when reloading; subsequent calls don't read the WAV or render again.
Use the latest opaque token (≤1024 bytes) and matching ID in order.
Each client can keep its own chain. Retrying identical input is deterministic
while the project is current. Reusing an older token forks the timeline:
the checksum detects accidental damage, not deliberate forgery or replay.

`TICK_US` is unsigned decimal u64 microseconds from a fixed client origin,
nondecreasing across calls, including pauses. Each action first advances
to its tick. Play and pause set the running state; position only samples.
Only seek takes a final argument: an absolute unsigned frame from zero
through `total_frames`, inclusive. A seek resets fractional time and
preserves the current playing state except that EOF always stops. Seek
back then play to restart. No other action moves backward.

Frames are authoritative; seconds are frames / 48000. Integer carry across
polls and pauses keeps the reported position less than one frame (20.834 µs)
behind exact supplied time, with no accumulated drift. This is not a
measurement of device latency, scheduling or audible synchronization.

Each call checks project `revision` and [watch](watch.md) `cursor` under
the writer lock. A changed generation refuses the old token, even after
undo restores identical bytes. Stop and prepare a fresh WAV on stale state.

Every call, `prepare` included, takes the same exclusive, non-blocking
lock as a writer, on the project's folder, not the file. So transport
calls, `watch` polls and writers on any project in that folder can refuse
each other: the one that arrives second exits 1 with `cannot lock output
parent` and writes nothing (`render` first waits up to sixty seconds). Retry with the same token. Watch's sidecar and
external writer limitations apply. A response describes its snapshot, not
a guarantee against later edits. Transport never creates undo entries,
edits the score or emits project change events.
