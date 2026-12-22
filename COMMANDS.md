# PHYZOME command reference

Run these examples with Bash, Python 3 and `phyzome` on your `PATH` ([install](docs/install.md)). The scripted fixtures build their own scores in fresh temporary folders; the “Your own score” walkthrough uses a copy you provide. The binary carries no example scores. From a source checkout, `cargo build --release --locked` builds `target/release/phyzome`; put `target/release` on your `PATH`. No audio device or display is required.

Besides starting from nothing, the recipes cover the [stem cache](docs/cache.md), [range audition](#change-one-part-and-hear-eight-bars), [timing and delivery](#deliver-30-seconds-that-hit-five-moments) and [takes with redo and a loudness-matched A/B](#compare-two-takes-and-keep-one). The [interface table](#interface) lists every command.

**Preflight every edit.** Run `phyzome diff FILE JSON` with the exact request you intend to apply. Review each `path`, `before` and `after` in `changes`, then run `phyzome edit FILE JSON --if-match REVISION` with the preview's `revision`. If you selected targets from an earlier inspection, first check that the two revisions agree. If the edit is refused as stale, inspect again and make a new preview; don't just refresh the hash. `changed:false` needs no write or undo. A preview checks score changes, not how they sound or whether a save will succeed.

The scripted fixtures below print previews and apply their known requests automatically. For your own score, stop and read the preview before applying it.

## Start a piece from nothing

No import and no hand-written JSON: `fit` picks a tempo and length for 24 seconds with a turn at 12 s, `new` writes an empty project, and every later step is an edit whose shape `schema` describes. With Python 3. The project file is only ever written by `new` and `edit`. See [start from nothing](docs/new.md) for `new`, `schema`, the starting levels per voice and the error format.

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
python3 -I - "$p" "$work" <<'PY'
import json, subprocess, sys
p, work = sys.argv[1], sys.argv[2]
def cli(*args):
    return json.loads(subprocess.check_output([p, *map(str, args)]))
def apply_edit(score, ops, expected=None):
    request = json.dumps(ops)
    plan = cli("diff", score, request)
    print(json.dumps(plan), flush=True)
    assert plan["changed"] and (expected is None or plan["revision"] == expected), plan
    return cli("edit", score, request, "--if-match", plan["revision"])
schema = cli("schema")
ops = {b["properties"]["op"]["const"] for b in schema["inputs"]["edit"]["schema"]["$defs"]["edit_op"]["oneOf"]}
assert {"add_layer", "pattern", "insert", "section"} <= ops, ops
# 1. A tempo and a whole number of bars for 24 s, with a note able to land at 0 and 12 s.
markers = [{"id": "open", "at": 0}, {"id": "turn", "at": 12}]
top = cli("fit", json.dumps({"seconds": 24, "markers": markers}))["candidates"][0]
assert not top["misses"], top
# 2. An empty project with one layer; its revision guards the first edit.
song = f"{work}/song.json"
made = cli("new", song, json.dumps({"title": "From nothing", "bpm": top["bpm"], "beats": top["score_beats"],
                                    "layers": [{"id": "pad", "voice": "poly"}]}))
print(made["bpm"], "BPM,", made["beats"], "beats,", made["seconds"], "s")
end = made["beats"]
# 3. Three more layers, then notes: chords, a bass that follows them, drums, a note on each marker.
apply_edit(song, [{"op": "add_layer", "id": "bass", "voice": "round"},
                  {"op": "add_layer", "id": "lead", "voice": "pluck", "pan": 0.25},
                  {"op": "add_layer", "id": "drums", "voice": "thump"}], made["revision"])
apply_edit(song, [
    {"op": "pattern", "pattern": {"layer": "pad", "start": 0, "end": end, "step": 8, "chord": [50, 57, 62, 65], "gate": 1, "vel": 64}},
    {"op": "pattern", "pattern": {"layer": "bass", "start": 0, "end": end, "step": 2, "held": "pad", "range": [36, 60], "octave": -1, "vel": 84}},
    {"op": "pattern", "pattern": {"layer": "drums", "start": 0, "end": end, "step": 1, "key": 36, "rhythm": "Xxxx", "vel": 88, "accent": 108}}]
    + [{"op": "insert", "layer": "lead", "note": {"beat": m["score_beat"], "len": 1, "key": 76, "vel": 100}} for m in top["markers"]])
# 4. A recipe answers between the two lead notes; name the two halves.
arp = cli("recipes", json.dumps({"id": "phrase_arp", "layer": "lead", "start": 2, "end": 10}))["recipes"][0]["ops"]
half = top["markers"][1]["score_beat"]
apply_edit(song, arp + [{"op": "section", "section": {"id": "open", "start": 0, "end": half}},
                       {"op": "section", "section": {"id": "turn", "start": half, "end": end}}])
# 5. Hear two bars, check the length and both markers against note starts, deliver, render.
cli("audition", song, f"{work}/two-bars.wav", json.dumps({"start": 0, "end": 8}))
req = {"seconds": 24, "markers": [dict(m, land="note") for m in markers]}
assert cli("fit", song, json.dumps(req))["pass"]
print(cli("deliver", song, f"{work}/piece.wav", json.dumps(req))["frames"], "frames delivered")
cli("render", song, f"{work}/render")
PY
for i in 1 2 3; do "$p" undo "$work/song.json" > /dev/null; done
"$p" inspect "$work/song.json" | python3 -I -c 'import json,sys; print([l["id"] for l in json.load(sys.stdin)["layers"]])'
```

Listen to `piece.wav`: the pad's notes from the start (a `pattern` with `chord` plays its keys one per step, a broken chord; write a held chord with one `insert` per note), the bass, the drums, and a lead note on 0 s and 12 s with a short arpeggio answering in between. The three undos step back through the edits to exactly what `new` wrote, one `pad` layer and no notes.

## One take, from score to audio and back

Run in Bash with Python 3. The working directory is disposable; keep the path it prints. It builds an eight-bar score (pad, bass, a pluck lead from bar 3, and the three newer drum voices), checks that it survives MIDI byte for byte, edits it, renders and undoes. The exported audio retains the edits even after undo.

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
take="$work/take.json"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$take" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
apply_edit "$take" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
song="$take"
"$p" inspect "$song" > "$work/inspected.json"
"$p" midi "$song" "$work/score.mid"
"$p" import "$work/score.mid" "$work/reimport.json"
cmp "$song" "$work/reimport.json"
apply_edit "$song" '[
  {"op":"set","layer":"bass","param":"gain","value":0.6},
  {"op":"modify","layer":"lead","index":0,"note":{"beat":8.5,"len":0.5,"key":75,"vel":86}},
  {"op":"automation","layer":"lead","points":[{"beat":0,"value":0.2},{"beat":30,"value":0.8}]}
]'
"$p" render "$song" "$work/audio"
"$p" undo "$song"
cmp "$song" "$work/reimport.json"
```

Open `audio/mix.wav` in a player. The stereo 48 kHz, 24-bit PCM files in `audio/stems/` share the same start, length and four-second release tail. Import them at the same origin, without stretching or adding the mix on top.

## Move a held chord

With Bash and Python 3. A new project at 90 BPM holds one `poly` chord, `chord` (D minor), from beat 0 to 30. Its filter LFO is set to **zero depth** first: a faster rate alone won't introduce modulation. Set a constant rate with one lane, then use one gesture to raise the depth and delay send from beat 8 to beat 16, hold until beat 18 and return by beat 27. The gesture affects **all** sounding notes on `chord`.

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
take="$work/take.json"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$take" '{"title":"Held chord","bpm":90,"beats":36,"layers":[{"id":"chord","voice":"poly"}]}'
apply_edit "$take" '[{"op":"set","layer":"chord","param":"lfo_depth","value":0},
  {"op":"insert","layer":"chord","note":{"beat":0,"len":30,"key":50,"vel":70}},
  {"op":"insert","layer":"chord","note":{"beat":0,"len":30,"key":57,"vel":64}},
  {"op":"insert","layer":"chord","note":{"beat":0,"len":30,"key":62,"vel":64}},
  {"op":"insert","layer":"chord","note":{"beat":0,"len":30,"key":65,"vel":64}}]'
