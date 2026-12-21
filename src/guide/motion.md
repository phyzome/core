# Motion

Sound that changes over time: CC1, lanes, gestures, the LFO and how notes connect.

CC1, lanes and gestures interpolate in elapsed time between beat positions. In `phyzome params`, `tempo` rows describe score-wide `tempo_map` points.

## CC1: the `automation` lane

Each layer’s CC1 curve joins values from zero to one with straight lines, holding endpoints outward. Empty means 0.5. `automation` replaces the whole lane; keep points outside your edit.

What CC1 does depends on the voice: on the synths it brightens the filter (and on `poly` and `velvet` it also lifts the level a little); on `pad` it widens and swells; on `lead` it adds brightness and vibrato; on the drums it brightens the hit.

`{"op":"automation","layer":"pad","points":[{"beat":0,"value":0.3},{"beat":16,"value":0.7},{"beat":32,"value":0.4}]}`

## Lanes: one control, in its own units

A `lane` uses a `lane` row's units. One point fixes the value. One writer per control per layer. Lanes override static values, holding endpoints outward. Write returns explicitly.

`{"op":"lane","layer":"pad","lane":{"param":"cutoff_hz","points":[{"beat":0,"value":800},{"beat":8,"value":2400,"curve":"smooth"},{"beat":16,"value":1200}]}}`

Each point's `curve` shapes the way to the next point: `linear`, `smooth`, `hold`, `exponential`, `log` or `bezier`. `remove_lane` takes a lane away.

`pitch_semitones` bends sustained synth notes together, adding to glide and vibrato.

Synth lanes `am_depth`, `ring_mix` and `fm_index` blend in audio-rate sine modulation. `mod_ratio` tunes the modulator independently of the LFO.

## Gestures: one hand on several controls

A `gesture` is one curve from zero to one, linked to several controls, each with its own `from` and `to`. One move then brightens the sound and lifts the room together.

`{"op":"gesture","layer":"pad","gesture":{"id":"swell","points":[{"beat":0,"value":0,"curve":"smooth"},{"beat":8,"value":1,"curve":"hold"},{"beat":12,"value":1,"curve":"smooth"},{"beat":16,"value":0.3}],"links":[{"param":"tone","from":0.3,"to":0.6},{"param":"room_send","from":0.1,"to":0.4}]}}`

Each point's `curve` sets how it moves on, so a gesture can wait, ease towards a value, hold there and return partway. The recipes `tone_answer` and `echo_answer` write one with that shape (`phyzome guide recipes`); `remove_gesture` takes one away.

## The LFO

On the synths, `lfo_hz` and `lfo_depth` cycle the filter or the pitch, on a clock of seconds from the start of the piece: all notes of the layer move together, and a tempo change leaves the cycle alone. The `poly` layers of finished pieces made with PHYZOME used `poly: lfo_hz 0.1–0.34`, slow filter cycles; a pitch cycle is a vibrato.

## `performance`: how notes connect and settle

`performance` is a set of options on a layer, replaced as a whole by the `performance` op:

- `legato` and `glide_ms` (synths): touching notes join without a new attack, and glide between pitches.
- `decay_ms` and `sustain` (synths): with `sustain` below one, the level falls after the attack to it over `decay_ms` (`phyzome guide bass`).
- `filter_octaves` with `filter_attack_ms`, `filter_decay_ms`, `filter_sustain`, `filter_release_ms` (synths): a filter envelope.
- `drift` and `scoop` (synths): slow pitch drift and bend at the attack; `stack` (`poly`, `velvet`): level of the side oscillators and `velvet`'s lower octave.
- `stable` (except `audio`): removes start-time variation. The synth LFO still follows the piece's clock, so identical repeats also need `lfo_depth` at zero.
- `gear_mix` blends synchronized sines. `gear_num` and `gear_den` set their ratio; `gear_phase` offsets the second in cycles.

`clear_performance` returns to the defaults.

## Rules that prevent surprises

- A rate with zero depth, `eq_hz` with zero `eq_db`, or a compressor with zero `comp_mix` changes nothing.
- Remove a lane or gesture before adding another writer of the same control, and before switching to a voice that lacks it.
- A changed voice control (`tone`, the patch, CC1) affects notes still sounding and what is sent on from then; echoes already in a delay keep their old sound. The inserts, `gain`, `pan` and `width` act after the echoes, so they change those too.

Deeper: `phyzome guide space`, `phyzome guide recipes`; `phyzome schema edit`; every control and curve: `phyzome params`.
