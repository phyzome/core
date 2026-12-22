# Space

Echo, room and chorus: depth for each layer, and when to keep a part dry.

Every layer has its own effects; there is no shared reverb. There are two ways to add space, and they can be combined.

## `space`: one control for echo and room

`space` sends the layer into two cross-fed echoes, three quarters of a beat and one beat after the note, and an eight-line room. The echoes use the base tempo, not the tempo map. The deepest bass is kept out of the send, and on `poly` the same control adds a gentle chorus. At zero the layer is dry; higher values add more of all of it and lengthen the room a little.

Values finished pieces made with PHYZOME used: `pad: space 0.17–0.77`, `velvet: space 0.12–0.55`, `poly: space 0.08–0.59`, `round: space 0`, and in two pieces `thump: space 0`.

## Sends: separate echo, room and chorus

The lane controls `delay_send`, `room_send` and `chorus_send` feed separate effects, each shaped on its own:

- Echo: `delay_ms` sets the time in milliseconds, or `delay_sync_beats` in beats, `delay_feedback` how many repeats, `delay_hz` how dark the repeats get.
- Room: `room_decay` sets roughly how long it rings, in seconds; `room_damping` darkens it.
- Chorus: two gently moving copies on the opposite sides.

A send controls what goes in: closing it lets echoes already sent finish, and opening it does not echo notes that came before. Set one with a one-point lane, or move it with several points:

`{"op":"lane","layer":"pad","lane":{"param":"room_send","points":[{"beat":0,"value":0.4}]}}`

For echoes in time, `delay_sync_beats 0.75` is a dotted eighth; above zero it replaces `delay_ms`. It follows the base `bpm`, not a tempo map, and a time outside `delay_ms 10–1500` is held at that limit. Switch it with `hold` points: a slope would run through every time in between.

`ping_pong 1` makes the repeats alternate left and right, whatever the source; a sound already on one side echoes about three decibels quieter.

Values the same pieces used: `velvet: room_decay 2.45–2.85`, `velvet: room_damping 0.46–0.53`, and in two pieces `pad: room_decay 3.28–3.41`, `pad: room_send 0.64–0.67`.

For a send-only sound, set `space` to zero: otherwise both run in parallel.

## Choosing how much

- In those pieces, pads took the most and the kick and the `round` bass none (above).
- `space` fills the rests between notes with echoes and room. On a test lead line the rests went from silence with no `space` to echo at about forty-six decibels below full scale with `velvet: space 0.5`, while the overall level rose by under one decibel. So lowering it clears a part's gaps, hardly its level.
- Moving `delay_ms` while an echo sounds gives false tones, not a tape bend. For a bend, print the layer, import it and use `speed_curve` (`phyzome guide stretch`).
- A delay time that lands on the beat can collide with the next note; one that falls between notes answers them.
- Echo and room on a layer pass through its `gain`, so turning a part down turns its space down too.
- Wide echoes can make a layer partly cancel in mono: check `check_mono` in `phyzome diagnose FILE MIX.wav`.

## The end of the piece

Echoes and rooms keep ringing after the last note. The print adds a fixed tail and fades its last moment, so a long room or a high `delay_feedback` on the final notes can be cut. `render`'s response flags `tail_risk`. Give the ending empty beats with the `length` op: see `phyzome guide endings`.

Deeper: `phyzome guide mixing`, `phyzome guide motion`; every limit: `phyzome params`.