cp "$take" "$work/start-copy.json"
"$p" params > "$work/params.json"
"$p" inspect "$take" --revision > "$work/start.json"
ops='[
  {"op":"lane","layer":"chord","lane":{"param":"lfo_hz","points":[{"beat":0,"value":0.25}]}},
  {"op":"gesture","layer":"chord","gesture":{"id":"swell",
    "points":[{"beat":8,"value":0,"curve":"smooth"},
              {"beat":16,"value":1,"curve":"hold"},
              {"beat":18,"value":1,"curve":"smooth"},
              {"beat":27,"value":0}],
    "links":[{"param":"lfo_depth","from":0,"to":0.45},
             {"param":"delay_send","from":0,"to":0.5}]}}
]'
"$p" diff "$take" "$ops" > "$work/plan.json"
cat "$work/plan.json"
revision() { python3 -I -c 'import json,sys; print(json.load(sys.stdin)["revision"])'; }
before=$(revision < "$work/start.json")
test "$before" = "$(revision < "$work/plan.json")"
render() {
  PHYZOME_METERS=1 "$p" render "$take" "$work/$1" 2>"$work/$1-meters.json" ||
    { cat "$work/$1-meters.json" >&2; return 1; }
  cat "$work/$1-meters.json"
}
render before
"$p" edit "$take" "$ops" --if-match "$before" > "$work/receipt.json"
cat "$work/receipt.json"
after=$(revision < "$work/receipt.json")
test "$before" != "$after"  # Never undo a no-op.
cp "$take" "$work/edited.json"
render after
"$p" undo "$take" --if-match "$after"
cmp "$work/start-copy.json" "$take"
```

Compare `before/mix.wav` and `after/mix.wav`. The send controls new input; stored echoes can outlast the return. The rate lane remains at 0.25 Hz in `edited.json`. No notes or CC1 are replaced. For a single-variable comparison, repeat on a fresh copy with just one gesture link.

`PHYZOME_METERS=1` sends JSON to **stderr** on successful render. Check `common_trim_db`: attenuation applies to every stem and can change otherwise protected WAVs. `tail_risk` flags a pre-trim, pre-fade stem peak of at least −80 dBFS in the last two seconds. Check `last_2s_peak` and `fade_window_peak` (linear, final 250 ms for the latter); a flag is not proof of a cut. For a longer tail, increase `beats` on a fresh copy within the duration limit, keeping gates fixed. See `phyzome guide endings` and `phyzome guide mixing`.

## Change one part and hear eight bars

With Bash and Python 3, on an eight-bar score built first. It is 96 BPM, so bars 5–8 are beats 16 to 32, 10 s. `audition` writes just that range of the print from the [stem cache](docs/cache.md): with nothing changed it takes well under a second, and after the edit only `bass` is synthesized again. The file holds exactly the samples a full `render` would hold in those frames. Solo and mute exist only in the audition: they never touch the score. See [range audition](docs/audition.md).

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
take="$work/take.json"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$take" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
apply_edit "$take" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
bars='{"start":16,"end":32}'
"$p" audition "$take" "$work/before.wav" "$bars"
apply_edit "$take" '{"op":"set","layer":"bass","param":"tone","value":0.62}' > "$work/receipt.json"
"$p" audition "$take" "$work/after.wav" "$bars" > "$work/after.json"
python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["synthesized"]==["bass"], r; print(r["frames"], "frames;", r["seconds"], "s; reused", r["reused"])' < "$work/after.json"
"$p" audition "$take" "$work/bass-alone.wav" '{"start":16,"end":32,"solo":["bass"]}'
"$p" audition "$take" "$work/no-bass.wav" '{"start":16,"end":32,"mute":["bass"]}'
"$p" render "$take" "$work/print"
python3 -I - "$work" <<'PY'
import pathlib, sys
d = pathlib.Path(sys.argv[1])
mix = (d / "print/mix.wav").read_bytes()[44:]
after = (d / "after.wav").read_bytes()[44:]
start = 16 * 30000 * 6   # 30,000 frames per beat at 96 BPM, 6 bytes per frame
assert after == mix[start:start + len(after)], "audition differs from the print"
print("after.wav equals frames 480,000-960,000 of print/mix.wav")
PY
```

Listen to `before.wav` and `after.wav`, then `bass-alone.wav` and `no-bass.wav`. Omit `end` to run to the end of the print, including the 4 s tail: `{"start":24}` is the last two bars and the tail. `bass-alone.wav`'s response gives the bass's own sample peak over those bars in `layer_peaks_dbfs`. The common trim is always the whole score's, even for a soloed layer, so a soloed stem sits at its level in the mix. Muting a layer in the score with `edit` is different: it can change that trim.

## Compare two takes and keep one

With Bash and Python 3, on an eight-bar score built first. Save it as take `a`, brighten the bass and lower the pad in one edit, and save that as take `b`. One audition writes bars 5–8 of `a`, half a second of silence, then the same bars of `b`, the louder one turned down to the quieter one's loudness: only `pad` and `bass` are synthesized for `b`. Then keep the bass and drums from `a` and the pad from `b` with `take mix`, step back and forth with `undo` and `redo`, and return to the original with `take restore`. See [takes, redo and A/B](docs/takes.md).

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
take="$work/take.json"
"$p" new "$take" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
apply_edit "$take" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
cp "$take" "$work/original.json"
rev() { "$p" inspect "$take" --revision | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["revision"])'; }
"$p" take "$take" save a
# One preflighted edit: a brighter bass and a quieter pad.
apply_edit "$take" '[{"op":"set","layer":"bass","param":"tone","value":0.62},
                     {"op":"set","layer":"pad","param":"gain","value":0.4}]'
"$p" take "$take" save b
"$p" take "$take" list > "$work/takes.json"
python3 -I -c 'import json,sys; [print(t["name"], t["differs"]["layers"]) for t in json.load(sys.stdin)["takes"]]' < "$work/takes.json"
# Bars 5-8 of A, half a second of silence, the same bars of B, matched in loudness.
"$p" audition "$take" "$work/ab.wav" '{"start":16,"end":32,"compare":["a","b"]}' > "$work/ab.json"
python3 -I -c '
import json,sys
r = json.load(sys.stdin)
assert r["difference_lu"] <= 0.1, r
for v in r["versions"]:
    print(v["version"], "from frame", v["wav_start_frame"], round(v["before"]["integrated_lufs"], 2), "LUFS,",
          round(v["gain_db"], 2), "dB, synthesized", v["synthesized"])' < "$work/ab.json"
# Keep bass and drums from A, the pad from B: one guarded, reversible edit.
"$p" take "$take" mix '{"base":"a","layers":{"pad":"b"}}' --if-match "$(rev)"
"$p" undo "$take"
cmp "$take" "$work/.take.json.phyzome-takes/b.json"
"$p" redo "$take"
"$p" take "$take" restore a
cmp "$take" "$work/original.json"
```

The audition reports `b_start_frame` (504,000 here: 10 s of `a` plus the 0.5 s gap), each version's loudness before and after and the gain applied. A matched A/B is **not** print-exact, since one half was turned down; add `"match":false` for two halves that are each byte-identical to a plain audition of that take. Takes live in the hidden `.take.json.phyzome-takes/` beside the project and never change. `take mix` and `take restore` are checked against the project's locks like any edit: a mix that would change a locked layer is refused with the lock's id.

## Deliver 30 seconds that hit five moments

Given only a length, five times in seconds and a loudness, this finds a tempo that puts every time on the grid, writes a small score with a note on each, lowers two layers over two ranges given in seconds, checks the score, delivers exactly 1,440,000 frames at −18 LUFS and prints the cue frames. Then it changes the bass and delivers again: only `bass` is synthesized. With Python 3. The composing is yours: PHYZOME only does the arithmetic and the finishing. See [timing and delivery](docs/delivery.md).

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
python3 -I - "$p" "$work" <<'PY'
import json, pathlib, subprocess, sys
p, work = sys.argv[1], pathlib.Path(sys.argv[2])
def cli(*args):
    return json.loads(subprocess.check_output([p, *map(str, args)]))
def apply_edit(score, ops):
    request = json.dumps(ops)
    plan = cli("diff", score, request)
    print(json.dumps(plan), flush=True)
    assert plan["changed"], plan
    return cli("edit", score, request, "--if-match", plan["revision"])
markers = [{"id": "open", "at": 0}, {"id": "lift", "at": 4.2}, {"id": "turn", "at": 9.5},
           {"id": "peak", "at": 21}, {"id": "out", "at": 27.5}]
# 1. A tempo and bar grid that puts every marker on a sixteenth note.
fit = cli("fit", json.dumps({"seconds": 30, "markers": markers, "tolerance_ms": 10, "subdivision": 4}))
top = fit["candidates"][0]
assert not top["misses"], top["misses"]
bpm, beats = top["bpm"], top["score_beats"]
print(bpm, "BPM,", top["bars"], "bars of 4")
# 2. A small score at that tempo, with a note starting on each marker.
def layer(i, voice, gain, notes, space=0.2):
    return dict(id=i, voice=voice, gain=gain, pan=0, tone=0.45, space=space, mute=False,
                notes=notes, automation=[])
score = work / "piece.json"
score.write_text(json.dumps(dict(version=1, title="Thirty seconds", bpm=bpm, beats=beats, seed=30, layers=[
    layer("drone", "pad", 0.22, [dict(beat=b, len=min(16, beats - b), key=k, vel=64)
                               for b in range(0, int(beats), 16) for k in (50, 57, 62)]),
    layer("bass", "bass", 0.3, [dict(beat=b, len=2, key=38, vel=80) for b in range(0, int(beats), 4)]),
    layer("accent", "pluck", 0.4, [dict(beat=m["score_beat"], len=0.5, key=74, vel=100)
                                   for m in top["markers"]], space=0)])))
# 3. Leave room on two layers from 4.0 to 9.5 s and 15 to 19.5 s: one preflighted, guarded edit.
ranges = [{"start": 4.0, "end": 9.5}, {"start": 15.0, "end": 19.5}]
batch = []
for i, gain in (("drone", 0.22), ("bass", 0.3)):
    q = {"id": "gain_ranges", "layer": i, "bpm": bpm, "ranges": ranges, "values": {"gain": gain, "depth_db": -9}}
    batch += cli("recipes", json.dumps(q))["recipes"][0]["ops"]
apply_edit(score, batch)
# 4. Check length, each marker on a note start, and loudness.
req = {"seconds": 30, "markers": [dict(m, land="note") for m in markers], "tolerance_ms": 10, "target_lufs": -18}
check = cli("fit", score, json.dumps(req))
assert check["pass"], [c for c in check["checks"] if not c["pass"]]
# 5. Deliver the same request, then the cue sheet.
out = cli("deliver", score, work / "delivery.wav", json.dumps(req))
assert out["frames"] == 1_440_000 and abs(out["integrated_lufs"] + 18) <= 0.5, out
assert all(m["pass"] for m in out["markers"]), out["markers"]
cues = cli("cues", score)
(work / "cues.json").write_text(json.dumps(cues, indent=1))
accent = next(l for l in cues["layers"] if l["id"] == "accent")
for m, n in zip(markers, accent["notes"]):
    print(f'{m["id"]:>4} {m["at"]:>5} s  frame {n["frame"]:>8}  {(n["seconds"] - m["at"]) * 1000:+.3f} ms')
# 6. Change one layer and deliver again: only that layer is synthesized.
apply_edit(score, {"op": "set", "layer": "bass", "param": "tone", "value": 0.7})
again = cli("deliver", score, work / "delivery-2.wav", json.dumps(req))
assert again["synthesized"] == ["bass"], again["synthesized"]
print(out["frames"], "frames,", round(out["integrated_lufs"], 3), "LUFS, peak",
      round(out["sample_peak_dbfs"], 2), "dBFS; re-delivery synthesized", again["synthesized"])
PY
```

