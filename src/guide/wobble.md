# Wobbles, ducking and vowels

A bass that moves in time, steps aside for the drums and seems to talk: dubstep, drum and bass, trance and house.

The wobble is for `poly`, `velvet` and `round`. Ducking and vowels work on any layer.

## A wobble in time

`lfo_sync_beats` is the length of one LFO cycle in beats: 1 is a quarter, 0.5 an eighth, 0.25 a sixteenth, 0.3333 an eighth triplet. Above zero it replaces `lfo_hz`, and it follows the tempo through a `tempo_map`. An LFO turns at most thirty times a second.

`lfo_restart` starts the LFO again on every new note, so each note opens the same way; `lfo_start` says where in the cycle. A sine is at the bottom at 0.75, a triangle at 0. It is one LFO for the layer: notes still ringing go with it. Notes joined by `legato` do not restart it.

```sh
phyzome edit song.json '{"op":"set","layer":"bass","values":{"cutoff_hz":500,"resonance":0.5,"lfo_target":"filter","lfo_depth":0.9,"lfo_sync_beats":0.5}}'
phyzome edit song.json '{"op":"performance","layer":"bass","performance":{"lfo_restart":true,"lfo_start":0.75}}'
```

For another speed on another note, use a lane with `hold` points: eighths, then triplets. Zero is off, so hold there too: a slope from zero races.

`{"op":"lane","layer":"bass","lane":{"param":"lfo_sync_beats","points":[{"beat":0,"value":0.5,"curve":"hold"},{"beat":2,"value":0.3333,"curve":"hold"},{"beat":4,"value":0.5}]}}`

Keep the deep bass out of it: a second layer with a plain sine, no LFO, under a wobble with `high_pass_hz 110`.

## Room for the drums

`duck` turns a layer down while another sounds. `also` names more triggers. `length_ms` counts from the start of each of their notes or clips, however long they ring, so a long kick no longer holds the bass down. The dip is smooth and starts a little early, so with a short `attack_ms` it is there when the drum is:

`{"op":"duck","layer":"bass","settings":{"layer":"kick","also":["hat"],"drop_db":12,"attack_ms":5,"release_ms":60,"length_ms":50}}`

On a low, pure bass a fast fall or return can tick: keep to `attack_ms 5` or more, or to `attack_ms 15` without `length_ms`, and the same for the return.

With `length_ms` a quiet hit ducks as much as a loud one. Without it, a trigger must pass −30 dBFS.

For a rhythm of its own, write a trigger nobody hears: a `tick` layer with the hits you want, in a `group` with `mute` on. A trigger that is muted itself does nothing.

## Vowels

`vowel_mix` sends a layer through a mouth, and `vowel_sound` moves it: 0 is "a", 0.25 "e", 0.5 "i", 0.75 "o" and 1 "u". Bright, buzzing sounds speak best: a saw with an open filter. The mouth has no deep bass, so keep that on its own layer.

A lane says a word. From "u" to "a" is "wa":

`[{"op":"set","layer":"bass","param":"vowel_mix","value":1},{"op":"lane","layer":"bass","lane":{"param":"vowel_sound","points":[{"beat":0,"value":1,"curve":"smooth"},{"beat":0.5,"value":0,"curve":"hold"},{"beat":2,"value":0.5}]}}]`

It passes the vowels in between. For a clean jump use `hold`. The LFOs do not reach it.

## Dirt

- FM is not grit on top: from `fm_index 1` its sine replaces the voice's own waves. Stay near `fm_index 0.3` to keep both.
- For clean lows under a dirty middle, use a layer for each, with `low_pass_hz` and `high_pass_hz`, in one group (`phyzome guide groups`).

Deeper: `phyzome guide modulation`, `phyzome guide filter`, `phyzome guide bass`.
