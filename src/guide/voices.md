# Voices

Choosing instruments and shaping their sound. For recordings see `phyzome guide audio`.

A layer plays one voice. `phyzome params` lists `controls` by operation and id, including `set` fields and lane targets.

| Voice | Family | Good for |
| --- | --- | --- |
| `poly` | synth | chords, soft keys, drifting stereo parts |
| `velvet` | synth | thick pads and singing leads |
| `round` | synth | bass lines |
| `thump` | drum | kick |
| `rim` | drum | snare or rim click |
| `tick` | drum | hats and small metal |
| `pad` | classic | slow chord beds |
| `lead` | classic | a reed-like melody with vibrato |
| `pluck` | classic | short bell-like notes and arpeggios |
| `bass` | classic | a plain bass with a bright edge |
| `kick`, `snare`, `hat` | classic | drums without a patch |

The synths are shaped by `tone`, their `synth` patch and CC1, the drums by `tone`, their `drum` patch and CC1, and the classic voices only by `tone` and CC1; velocity reaches every voice.

Every voice also takes the mix controls (`gain`, `pan`, `width`, `bass_mono_hz`, `space`, the sends and inserts): see `phyzome guide mixing` and `phyzome guide space`.

## Mono and stereo

A voice's dry sound is either the same on both sides or different:

- Mono: `round`, `bass`, `pluck`, `kick`, `snare`, `hat`, `thump`, `rim`, `tick`.
- Stereo: `poly`, `velvet`, `pad`, `lead`.

`pan` places either kind. `width` widens or narrows only what differs between the sides: on a mono voice that is its echoes, room and chorus, never the dry sound. `space` and the sends return different signals on the two sides, so they make any voice partly stereo.

## Choosing

- Prefer the synths and drums: they have a patch.
- Every voice reads MIDI keys, middle C being sixty; on drums the key sets where the hit settles.
- `diagnose` leaves the drum voices out of its harmony reading.

## What every voice shares

- `tone` is the baseline brightness. Velocity mostly sets level and adds a little brightness; CC1 (`automation`) moves brightness over time, plus more on some voices (`phyzome guide motion`).
- Each note's small variations come from the project `seed`, the layer, the key and the note's start, so moving a note can change its colour slightly. The `stable` performance option drops the note's start time from those variations. On `poly`, `round` and `velvet` the LFO still follows the piece's clock, and every default synth patch has it moving, so identical repeats there also need `lfo_depth` at zero.

## Changing a voice

`{"op":"set","layer":"pad","param":"voice","value":"velvet"}` keeps notes, CC1, `gain`, `pan`, `width`, `bass_mono_hz`, `tone`, `space`, `mute` and `performance`, but replaces the patch with the new voice's defaults. Set `voice` before shaping the patch, even in one batch. Remove incompatible lanes, gestures and performance settings first. `stable` works on every instrument; `audio` takes no performance settings.

## Noise

`continuous` gives a `poly`, `round` or `velvet` layer `white`, `pink` or `brown` noise from a required `seed`, through the score, notes or not. `noise_lowpass_hz` and `noise_highpass_hz` lanes shape it; `clear_continuous` removes it.

```sh
phyzome edit song.json '[{"op":"add_layer","id":"air","voice":"round","gain":0.3},{"op":"continuous","layer":"air","settings":{"color":"pink","seed":7}},{"op":"lane","layer":"air","lane":{"param":"noise_lowpass_hz","points":[{"beat":0,"value":400},{"beat":64,"value":9000}]}}]'
phyzome edit song.json '{"op":"clear_continuous","layer":"air"}'
```

## Default patches

`new`, `add_layer` and a voice change write the voice's default patch, listed by `phyzome params` under `patch_defaults`. The synth defaults are more detuned than finished pieces and keep the LFO moving; `phyzome guide synths` compares them.

Deeper: `phyzome guide synths`, `phyzome guide bass`, `phyzome guide drums`; starting levels per voice: `phyzome schema new` under `defaults`.