Listen to `delivery.wav`: the accents land at 0, 4.2, 9.5, 21 and 27.5 s, the drone and bass dip under 4.0–9.5 s and 15–19.5 s, and the last second fades to exactly zero. `cues.json` lists every bar, beat and note start in seconds and frames. `deliver` reports each marker's check under `markers` too, but never refuses for one: run `fit FILE JSON` first, as above. `fit` proves timing and loudness, not that the music suits its purpose.

## Reuse the synths

`poly` is an analogue-style stereo polysynth with slowly drifting voices. Use simultaneous pitches for chords or single pitches for a melody. `round` gives a thick, centered bass; use a low line and `pan` 0 for a centered part. Neither voice requires particular layer names, note patterns or tempo. Setting `voice` on a layer preserves its ID, notes, CC1, gain, pan, tone, space and mute. Switching to a different voice replaces the previous synth settings with that voice’s defaults, so set the voice **before** dialing in a patch.

For a thicker chord sound, try `velvet` instead of `poly`. To reuse a patch you like from another score, set `voice` to `velvet` on the intended layer, then copy the inspected values as described below. Keep the destination notes and automation.

**Your own score:** inspect a regular file first. For supported MIDI, use `phyzome import my.mid my.json` with a fresh destination. For JSON, copy your score to a fresh `my.json`. Run `phyzome inspect my.json --revision` and keep the revision from that inspection. If the chord and bass layer IDs are `ch1` and `ch2`, the following prepares a take without changing a single note. Otherwise substitute the actual IDs; the CLI uses IDs, not track positions.

```bash
set -eu
p=phyzome
ops='[
  {"op":"set","layer":"ch1","param":"voice","value":"poly"},
  {"op":"set","layer":"ch2","param":"voice","value":"round"}
]'
plan=$("$p" diff my.json "$ops")
printf '%s\n' "$plan"
```

Read `changes` and check that `revision` matches the earlier inspection. If both are as expected, continue in the same Bash shell with Python 3:

```bash
rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); print(r["revision"] if r["changed"] else "")' <<<"$plan")
if [ -n "$rev" ]; then "$p" edit my.json "$ops" --if-match "$rev"; fi
"$p" inspect my.json
"$p" render my.json my-audio
```

**To copy a particular sound**, inspect the donor layer. Set the receiving layer's `voice` first, then its `tone`, `space` and each field of the donor's `synth` object. Keep the receiving layer's notes, CC1 and mix settings. This builds a donor score with a shaped `velvet` layer, `donor`, and an eight-bar score to receive it, copies the patch onto that score's `pad`, renders both versions and checks that only the pad's stem changed:

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$work/donor.json" '{"title":"Donor","bpm":96,"bars":1,"layers":[{"id":"donor","voice":"velvet","tone":0.46,"space":0.25}]}' > /dev/null
apply_edit "$work/donor.json" '[{"op":"set","layer":"donor","param":"thickness","value":0.35},
  {"op":"set","layer":"donor","param":"lfo_hz","value":0.3},{"op":"set","layer":"donor","param":"attack_ms","value":120}]' > /dev/null
