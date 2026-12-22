# Modulation

What moves inside a synth note: two LFOs, an envelope, velocity, FM bells and a breath of noise.

All of it is for `poly`, `velvet` and `round`. The LFOs are patch fields: use `set`. The rest are `performance` options, and that op replaces them all at once: repeat those you want to keep.

## Two LFOs

`lfo_hz`, `lfo_depth`, `lfo_wave` and `lfo_target` are the first. `lfo2_hz`, `lfo2_depth`, `lfo2_wave` and `lfo2_target` are the second, silent until `lfo2_depth` is above zero.

| Target | At full depth |
| --- | --- |
| `filter` | the cutoff swings about one and two thirds octaves each way |
| `pitch` | about forty-five cents each way; a vibrato needs a fifth of that |
| `level` | tremolo: it only dips, down to silence |
| `pan` | from side to side, around where the layer sits |
| `pulse_width` | `poly` and `velvet`: the pulse goes from hollow to thin; needs `osc_wave` at `default` or `pulse` |

`sine` and `triangle` are smooth and `square` jumps between two values. `sample_hold` takes a new random level each cycle and `smooth_random` glides between them: slow, it is a drift without a pattern. The random levels are the same in every render.

For a cycle in beats, begun again by each note, use `lfo_sync_beats` and `lfo_restart` (`phyzome guide wobble`). `lfo_hz` counts in seconds: at `bpm 96` one cycle per beat is `lfo_hz 1.6`. A tremolo in eighths:

`{"op":"set","layer":"pad","values":{"lfo2_target":"level","lfo2_hz":3.2,"lfo2_depth":0.4}}`

Lanes on `lfo_hz` and `lfo_depth` move only the first, so give it the movement that should grow. Two LFOs on one target add up.

## An envelope in every note

It rises over `mod_attack_ms`, falls over `mod_decay_ms` to `mod_sustain`, and closes over `mod_release_ms`. It does nothing until you set how far it reaches:

- `mod_pitch_semitones`: a chirp or a dive at the start of the note.
- `mod_cutoff_octaves`, `mod_resonance`: a pluck (`phyzome guide filter`).
- `mod_level_db`: an accent, or a swell if negative.
- `mod_fm_index`: a bell, below.

The note still ends with its own `release_ms`; the envelope never lengthens it. A note joined by `legato` does not restart it.

## Velocity

`vel_cutoff_octaves` and `vel_fm_index` make hard notes brighter. `vel_mod_amount` lets velocity scale the envelope's five amounts: at zero not at all, at one a soft note hardly moves.

## Bells

`fm_index` blends in a sine whose overtones grow with the index; a `mod_ratio` lane sets where they lie. Moved by the envelope, it strikes bright and settles to a pure tone:

`[{"op":"set","layer":"lead","values":{"attack_ms":1,"release_ms":900,"lfo_depth":0}},{"op":"performance","layer":"lead","performance":{"mod_fm_index":2,"mod_attack_ms":1,"mod_decay_ms":300,"decay_ms":1500,"sustain":0}},{"op":"lane","layer":"lead","lane":{"param":"mod_ratio","points":[{"beat":0,"value":3.5}]}}]`

- `mod_ratio 3.5` is metallic; a whole number such as `mod_ratio 2` is in tune with the note. High notes with a high ratio lose their top overtones.
- With `mod_fm_index` or `vel_fm_index` in use, the operator takes the voice's place by the base index plus the positive amounts, completely from one upwards, for soft notes too. The index then changes only the brightness.
- The bell passes beside the filter. `mod_filter 1` sends it through, so that `cutoff_hz` darkens it.

## Noise in the note

`noise_level` adds a breath or a hammer to each note, before the filter. A hammer: `noise_level 0.3`, `noise_attack_ms 1`, `noise_decay_ms 40`. For a breath use a slow attack and a long decay. It ends with the note, and a high `gear_mix` hides it.

Deeper: `phyzome guide synths`, `phyzome guide motion`; every option: `phyzome schema edit performance`.
