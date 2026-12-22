# Groups

Send several layers through one more layer, to compress, drive, filter or turn them down together.

A group is a layer with the voice `group`. It plays no notes; it plays the layers you put in it. The classic use is a drum bus: kick, snare and hats that share one compressor sound like one kit.

Add it with `add_layer`, then name its layers with `group`, as in the drum bus below. `clear_group` with `layers` takes them out again. Do that before you remove the group.

## What it does

- Each layer keeps its own sound, effects, `gain`, `pan`, `mute` and duck. The group adds up the finished layers, then runs its own `tone`, echoes, inserts, `width`, `pan`, `gain`, `mute` and duck, in the order `phyzome guide mixing` gives.
- A new group changes nothing you can hear until you set something on it; adding in another order can move the last bit of a sample. With echoes or lanes of its own it also fades out at the end of the tail, like any instrument.
- Everything you do to a layer works on the group: `set`, `lane`, `gesture`, `duck`, `automation`. A `lock` on a group keeps its own settings; the layers in it need locks of their own.
- A print holds one stem for the group in place of its layers' stems, because a shared compressor cannot be split between them. The stems still add up exactly to the mix.

## A drum bus

```sh
phyzome edit song.json '{"op":"add_layer","id":"drums","voice":"group"}'
phyzome edit song.json '{"op":"group","layers":["kick","hat"],"group":"drums"}'
phyzome edit song.json '{"op":"set","layer":"drums","values":{"comp_mix":0.6,"color":0.3}}'
```

- Glue: `group: comp_mix 0.4–0.7`, `ratio 2–4`. A slower attack (`comp_attack_ms 10–30`) lets the hits through before the compressor closes; a release near `comp_release_ms 60–150` breathes with the beat.
- Dirt: `group: color 0.2–0.5`, then a little `hard_clip` if it should bite. Lower `gain` to compare at the same loudness.
- Take the same effects off the layers first, or they are squeezed twice.
- One room: `room_send` or `space` on the group puts all its layers in the same place, and a layer's own echo runs into it. `dry` keeps the group further back (`phyzome guide space`).
- An amp: `hard_clip` or `fold` on the layers, then `low_pass_hz` on the group, which comes after them, as a speaker would.
- A whole kit that fades, ducks or closes a filter needs one lane on the group, not one on each layer.

## Limits

- A group cannot be inside another group, and it counts as one layer of the score.
- A duck listens to layers, not to a group: to duck a pad under the kit, name the kick, with the snare in `also` (`phyzome guide wobble`).
- `phyzome audition` takes the group in `solo` or `mute`, not a layer inside it. To hear one drum alone, `mute` the others in the score, or take it out with `clear_group`.
- `phyzome levels FILE` still lists every layer, and the group with its own peaks.
