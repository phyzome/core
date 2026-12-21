# Synths

How `poly`, `velvet` and `round` make sound, and starting ranges for their patch.

Drifting oscillators, resonant low-pass, saturation and envelope. Edit the `synth` patch with `{"op":"set","layer":"pad","param":"drive","value":0.3}`.

## The three voices

- `poly`: a centre pulse and two detuned ramps, one per side, so it is stereo by itself; long notes get wider sides. With `space` above zero it also gets two moving chorus taps.
- `velvet`: a moving centre pulse, two pairs of detuned oscillators, and a sine an octave below on mid and high notes. A second low-pass after the saturation filters what it adds.
- `round`: a sine sub locked to the note, a ramp, and a drifting pulse an octave up. Mono.

## The patch

Defaults follow voice choice. Reference: middle half of finished pieces' settings.

| Field | What it does | Default | Reference |
| --- | --- | --- | --- |
| `tone` | Brightness: opens the filter, adds a little resonance. | per voice (`phyzome schema new`) | `poly: tone 0.31–0.43`, `velvet: tone 0.37–0.38`, `round: tone 0.27–0.44` |
| `drive` | Saturation: harmonics, rounder peaks, a level change; less on high notes. | `poly: drive 0.5`, `velvet: drive 0.55`, `round: drive 0.55` | `poly: drive 0.23–0.48`, `velvet: drive 0.24–0.36`, `round: drive 0.22–0.63` |
| `detune_cents` | Spread between oscillators; on `round` only the upper octave. | `poly: detune_cents 7`, `velvet: detune_cents 8`, `round: detune_cents 3` | `poly: detune_cents 2.54–4.5`, `velvet: detune_cents 4.38–5.81`, `round: detune_cents 0.85–1.4` |
| `attack_ms` | Fade-in of each note. | `poly: attack_ms 36`, `velvet: attack_ms 115`, `round: attack_ms 19` | spread from short to slow swells |
| `release_ms` | Fade-out after the note ends. | `poly: release_ms 420`, `velvet: release_ms 650`, `round: release_ms 80` | spread from short to very long |
| `lfo_hz` | Cycles per second (`lfo_hz 0.1`: one every ten seconds), on a clock of seconds, not beats. | `poly: lfo_hz 0.18`, `velvet: lfo_hz 0.12`, `round: lfo_hz 0.22` | `poly: lfo_hz 0.1–0.34`, `velvet: lfo_hz 0.06–0.1` |
| `lfo_depth` | How far it moves; zero is off. | `poly: lfo_depth 0.28`, `velvet: lfo_depth 0.34`, `round: lfo_depth 0.12` | `poly: lfo_depth 0–0.33`, `velvet: lfo_depth 0–0.07`, `round: lfo_depth 0–0.14` |
| `lfo_target`, `lfo_wave` | `filter` or `pitch`; `sine` or `triangle`. | `filter`, `sine` | |
| `thickness` (`velvet` only) | Weight of the pairs and lower octave. | `velvet: thickness 0.72` | `velvet: thickness 0.48–0.78` |
| `pwm` (`velvet` only) | Pulse-width motion; zero freezes it. | `velvet: pwm 0.55` | `velvet: pwm 0.4–0.68` |

## Starting moves, with what a test measured

Brighter? Preview `tone 0.40` to `tone 0.45` with `phyzome diff FILE JSON`. Stay within `tone 0–1`.

On each voice's own stem (`phyzome guide measure`):

- Darker: lower `tone`. On the patches `new` writes, chords across `poly: key 45–67`, `tone 0.25` to `tone 0.55` raised `above_5000` up to seven to nine decibels on `poly`, eleven to thirteen on `velvet`; smaller steps move less.
- `drive` differs by voice: on `velvet` less of it took about two decibels off the top band and added one to the lowest; on `poly` under one; on `round` it changed level, not colour.
- `detune_cents` moved the bands by under half a decibel: it changes width and movement, not band levels.

## Beyond the patch

`cutoff_hz` and `resonance` are lane controls that override the filter while they run; with both, `tone` no longer changes `round` or `velvet`. `performance` adds amplitude decay and sustain, a filter envelope, legato and glide (`phyzome guide motion`).

Deeper: `phyzome guide bass`; limits: `phyzome params`.
