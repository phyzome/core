# Synths

How `poly`, `velvet` and `round` make sound, and starting ranges for their patch.

Edit the `synth` patch with `{"op":"set","layer":"pad","param":"drive","value":0.3}`.

## The three voices

- `poly`: a centre pulse and two detuned ramps, one per side; long notes get wider sides. `space` adds a chorus.
- `velvet`: a moving centre pulse, two pairs of detuned oscillators, and a sine an octave below on mid and high notes. A second low-pass follows the saturation.
- `round`: a sine sub locked to the note, a ramp, and a drifting pulse an octave up. Mono.

## The patch

Reference: middle half of finished pieces' settings.

| Field | What it does | Default | Reference |
| --- | --- | --- | --- |
| `tone` | Brightness: opens the filter, adds a little resonance. | per voice (`phyzome schema new`) | `poly: tone 0.31–0.43`, `velvet: tone 0.37–0.38`, `round: tone 0.27–0.44` |
| `drive` | Saturation: harmonics, rounder peaks, a level change; less on high notes. | `poly: drive 0.5`, `velvet: drive 0.55`, `round: drive 0.55` | `poly: drive 0.23–0.48`, `velvet: drive 0.24–0.36`, `round: drive 0.22–0.63` |
| `detune_cents` | Spread between oscillators; on `round` only the upper octave. | `poly: detune_cents 7`, `velvet: detune_cents 8`, `round: detune_cents 3` | `poly: detune_cents 2.54–4.5`, `velvet: detune_cents 4.38–5.81`, `round: detune_cents 0.85–1.4` |
| `attack_ms` | Fade-in of each note. | `poly: attack_ms 36`, `velvet: attack_ms 115`, `round: attack_ms 19` | short to slow swells |
| `release_ms` | Fade-out after the note ends. | `poly: release_ms 420`, `velvet: release_ms 650`, `round: release_ms 80` | short to very long |
| `lfo_hz` | Cycles per second, not beats. | `poly: lfo_hz 0.18`, `velvet: lfo_hz 0.12`, `round: lfo_hz 0.22` | `poly: lfo_hz 0.1–0.34`, `velvet: lfo_hz 0.06–0.1` |
| `lfo_depth` | How far it moves; zero is off. | `poly: lfo_depth 0.28`, `velvet: lfo_depth 0.34`, `round: lfo_depth 0.12` | `poly: lfo_depth 0–0.33`, `velvet: lfo_depth 0–0.07`, `round: lfo_depth 0–0.14` |
| `lfo_target`, `lfo_wave` | What it moves, and its shape (`phyzome guide modulation`). | `filter`, `sine` | |
| `osc_wave` | Waveform: `saw`, `pulse`, softer `triangle`, pure `sine`. `round` keeps its sub. | `default`: the voice's own | |
| `pulse_width` (`poly`, `velvet`) | Shape of the pulse: `poly: pulse_width 0.5` is hollow, `poly: pulse_width 0.15` thin and nasal. | the voice's own | |
| `thickness` (`velvet` only) | Weight of the pairs and lower octave. | `velvet: thickness 0.72` | `velvet: thickness 0.48–0.78` |
| `pwm` (`velvet` only) | Pulse-width motion; zero freezes it. | `velvet: pwm 0.55` | `velvet: pwm 0.4–0.68` |

## Starting moves, with what a test measured

On each voice's own stem:

- Brighter? Preview `tone 0.40` to `tone 0.45` with `phyzome diff FILE JSON`; stay within `tone 0–1`. On default patches, `tone 0.25` to `tone 0.55` raised `above_5000` up to seven to nine decibels on `poly`, eleven to thirteen on `velvet`.
- `drive` differs by voice: on `velvet` less of it took about two decibels off the top band and added one to the lowest; on `round` it changed level, not colour.

## Beyond the patch

- `cutoff_hz` and `resonance`, set or on a lane, replace the voice's own filter; with both, `tone` no longer changes `round` or `velvet` (`phyzome guide filter`).
- A new waveform is still filtered and driven. To hear it plainly, open `cutoff_hz` and set `drive` to zero.
- `pulse_width` does nothing on `saw`, `triangle` or `sine`, and sways a little unless `drift` is zero.
- `performance` adds decay and sustain, envelopes, velocity, legato and glide (`phyzome guide motion`).

Deeper: `phyzome guide bass`; limits: `phyzome params`.