take="$work/take.json"
"$p" new "$take" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
apply_edit "$take" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
"$p" render "$work/take.json" "$work/before"
python3 -I - "$p" "$work" <<'PY'
import json, subprocess, sys
p, work = sys.argv[1], sys.argv[2]
donor = json.loads(subprocess.check_output([p, "inspect", f"{work}/donor.json"]))
shaped = next(l for l in donor["layers"] if l["id"] == "donor")
ops = [{"op": "set", "layer": "pad", "param": "voice", "value": shaped["voice"]}]
ops += [{"op": "set", "layer": "pad", "param": k, "value": shaped[k]} for k in ("tone", "space")]
ops += [{"op": "set", "layer": "pad", "param": k, "value": v} for k, v in shaped["synth"].items()]
score, request = f"{work}/take.json", json.dumps(ops)
plan = json.loads(subprocess.check_output([p, "diff", score, request]))
print(json.dumps(plan), flush=True)
assert plan["changed"], plan
subprocess.run([p, "edit", score, request, "--if-match", plan["revision"]], check=True)
PY
"$p" render "$work/take.json" "$work/after"
for f in "$work"/before/stems/*.wav; do
  cmp -s "$f" "$work/after/stems/${f##*/}" || echo "changed: ${f##*/}"
done
```

Only `pad.wav` should be listed (if every stem changed, compare the two responses' `common_trim_db`). Set `voice` before the patch fields: changing it resets the patch.

## Shape a patch

For `poly`, `round` and `velvet`, the optional `layer.synth` object stores the patch. Omit the whole object for voice defaults. With `edit`, use the **bare field name** as `param`, not `synth.lfo_hz`. `tone` is the baseline timbre. The LFOs repeat in seconds; CC1 is an independent lane of points in beats. Changing an LFO does not rewrite that lane.

| Synth parameter | Accepted values | Controls |
| --- | --- | --- |
| `lfo_hz` | 0.01–12 | Cycles per second, independent of BPM |
| `lfo_depth` | 0–1 | Modulation amount |
| `lfo_target` | `"filter"`, `"pitch"`, `"level"`, `"pan"` or `"pulse_width"` (not on `round`) | What moves |
| `lfo_wave` | `"sine"`, `"triangle"`, `"square"`, `"sample_hold"` or `"smooth_random"` | Shape of the cycle; the last two take a new random level each cycle, jumping or gliding, the same in every render |
| `lfo2_hz`, `lfo2_depth`, `lfo2_wave`, `lfo2_target` | As the first LFO; defaults 1, 0 (off), `"sine"`, `"filter"` | A second LFO. On one target the two add up; `lfo_hz` and `lfo_depth` lanes move only the first |
| `osc_wave` | `"default"`, `"saw"`, `"pulse"`, `"triangle"` or `"sine"` | Waveform of the main oscillators, still filtered and driven. `round` keeps its sine sub, `velvet` its lower octave |
| `pulse_width` | 0.05–0.95 or `"auto"` (`poly` and `velvet` only) | Width of the pulse: 0.5 hollow, towards either end thin. Exactly steady only at `drift` 0; no effect with `osc_wave` saw, triangle or sine |
| `cutoff_hz` | 35–16000 or `"auto"` | Fixed filter cutoff in Hz. `tone`, CC1, velocity and the key stop moving it; LFOs and envelopes still do |
| `resonance` | 0–1 or `"auto"` | Peak at the cutoff, about 12 dB at 1 |
| `filter_mode` | `"low"`, `"band"` or `"high"` | What the filter keeps: below, around or above the cutoff |
| `detune_cents` | 0–30 | Pitch spread in cents |
| `drive` | 0–1 | Saturation |
| `attack_ms` | 1–2500 | Rise time in milliseconds |
| `release_ms` | 10–3000 | Fade time after note-off in milliseconds |
| `thickness` | 0–1 | Detuned oscillator pairs and lower octave contribution (`velvet` only) |
| `pwm` | 0–1 | Pulse-width modulation amount (`velvet` only) |

`"auto"` removes a set `cutoff_hz`, `resonance` or `pulse_width` and gives the voice back its own. A lane or gesture on the same control wins over the set value.

At depth 1 an LFO moves the filter by about ±1.65 octaves, the pitch by ±45 cents, the pan to both sides of where it is and the pulse width by ±0.45. On `level` it only makes the note quieter, down to silence at depth 1. Level and pan act on the notes before the effects and leave a `continuous` noise bed alone.

`band` and `high` are not corrected for loudness. On a test chord with the cutoff at 1200 Hz both were about 6 dB quieter than `low`, and on a low `round` note 12 dB. Raise `gain_db` to match. Very narrow pulses alias on high keys, more than a saw does.

### Movement inside each note

These `performance` options work on `poly`, `round` and `velvet`. The `performance` op replaces the whole object, so send every option you want to keep.

| Performance option | Range (default) | What it does |
| --- | --- | --- |
| `mod_attack_ms`, `mod_decay_ms`, `mod_sustain`, `mod_release_ms` | 1–2500 (10), 1–5000 (300), 0–1 (0), 10–3000 (200) | Times and held level of a modulation envelope in each note. It never lengthens the note, and a legato join does not restart it |
| `mod_pitch_semitones` | −12–12 (0) | How far that envelope moves the pitch |
| `mod_cutoff_octaves` | −5–5 (0) | The cutoff, set or the voice's own; adds to `filter_octaves` |
| `mod_resonance` | −1–1 (0) | The resonance, held within 0–1 |
| `mod_fm_index` | −2–2 (0) | The FM index |
| `mod_level_db` | −24–24 (0) | The level of the note, before the effects |
| `vel_cutoff_octaves` | −5–5 (0) | How far full velocity moves the cutoff |
| `vel_fm_index` | −2–2 (0) | How far full velocity moves the FM index |
| `vel_mod_amount` | 0–1 (0) | How much velocity scales the five `mod_` amounts above; not `filter_octaves` or the `vel_` options |
| `cutoff_tracking` | 0–2 (0) | How far a set or laned cutoff follows the key: 1 is an octave per octave, counted from key 60. The voice's own cutoff follows the key already |
| `fm_index` | 0–2 (0) | A fixed FM index; an `fm_index` lane or gesture wins over it |
| `mod_filter` | 0–1 (0) | Share of the operator (`fm_index`, `am_depth`, `ring_mix`) that goes through the voice's filter and saturation instead of around them; nothing without an operator |
| `noise_level` | 0–1 (0) | White noise in each note, before the filter; 1 is about as loud as the oscillators |
| `noise_attack_ms`, `noise_decay_ms` | 1–2500 (10), 1–5000 (300) | How the noise rises and dies away; it never outlasts the note |

**A bell:** `mod_fm_index` 2 with `mod_attack_ms` 1, `mod_decay_ms` 300 and `mod_sustain` 0 strikes bright and settles to a pure sine. While `mod_fm_index` or `vel_fm_index` is in use, the operator replaces the voice by the base index plus the positive amounts, at most fully, for soft notes as much as for loud ones; the index then sets only the brightness. High keys with a high `mod_ratio` lose their upper overtones.

**Noise beside an operator:** where the operator replaces only part of the voice and `drive` is up, switching `noise_level` on also makes the voice a little louder, by up to about 3 dB at full drive. `gear_mix` replaces the noise as it replaces the voice.

```jsonl
{"op":"set","layer":"chord","values":{"cutoff_hz":900,"resonance":0.6,"lfo2_target":"pan","lfo2_hz":0.3,"lfo2_depth":0.5}}
{"op":"set","layer":"chord","param":"cutoff_hz","value":"auto"}
{"op":"performance","layer":"chord","performance":{"mod_fm_index":2,"mod_attack_ms":1,"mod_decay_ms":300,"decay_ms":1500,"sustain":0}}
{"op":"performance","layer":"chord","performance":{"noise_level":0.3,"noise_attack_ms":1,"noise_decay_ms":40}}
```

See `phyzome guide filter` and `phyzome guide modulation`.

**Slow the filter movement:** on a new one-layer `velvet` score holding a G major chord, set the LFO rate to 0.05 Hz: a cycle lasts 20 seconds. This is one undo step.

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$work/before.json" '{"title":"Slow sweep","bpm":108,"bars":4,"layers":[{"id":"chords","voice":"velvet"}]}' > /dev/null
apply_edit "$work/before.json" '[{"op":"insert","layer":"chords","note":{"beat":0,"len":16,"key":55,"vel":72}},
  {"op":"insert","layer":"chords","note":{"beat":0,"len":16,"key":59,"vel":66}},
  {"op":"insert","layer":"chords","note":{"beat":0,"len":16,"key":62,"vel":66}},
  {"op":"insert","layer":"chords","note":{"beat":0,"len":16,"key":67,"vel":62}}]' > /dev/null
"$p" inspect "$work/before.json"
cp "$work/before.json" "$work/take.json"
apply_edit "$work/take.json" '{"op":"set","layer":"chords","param":"lfo_hz","value":0.05}'
"$p" inspect "$work/take.json"
"$p" undo "$work/take.json"
cmp "$work/before.json" "$work/take.json"
```

The JSON and the MIDI differ only at `chords.synth.lfo_hz`: the MIDI bytes change because PHYZOME stores the patch as metadata, **not** as CC1 events. Notes and CC1 stay identical. In a score with more layers, only that layer's stem and `mix.wav` would differ among the rendered WAVs.

## Compare drum sounds

The eight-bar score below uses `thump` on `kick`, `rim` on `snare`, and `tick` on `hat`. The new voices store settings under `layer.drum`. Omit the entire object for voice defaults or provide the first six fields below; the sweep is optional. Use flat `set` parameters, e.g. `noise`, not `drum.noise`. The original `kick`, `snare` and `hat` voices do not have these fields. Set `voice` before editing the new patch.

| Drum parameter | Range | What to listen for |
| --- | --- | --- |
| `noise` | 0–1 | Hiss around the pitched hit; zero bypasses the noise generator |
| `strike` | 0–1 | Upper modes of the initial attack |
| `damping` | 0–1 | Higher values shorten the ring and darken the upper partials and noise |
| `decay_ms` | 20–600 | Dry envelope limit in milliseconds; the note gate may shorten it, and effects can outlast it |
| `tune_semitones` | −12–12 | Tuning relative to the note, in semitones |
| `body` | 0–1 | Weight of the lower modes beneath the attack |
| `sweep_semitones` | −24–24 (default 0) | Where the tone of each strike starts, relative to its pitch, before it settles: 12 is a harder knock, a negative value rises. The noise does not move |
| `sweep_ms` | 1–500 (default 60) | How fast the sweep settles; about a third is left after this time |

The sweep works on the stock tones and on custom `resonators`, and has no lane. Tones pushed very high fade out instead of aliasing: stock tones from 15 to 19 kHz, moved custom modes from 18 to 19.5 kHz.

This keeps the score's notes, CC1, gains and backing fixed and makes `hat` and `snare` darker and less hissy: snare `noise` from its default 0.16 to 0.07 and `tone` from 0.41 to 0.31; the hat's `noise` from 0.04 to 0 and its `tone` from 0.36 to 0.26.

```bash
set -eu
p=phyzome
work=$(mktemp -d)
echo "$work"
take="$work/take.json"
apply_edit() {
  local plan rev
  plan=$("$p" diff "$1" "$2") || return 1
  printf '%s\n' "$plan" >&2
  rev=$(python3 -I -c 'import json,sys; r=json.load(sys.stdin); assert r["changed"]; print(r["revision"])' <<<"$plan") || return 1
  "$p" edit "$1" "$2" --if-match "$rev"
}
"$p" new "$take" '{"title":"Eight bars","bpm":96,"bars":8,"layers":[{"id":"pad","voice":"pad"},{"id":"bass","voice":"round"},{"id":"lead","voice":"pluck"},{"id":"kick","voice":"thump"},{"id":"snare","voice":"rim"},{"id":"hat","voice":"tick"}]}' > /dev/null
apply_edit "$take" '[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":32,"step":1,"chord":[57,60,64,67],"order":"up","vel":60}},
  {"op":"pattern","pattern":{"layer":"bass","start":0,"end":32,"step":2,"key":45,"vel":90}},
  {"op":"pattern","pattern":{"layer":"lead","start":8,"end":32,"step":0.5,"chord":[69,72,76],"order":"up","rhythm":"X.xx.x.x","vel":76}},
  {"op":"pattern","pattern":{"layer":"kick","start":0,"end":32,"step":1,"key":36,"rhythm":"X.xx","vel":96,"accent":112}},
  {"op":"pattern","pattern":{"layer":"snare","start":1,"end":32,"step":2,"key":38,"vel":90}},
  {"op":"pattern","pattern":{"layer":"hat","start":0,"end":32,"step":0.5,"key":44,"rhythm":".x","vel":60}}]' > /dev/null
"$p" render "$work/take.json" "$work/before"
apply_edit "$work/take.json" '[{"op":"set","layer":"snare","param":"noise","value":0.07},
  {"op":"set","layer":"snare","param":"tone","value":0.31},
  {"op":"set","layer":"hat","param":"noise","value":0},
  {"op":"set","layer":"hat","param":"tone","value":0.26}]'
"$p" render "$work/take.json" "$work/after"
for f in "$work"/before/stems/*.wav; do
  cmp -s "$f" "$work/after/stems/${f##*/}" || echo "changed: ${f##*/}"
done
```

The drums play all through and the lead joins in bar 3. Only `hat.wav` and `snare.wav` should be listed. If an unexpected stem changes, check for a shared output trim (`common_trim_db`) before attributing the difference to the patch. To hear the original voices on the same notes instead, set `voice` on `kick`, `snare` and `hat` to `kick`, `snare` and `hat` in one edit.

Compare the **same passage** in the mixes at a similar listening level first; don't normalize each stem separately. Check hat and snare stems against the backing: does the initial hit cover a synth attack, or does the tail fill a rest? Measure the same high-frequency band over identical attack and tail windows in both versions, noting the time, band, level and whether another note overlaps. A lower reading alone doesn't tell you which fits. If the problem is crowding rather than timbre, try a separate copy and `remove` a specific inspected hit by index; don't change the rhythm during a kit test.

## Placement and width

Three independent layer fields use the same flat `set` syntax. `pan` (−1 left, 0 center, +1 right) balances the channels. `width` (0–1.6, default 1) scales the difference between the channels; zero collapses them before pan. It cannot widen an identical left/right signal. `bass_mono_hz` (default 0 off, otherwise 40–300 Hz) reduces low-frequency differences gradually, not at a hard cutoff. The CLI omits both fields at their defaults. A wide pad might use width 1.4 with a cutoff near 120 Hz.

The renderer combines dry sound, Space and any independent returns before the optional passes, EQ, compression, `color`, `crush`, `fold` and `hard_clip`, in that order. It preserves the mid signal, reduces low frequencies in the side signal and scales the remaining side by `width`. DC filtering, pan, gain and the end fade follow. A panned layer can still lean to one side at low frequencies. Compare the same passage in the mix and the changed stem at matched playback levels. Check bass side energy, left/right balance, correlation, mono fold and peaks before accepting a move. Don't widen or center everything automatically.

### Echo, pass and grit lanes

These lane controls work on every voice, audio layers included, and are off at 0 unless the table says otherwise. Give one a single point for a fixed value.

| Lane | Range | What it does |
| --- | --- | --- |
| `delay_sync_beats` | 0–4 beats | Above 0, the time of the `delay_send` echo in beats, in place of `delay_ms`. It follows the base `bpm`, not the tempo map, and is held within 10–1500 ms. Use `hold` points to switch it on or off |
| `ping_pong` | 0–1 | At 1 the echoes alternate left and right. A source on one side echoes about 3 dB quieter |
| `low_pass_hz` | 20–20000 Hz | Keeps what is below, 12 dB per octave. Off at 20000 |
| `high_pass_hz` | 20–20000 Hz | Keeps what is above, 12 dB per octave. Off at 20 |
| `pass_resonance` | 0–1 | A peak at both cutoffs, about 21 dB at 1. Needs one of the two |
| `crush` | 0–1 | Fewer bits and a lower sample rate: at 1 about 4 bits and a sixteenth of the rate |
| `fold` | 0–1 | Peaks past full scale turn back and add overtones. Adds level: 0.3 added about 5 dB on a test chord |
| `hard_clip` | 0–1 | Up to 24 dB of drive into a flat ceiling at full scale. Adds level: 0.3 added about 8 dB on the same chord |

`crush`, `fold` and `hard_clip` alias by design. Compare them at matched loudness: lower `gain` first.

```jsonl
{"op":"lane","layer":"chord","lane":{"param":"delay_send","points":[{"beat":0,"value":0.4}]}}
{"op":"lane","layer":"chord","lane":{"param":"delay_sync_beats","points":[{"beat":0,"value":0.75}]}}
{"op":"lane","layer":"chord","lane":{"param":"ping_pong","points":[{"beat":0,"value":1}]}}
{"op":"lane","layer":"hat","lane":{"param":"crush","points":[{"beat":0,"value":0.3}]}}
```

### Frame-aligned comparison

`phyzome audition song.json pair '{"compare":["a","@current"],"aligned":true,"match":false}'` writes two equal-length WAVs in a new directory. See [range audition](docs/audition.md) for identity, padding and matching semantics.

## Discover controls

Read `phyzome params` → `controls` without opening a score. Key rows by **(op, id)**,
not by id alone: `set` accepts `tone` on every layer, but a `lane` can move it
only on `poly`, `round` and `velvet`. Drum `set` and synth `performance` have
different `decay_ms` ranges. `voices` lists where a control can be adjusted,
not a guarantee that it will be audible in the current patch.

- Use inclusive `min`/`max` in `unit`, exact JSON `choices`, or a `reference`
  resolved against the score. `off` is an additional legal value. `scale`
  (`linear`, `log`, `choice`, `reference`) describes display, not interpolation.
  Keep off values outside a logarithmic slider. `required` means no default.
- `default` is a constant, a map keyed by voice for new layers and patches,
  or a source. `layer.voice` means keep the required current voice. A missing
  lane falls back to its named layer, synth or drum field, or a constant; a
  field at `auto` leaves it to the voice. Empty clip curves use the named clip scalar.
  Clip `gain`, `speed`, `pitch`, `stretch`, `fade_in`, `fade_out` and boolean
  `reverse` go on the added clip or in a clip `change` with `action:"set"`,
  not a layer `set`. Each fade is at most the clip's playback duration in seconds.
- For `set` and `lane`, use `id` as `param`. Gesture `position` is required
  on each point; its links use lane ids, voices and ranges. `automation`
  replaces CC1 directly. Clip curves use `id` as the field and `at` in
  fractions of output duration, not beats. `performance` replaces the whole
  object (`replaces`); omitted keys reset. Nonzero glide requires
  `legato:true` (`requires_nonzero`).
- `required_in_patch` names voices where an explicit synth patch must
  include that field, not extra fields to send with a single `set`.
  `max_writers_per_layer` counts lanes and gesture links together for
  that target. When changing voice, `requires_compatible` lists retained
  layer fields that must still validate; remove incompatible writers first.
- `duck.layer` is a required reference in `settings.layer` to a different
  existing layer, sampled before ducking. Duck settings replace the existing
  duck as one object; the outer `layer` is the target. Tempo rows
  have `scope:"score"` and `voices:[]`: the `tempo` op replaces the base
  `bpm` and entire `tempo_map`, not a layer. Beat positions strictly increase,
  a point at zero must match base `bpm`, and a `ramp` needs a successor. A tempo map
  must keep total score duration within 360 seconds.
- Check `phyzome schema edit OP` for request shapes and additional constraints.
  Wrong types, unknown targets, unsupported settings, duplicate writers and
  out-of-range values fail without committing the batch. `undo FILE` reverses
  a committed batch. Discovery itself creates no history.

Concrete one-line edits (pass the same JSON argument to `diff` and guarded `edit`; use an
existing distinct source layer for duck, and choose tempo values consistent
with the score's length):

```jsonl
{"op":"duck","layer":"pad","settings":{"layer":"kick","drop_db":9,"attack_ms":8,"release_ms":250}}
{"op":"tempo","bpm":96,"tempo_map":[{"beat":0,"bpm":96,"curve":"ramp"},{"beat":8,"bpm":120}]}
```

For a synthetic duck exercise, create `pad` and `kick` layers, put notes on
`kick`, then preflight and apply the duck edit above to `pad`. The tempo edit uses a ramp
from the new base tempo at beat zero to 120 BPM at beat eight.

## Interface

| Arguments after `phyzome` | Result |
| --- | --- |
| `help`, `--help`, `-h` | JSON: `help` (one line: what PHYZOME is, and to run `phyzome skill`), `usage` (every form) and `commands`. A bare `phyzome`, an unknown command or wrong arguments exit 1 with the same `help` and `usage` in the error object. |
| `--version` | CLI version as JSON; project format remains version 1. |
| `skill` | Print the agent skill (Markdown with front matter): how to work with PHYZOME, by task. |
| `skill targets` | Where `skill install` would write for each known agent (Claude Code, Codex, OpenCode) and what is there now. |
| `skill install AGENT\|--dir DIR [--create-home] [--force] [--dry-run]` | Write the skill into an agent's skill folder (`claude`, `codex`, `opencode`, or `detected`: every agent whose own directory exists). Replaces only a file carrying PHYZOME's marker line; `--force` replaces another and reports what it was. See [the agent skill](docs/install.md#the-agent-skill). |
| `skill uninstall AGENT\|--dir DIR [--dry-run]` | Remove a skill file PHYZOME wrote (`all` for every agent). |
| `guide [TOPIC]` | List the guidance topics, or print one as Markdown. |
| `licences` | Print PHYZOME's licences (MIT or Apache-2.0, at your option) and the licences and notices of the Rust packages built into the binary, as Markdown. `licenses` is the same command. |
| `params` | Native targets, voices, units, ranges, defaults, scales, scopes, curves and static settings. `phyzome guide voices`, `guide synths`, `guide motion`. |
| `params --voice VOICE` | `params`, filtered to one voice: `controls`, `params` and `patch_defaults` keep only that voice's rows (an empty `patch_defaults` entry if it has no patch). An unknown voice is refused with the list of voices. |
| `musician` | What the editing and checking commands do, with an example request for each: memory (sections, motifs, locks), patterns, recipes, `diagnose`, `suggest`, `preview`, audition, timing and delivery. |
| `schema [NAME]` | JSON Schema (2020-12) for the project format and every command's JSON input, with the limits, the rules beyond the schema and worked examples; `NAME` is one of the `names` it lists. See [start from nothing](docs/new.md). |
| `schema edit` | A short index of the edit ops: each one's name, required and optional fields and what it does, `usage`, and a few worked `examples`. |
| `schema edit full` | The whole `edit` document, in the form `schema NAME` prints. |
| `schema edit OP` | `schema edit full`, restricted to one op: its one branch of `edit_op`, only the definitions it reaches, and (when any exist) that op's own occurrences in the worked `edit` examples, each as a single op object. No `notes` or `keywords`. An unknown op is refused with the list of op names. |
| `recipes [JSON]` | List the recipes, or with `{"id",…}` print one recipe's edit ops for a layer and a span (review them with `diff`, apply with `edit --if-match`). `phyzome guide recipes`. |
| `diagnose FILE [MIX.wav]` | Read the score in four-second windows (starts, held notes, gaps, harmony), and with the print's `mix.wav` or a stem also its levels, five frequency bands, stereo and loudness; `review` flags what may need a look. `phyzome guide diagnose`, `guide measure`. |
| `suggest FILE JSON` | Compare the notes a layer holds at two beat positions and propose a voicing for the second that keeps common tones, or `no_change`. `phyzome guide harmony`. |
| `preview FILE OUT.wav JSON` | Write a **new** WAV of a short window (0.1–16 s, 1–8 loops) of one `poly`, `round` or `velvet` layer over the cached backing, with scripted tone and gain changes that never touch the score. `phyzome schema preview`. |
| `new FILE JSON` | Write a **new**, empty project from `{"title","bpm","beats" (or "bars"),"layers":[{"id","voice"}…]}`; returns the resolved length and the `revision` for `--if-match`. |
| `audio probe SOURCE.wav` | Measure WAV format, duration, levels, silence, windows and onset times. |
| `audio pitch SOURCE.wav` | Estimate the pitch of one sung line in 10 ms `observations` (`hz`, `midi`, `key`, `cents`, `confidence`) and summarize steady `notes`, on the source's own clock. Reads no project and writes nothing; see `guide pitch`. |
| `audio slices SOURCE.wav` | Find transients, probable vocal regions, notes, low-click cuts with suggested fades and loops in the 48 kHz clip clock. Read-only; see `guide slices`. |
| `audio snap SOURCE.wav JSON` | Propose a key and scale correction for the same kind of line: `{"root","scale"}`, optionally `retune_ms`, `strength`, `vibrato`, `max_cents` and `hysteresis_cents`. Returns the observations with each `target_key` and `correction_cents`, one integer per 480 converted frames, to check and then set on the clip. Writes nothing; see `guide pitch`, `schema snap` and [pitch correction](docs/snap.md). |
| `audio import PROJECT.json SOURCE.wav` | Stage immutable WAV and 48 kHz conversion in PROJECT.audio. `phyzome guide audio` explains placement, clip edits and ducking. |
| `guide stretch`, `guide metal` | Independent clip pitch and length, curves over output time and measured experiments with printed stems. |
| `inspect FILE` | Validate and print the complete project object, without a wrapper. |
| `inspect FILE --revision` | Return `{project,revision}` from one read. |
| `summary FILE` | Compact read-only summary v1: revision, title, bpm, beats, ordered layer IDs, active take name or null, sample rate and print duration in frames and seconds. See `schema` → `outputs.summary` and [take identity](docs/takes.md#identity). |
| `watch FILE [--since CURSOR]` | [Poll committed project changes](docs/watch.md) once. Start without a cursor; reconnect with the last processed cursor. See `schema` → `outputs.watch`. A poll takes the writer lock on the project's folder ([saving and recovery](#saving-and-recovery)). |
| `transport FILE prepare OUT.wav` · `transport FILE ACTION RENDER_ID TOKEN TICK_US [FRAME]` | [Cached render position](docs/transport.md): play, pause, position or seek against a client clock. No audio device. `prepare` also starts change tracking, as `watch` does. See `schema` → `outputs.transport`. Every call takes the writer lock on the project's folder ([saving and recovery](#saving-and-recovery)). |
| `levels FILE` | Read-only v1 isolated layer peaks and base gain, in amplitude and dB. See `schema` → `outputs.levels` and `guide mixing`. |
| `diff FILE JSON` | Preview the same operations as `edit` without saving; returns `{revision,changed,changes}`. |
| `diff FILE JSON --revision` | The same ops, checked the same way, but on success prints only the 64-character `revision` and a newline, not JSON: the same value `diff FILE JSON` returns for the same file, for `edit --if-match`. |
| `edit FILE JSON [--if-match HASH]` | Apply one operation or an array of 1–256 in order; save once if changed. |
| `undo FILE [--if-match HASH]` | Restore the preceding saved project bytes. Does not rerender. |
| `redo FILE [--if-match HASH]` | Re-apply the state the last `undo` left. Any changing edit, restore or mix clears it; refused as stale if the project changed in between. See [takes, redo and A/B](docs/takes.md). |
| `take FILE save NAME [--if-match HASH]` | Keep the project's exact bytes as an immutable take `NAME` (`[a-z][a-z0-9_]{0,31}`). Leaves the project and journal alone. |
| `take FILE list` | Each take's revision, size, tempo, length, layers, locks, which layers differ from the project, and any damaged file in the takes directory. |
| `take FILE restore NAME [--if-match HASH]` | Make the project the take's exact bytes: one guarded, reversible edit, checked against locks. |
| `take FILE mix JSON [--if-match HASH]` | `{"base":"a","layers":{"pad":"b"}}`: whole layers from other takes (or `@current`) of the same tempo, length and seed; memory from the base. One guarded, reversible edit, checked against locks. |
| `render FILE DIR` | Publish `mix.wav`, `stems/<id>.wav`, `song.mid` and a hidden integrity manifest. The response names every file with each stem's sample peak (`stems[].peak_dbfs`) and gives `frames`, `seconds`, `common_trim_db` (with `loudest_before_trim`: the stems that forced a trim), `tail_risk` and which layers were `synthesized`, `reused` or `silent`. Unchanged layers come from the [stem cache](docs/cache.md). |
| `audition FILE OUT.wav JSON` | Write a **new** WAV of beats `[start,end)` of the print (default: all of it, tail included), optionally with `solo` or `mute` layer lists. Byte-identical to those frames of `render`'s `mix.wav`, or the sum of those stems. See [range audition](docs/audition.md). With `"compare":["a","b"]`: A, a gap, then B over the same beats, loudness-matched by turning the louder one down (`"match":false` for print-exact halves). |
| `fit JSON` | Propose tempos and bar grids that put markers given in seconds on grid lines, or name the ones that miss. Reads no project. See [timing and delivery](docs/delivery.md). |
| `fit FILE JSON` | Check a score against the same request: length, each marker (on the grid or on a note start) and the loudness of the file `deliver` would write. A failed check exits 0 with `"pass":false`. |
| `cues FILE [JSON]` | Sections, bars, beats and every note start in beats, seconds and 48 kHz frames, on the score's tempo map if it has one (then also listed as `tempo_map`). A request must give `beats_per_bar` (1–16), as in `{"beats_per_bar":3}`. Add `"export":{}`, optionally with `seek_frame` and a signed `offset_frames`, for version-1 `note` and `clip` events in frames with the project `revision` ([export events](docs/delivery.md#export-events-for-a-playback-client)). With a [video reference](docs/delivery.md#video-reference), also `video` and `video_ms` on each position (null where negative). |
| `deliver FILE OUT.wav JSON` | Write exactly `round(seconds × 48000)` frames. Exact positive linear `gain`, or unity unless `target_lufs` is requested. `"loudest":true` takes the largest constant gain both ceilings allow, without a target or instead of refusing one that does not fit. Enforces −1 dBTP by default, including at unity; linked limiter is opt-in. Re-delivers its verified unchanged output; foreign or legacy files require `"overwrite":true` on `deliver` only. Use a regular single-link file in a trusted directory without concurrent changes. |
| `cache status` | Stem cache location, mode, entries, bytes in use, cap and engine identity. |
| `cache clear` | Delete every stem cache entry. |
| `midi FILE MIDI` | Write MIDI to a **new** file without rendering audio. |
| `import MIDI FILE` | Decode into a **new** project. |

`render`, `preview`, `audition`, `fit FILE JSON` and `deliver` reuse each unchanged layer's audio from the [stem cache](docs/cache.md); the bytes are the same as an uncached print. `PHYZOME_CACHE=off` disables it, `PHYZOME_CACHE=verify` re-synthesizes every cached layer and fails on any difference, `PHYZOME_CACHE_DIR` and `PHYZOME_CACHE_MAX_BYTES` (default 1 GB) set its location and cap (an existing directory is only used if it is yours, not group- or world-writable, and empty or already a PHYZOME cache), and `PHYZOME_CACHE_LOG=1` adds one JSON line to stderr listing each layer as `hit`, `miss`, `rejected` or `silent`.

Any JSON argument may instead be `-`, to read it from standard input, or `@PATH`, to read it from a file (a JSON value never starts with `@` and a lone `-` is never valid JSON, so this is purely additive). `@PATH` must name a regular file with exactly one hard link, not a symbolic link, a directory, a device or a FIFO. Text up to 131,073 bytes is passed on: one byte more than the 128 KiB that `edit` and `diff` accept, so their own message for an over-long input is unchanged. Anything longer is refused before it reaches the command, naming the source and the bound. A live preview (`preview FILE OUT.wav JSON` with `"live":true`) reads its own edits from standard input, so its request cannot also come from `-`; pass it as an argument or `@PATH` instead.

Success exits 0 with one JSON object on stdout carrying `ok`, `command` and `version` (except `inspect FILE`, which prints exactly the project; `skill`, `guide TOPIC` and `licences`, which print Markdown text; and `diff FILE JSON --revision`, which prints only the bare revision). Errors exit 1 with `{"ok":false,"version":"…","error":"…"}` on stderr; [the contract](docs/contract.md) lists what holds: the promises made from 0.5.1 continue through every 0.6.x and 0.7.x, and 0.6.0 removed, renamed and retyped nothing; the error names the field, where it is (`layers[2] (bass)`, `notes[4]`, `op 3 (insert)`) and what is allowed, as in `layers[2] (bass): synth.drive must be in 0..=1, got 1.4` ([error format](docs/new.md#errors)). Check exit status before reading results. Use UTF-8 arguments and an existing writable parent directory. No shell expansion occurs inside JSON. In programs, pass the serialized JSON as **one argument**, not interpolated shell code.

The [preflight](#phyzome-command-reference) compares normalized scores, not audio. The `--if-match` guard checks the exact file's BLAKE3 digest under the writer lock. A stale request changes nothing. Restoring the same bytes also restores their digest.

`edit`, `undo`, `redo`, `take restore` and `take mix` return `ok`, `command`, `changed` and the resulting `revision`. **Never undo `changed:false`**: no history entry was added and undo could remove an earlier edit. For a changed batch, one `undo` guarded by the receipt revision restores the previous file. A score change alone does not prove an audible change.

If writing stdout fails after success (for example, a full disk), the CLI exits 1 and includes `"completed":true` in its stderr report. If the reader closed the pipe (`phyzome schema | head`), it exits 0 and writes nothing. **Either way the operation already completed.** Do not replay it. Inspect the saved project or export; if the response was lost entirely, check the files before taking any further action.

### Edit vocabulary

Use `inspect` to get exact layer IDs and zero-based note indexes. Each line below is one possible JSON argument, not a sequence to run blindly.

```jsonl
{"op":"set","layer":"bass","param":"gain","value":0.6}
{"op":"set","layer":"hat","param":"mute","value":true}
{"op":"set","layer":"lead","param":"voice","value":"pad"}
{"op":"insert","layer":"lead","note":{"beat":94,"len":0.5,"key":76,"vel":72}}
{"op":"modify","layer":"lead","index":0,"note":{"beat":8.5,"len":0.5,"key":75,"vel":86}}
{"op":"remove","layer":"lead","index":1}
{"op":"notes","layer":"lead","rows":[[90,0.5,72,72],[91,0.5,[76,79],72]]}
{"op":"automation","layer":"lead","points":[{"beat":0,"value":0.2},{"beat":94,"value":0.8}]}
{"op":"velocity","layer":"hat","start":32,"end":48,"delta":-8}
{"op":"velocity","layer":"hat","start":48,"end":64,"delta":-20,"delta_to":10}
{"op":"groove","layer":"hat","start":0,"end":64,"swing":0.62,"late_ms":8,"spread_ms":4,"seed":3}
{"op":"lane","layer":"chord","lane":{"param":"eq_db","points":[{"beat":0,"value":-2}]}}
{"op":"remove_lane","layer":"chord","param":"eq_db"}
{"op":"effects","layer":"chord","off":["room"]}
{"op":"remove_gesture","layer":"chord","id":"swell"}
{"op":"performance","layer":"chord","performance":{"stable":true,"drift":0.4}}
{"op":"clear_performance","layer":"chord"}
{"op":"tempo","bpm":126}
{"op":"video","path":"media/Scene 01.mov","offset_ms":-500}
{"op":"clear_video"}
{"op":"length","beats":96}
{"op":"add_layer","id":"strings","voice":"velvet","gain":0.3}
{"op":"remove_layer","layer":"strings"}
```

`levels FILE` reports each layer in score order, with its stored `gain`, `gain_db`, mute flag and cached `outline`. Each window starts at `start_frame` (`start_seconds`) and covers `frames` (`seconds`): one second except for a possible shorter last window, including the print tail. `peak` is the largest absolute sample across both channels after layer processing, automation and mute, **before** sidechain ducking, common trim or PCM rounding. This is not loudness or a final stem reading. `peak_dbfs` can exceed zero. Both dB fields use `20 log10(amplitude)` and `"silence"` for zero. A gain lane can override base gain.

For `set`, supply exactly one of `value` (absolute) or numeric `by` (relative, **only `gain_db` and `tone`**). Each step uses the layer's base value after earlier ops. Out-of-range results are refused, not clamped. Preview with `diff`, check `changes` and apply with `edit --if-match` using the preview revision.

`{"op":"set","layer":"bass","param":"gain_db","by":3}` adds 3 dB: `gain × 10^(by/20)` takes 0.42 to about 0.593266 and leaves silence silent. In contrast, `value: 3` sets an absolute +3 dB. The maximum is about +6.02 dB (linear gain 2). For a small brightness increase, `{"op":"set","layer":"bass","param":"tone","by":0.05}` takes tone from 0.40 to 0.45. Audition the same passage; that's a starting point, not a universal audible step.

To reach an exact endpoint, prefer `value`. Bounds apply to the parsed floating-point numbers before rounding the sum: for example, tone 0.8 plus 0.2 is just over 1 in binary and is refused. Use `{"op":"set","layer":"bass","param":"tone","value":1}` instead.

`add_layer` appends an empty layer set up as `new` sets up a starting layer (only `id` and `voice` are required; see the [starting levels](docs/new.md#starting-levels-per-voice)). `remove_layer` refuses the only layer. `length` changes the score's length in beats; everything in the score must still fit. All three are refused under any lock. `schema edit` lists every op and `schema edit OP` describes one.

- `set` controls linear `gain` 0–2, `pan` −1 (left) to 1 (right), [width and bass_mono_hz](#placement-and-width), `tone` and `space` 0–1, boolean `mute`, or `voice`: `kick`, `bass`, `hat`, `snare`, `pad`, `lead`, `pluck`, `poly`, `round`, `velvet`, `thump`, `rim`, `tick`. Patch voices also accept the appropriate [synth](#shape-a-patch) or [drum](#compare-drum-sounds) fields. `values` sets several of these (not `voice`) in one op, as `{"param":value,…}` or `{"param":{"by":delta}}` for `gain_db`/`tone`.
- `set` also takes the sends, inserts and other lane targets with no field of their own (`params` → `set.lane`), such as `room_send` or `eq_db`, and keeps the value as a lane with one point. It replaces such a point, and refuses a control that a longer lane or a gesture moves. `remove_lane` takes it away.
- `set` also accepts `gain_db` (numeric dB up to `20*log10(2)` or `"silence"` for zero). This alias converts to stored `gain`; use `params` → `set.static_only.gain_db` for exact limits. Lanes still use amplitude. `levels FILE` reports both forms and isolated one-second sample peaks before ducking, trim and rounding. See [cache](docs/cache.md).
- `insert` appends; `modify` replaces a whole note. `remove` shifts later indexes down. Indexes refer to the array **after** earlier operations, not sorted playback order. Remove multiple indexes in descending order.
- `notes` appends 1 to 1024 rows in one op, each `[beat,len,key,vel]` (`key` may be an array of distinct keys, a chord): the notes that repeated `insert`s would store. A refusal names the row and slot, as in `rows[0][2]`, and nothing is appended. With `"cut":true`, here and in `pattern`, an earlier note still holding a key ends where the new one starts instead of refusing the op, and a new note ends where a later one on its key begins (on a legato layer just before, so that the key is struck again); two notes that start together are still refused.
- `beat` and `len` are quarter notes from zero in 4/4. MIDI `key` 0–127, `vel` 1–127. A note must fit within the score, last at least half a 480-PPQ tick and have distinct rounded start/end ticks. On one layer, repeated keys cannot overlap on this grid.
- `automation` replaces the entire CC1 lane. Supply increasing beats on distinct ticks, values 0–1. The renderer interpolates linearly and holds the endpoints. `[]` resets to constant 0.5.
- `velocity` adds an integer delta to note **starts** in `[start,end)` beats, not notes already ringing. With `delta_to` the amount goes evenly from `delta` at `start` to it at `end`. Empty selections, invalid windows and results outside 1–127 fail. Preview with `diff`; velocity can change timbre too.
- `groove` moves the notes that start in `[start,end)` (the whole score by default) and stores ordinary notes. `swing` 0.5–0.75 puts the second of two `step`s (0.125–1 beat, default 0.5) at that fraction of the pair; only notes within a tenth of a step of it move. `late_ms` −200–200 and `spread_ms` 0–100 follow the tempo map; the spread comes from `seed` (default the score's), the note's beat and key and the layer. A note that ended where the next began still does, a shorter one keeps its length where there is room, and nothing goes before beat 0 or past the end. Running it again moves the notes again: `undo` first.
- `lane` replaces or adds one target; `gesture` replaces or adds a named normalized curve with explicit `from,to` links, as in [Move a held chord](#move-a-held-chord). Only one writer per target per layer. Remove conflicts **before** adding replacements or switching to an incompatible voice. A lane overrides its static fallback until removed, holding both endpoints outward. Use `params[].scope`: `held` includes releases, `onset` latches on each drum strike, `mix` acts on the layer, `continuous` filters the layer's continuous noise (below). See `phyzome guide motion` and `phyzome params`.
- `performance` replaces the whole object, not just the supplied fields. Omitted values reset to defaults. Nonzero glide requires mono legato. See `phyzome guide motion`. A rate with zero depth, EQ frequency with zero `eq_db`, or compressor threshold with zero `comp_mix` need not change audio.
- `video` sets or replaces the [video reference](docs/delivery.md#video-reference); `clear_video` removes it. `cues` adds the signed offset to elapsed milliseconds. Neither operation opens media or changes audio.
- `tempo` replaces the base BPM and optional [tempo map](docs/delivery.md) without moving notes in the score. For example, `{"op":"tempo","bpm":120,"tempo_map":[{"beat":4,"bpm":90}]}` steps down at beat four. Omit the map to restore constant tempo.

Every intermediate state must validate. For an ordinary, well-formed batch within limits, `diff` and `edit` report one diagnostic per failing operation in `error`, in input order (zero-based). Each operation sees successful predecessors but not changes from failed ones. Fix the whole batch and preview again: an earlier failure can cause later errors. Invalid JSON, unreadable numbers, batch limits and the standalone `harmony` rule can reject the request before individual checks. Any validation failure rejects the batch without saving. A no-op adds no undo step.

Successful `diff` and `edit` may include `warnings` (strings with zero-based op indexes). They describe the final score, not intermediate states. A fixed value such as `tone` under a lane or gesture is saved but overridden. This check excludes `pan` and `lfo_hz`, whose fixed settings can still affect samples. A continuous bed without notes ignores `cutoff_hz` and `resonance`; use noise filters. Custom resonators bypass `body` and `strike`, and `tune_semitones` unless `resonator_key` is set; with noise off they also bypass `damping`, `decay_ms`, `tone` and CC1. A `poly` lane holding `fm_index` at or above 1 masks `tone`, unless `mod_filter` or `noise_level` is in use. `cutoff_tracking` needs a set or laned `cutoff_hz`, `noise_resonance` needs `noise_lowpass_hz`, and `pulse_width` needs an `osc_wave` with a pulse. `delay_sync_beats` warns when its time passes 1.5 seconds or the score has a tempo map. Warnings are advisory, not an exhaustive test for audible changes.

The remaining ops follow the same batch, guard and undo rules. `phyzome schema edit OP` gives one op's fields and limits.

- Audio layers (voice `audio`; place a recording with `audio import`): `clip` adds, moves, trims, splits, repeats, sets or removes one clip (`phyzome guide audio`, `guide stretch`). `chop` cuts a recording into slices and writes them as clips from lines such as `0/4 4/4r 8/4*8^ 12/4t` (`guide chop`). `voice_processing` sets a de-esser threshold (`de_ess_db`) and a true-peak limiter ceiling (`ceiling_dbtp`) on an audio layer; `clear_voice_processing` removes them (`guide audio`). `harmony` adds a new audio layer of diatonic harmony clips made from one forward, unsplit clip, chosen by its clip `index` ([vocal harmony](docs/harmony.md), `guide harmony`).
- `duck` lowers a layer by `drop_db` while another layer, the key, sounds; `clear_duck` removes it (`guide audio`).
- `effects` switches effects of a layer `off` or `on` and keeps their settings, or takes them out with `remove` (`guide switches`).
- `group` sends the `layers` you list through one more layer, whose voice is `group`, so they share its effects and level; `clear_group` takes them out. A print holds the group's stem in place of theirs (`guide groups`).
- `continuous` gives a `poly`, `round` or `velvet` layer a seeded `white`, `pink` or `brown` noise source that sounds without notes, shaped by `noise_lowpass_hz` and `noise_highpass_hz` lanes, with a peak at the low-pass from a `noise_resonance` lane (0–1; nothing without `noise_lowpass_hz`); `clear_continuous` removes it (`params`).
- `resonators` replaces the pitched modes of a `thump`, `rim` or `tick` layer with one to eight modes. Without `resonator_key` they sound the same on every key; with it (a MIDI key, 0–127) the bank sounds as written at that key and follows other keys and `tune_semitones`, with unchanged decay times. The op replaces both; `clear_resonators` restores the stock modes (`guide drums`).
- `section`, `remove_section`, `capture`, `replay`, `remove_motif`, `lock`, `unlock`, `preferences` and `reset_preferences` edit the score's memory: named sections, captured phrases, locks and preferences (`guide memory`).

### Project and MIDI limits

Version `1` JSON has `title` (1–256 UTF-8 bytes, no control characters), `bpm` (30–300), `beats` (at least one tick, up to 360 seconds before the tail), unsigned 64-bit `seed` and `layers` (1–32). Layer fields are `id`, `voice`, `gain`, `pan`, `tone`, `space`, `mute`, `notes`, `automation` and optionally `width`, `bass_mono_hz`, `lanes`, `gestures` and `performance`. Patches use `synth` for `poly`, `round` or `velvet`, or `drum` for `thump`, `rim` or `tick`. IDs match `[a-z][a-z0-9_]{0,31}` and must be unique. Preserve large seeds with a lossless JSON reader. Unknown fields are rejected. Omit unused options, never write `null`. Empty or all-default performance settings normalize to absence: even Rust `Some(Performance::default())` is omitted from JSON and MIDI and reloads as `None`.

Limits: 4 MiB/project, 128 KiB/edit argument (the OS may impose less), 16,384 notes, 8,192 CC1 points and a separate 16,384 native points (1–1,024 per lane or gesture, increasing on distinct 48 kHz frames). Summed note gates must fit 10,800 seconds **both before and after MIDI quantization**. Note endpoints round to the nearest tick, half ticks upward. If rounding would exceed the budget, shorten one or more notes before exporting.

**Export** writes type 1 at 480 PPQ. The conductor track carries tempo, meter and PHYZOME patch metadata (≤4 MiB), including `synth`, `drum`, `performance`, `lanes` and `gestures`. Native curves retain fractional beats **only in this metadata**, not as standard MIDI controllers. Each layer gets a track and channel in array order, including muted layers; layers past the sixteenth use the channels of a second port. A program that drops the port on saving merges them with the first sixteen. Other tools may ignore or strip voices, mix settings, mute and native controls. MIDI is a score, not the audio. Note and CC1 timing rounds to ticks and CC1 to 7 bits. Keep the JSON for full precision and note order.

**Import** accepts metrical type 0/1 SMF, 4/4, constant tempo from beat zero (default 120), notes including velocity-zero releases and CC1. Maximum 6 MiB, 64 tracks, 65,536 events. Events are merged by channel; the latest end-of-track sets length. External channels without patch data become plucks named `ch1`, `ch2` and so on, sixteen to a port, compacted in channel order on re-export. Release velocity and descriptive text are not synthesized. PHYZOME patch data retains IDs, settings, empty layers, title and seed; note and CC events remain authoritative. A project whose notes and CC1 points lie on ticks, with CC1 values in steps of 1/127, round-trips exactly, as in [One take](#one-take-from-score-to-audio-and-back).

The importer rejects tempo changes, other meters, SMPTE timing, type 2 sequences, overlapping same-channel/key notes, unmatched notes, program changes, pitch bend, pressure, unrelated controllers (including sustain), system messages and unsupported metadata. Export a simplified copy from the source application; do not discard the original.

### Saving and recovery

- Work on a copy. Use regular files, not symlinks or hard links. PHYZOME locks the output parent against other PHYZOME writers; retry after a busy writer finishes. `render` takes that lock only to publish, after synthesis, and waits up to sixty seconds for it before giving the same error, so renders into one folder run side by side. Two renders to the same `DIR` publish one after the other, and the one that finishes last wins, even if it started first with an older score; where the drive cannot replace an export, the one that finishes last is refused instead. Use a trusted local directory, not one being changed concurrently by external tools.
- A `watch` poll and every `transport` call, `prepare` included, take the same exclusive, non-blocking lock as a writer, on the project's folder, not the file. So polls and writers on any project in that folder can refuse each other, and each other's polls: exit 1 with `cannot lock output parent`, and nothing is written. Retry; a `transport` call retries with the same token.
- Saves stage data in the same directory. Replacing a project still uses atomic rename. The hidden `.<filename>.phyzome-undo` keeps up to 16 prior snapshots within 16 MiB (journal format version 1). `.<filename>.phyzome-redo` keeps what `undo` left (16 snapshots and 24 MiB, never trimmed: [takes](docs/takes.md#limits-nothing-is-dropped)) and `.<filename>.phyzome-takes/` holds named takes. Keep all three with the file. An interruption between renames can be reconciled on the next edit/undo. If the log does not match, preserve both files, inspect the current project and continue from a **new filename**; don't overwrite the log. After an I/O or sync failure inspect before retrying.
- On drives without exclusive rename (such as some exFAT or FAT volumes), a **new** file or directory can become visible before it is complete. PHYZOME still claims the name exclusively. Wait for success before reading it or disconnecting the drive. After interruption, preserve and inspect the result, including any new history, watch or take files. Retry with a fresh name rather than overwriting partial output. For atomic publication of new files, work on a filesystem that supports it, such as APFS.
- On macOS, keep `._NAME` available for the drive's metadata when creating `NAME`. If a companion already exists by itself, choose another output name. Don't modify the directory with other programs during publication.
- Render to a new directory. Only a complete previous PHYZOME export matching `.phyzome-export` can be replaced, and only where atomic directory exchange works. Added files (including hidden metadata), altered stems or a missing manifest block replacement. Choose a new output path; don't delete user work to bypass the check. If interrupted, inspect any adjacent `.phyzome-stage-*` alongside the destination before cleanup, once no render into that folder is running.
