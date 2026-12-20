# Drums

The drum voices `thump`, `rim` and `tick`, their patch, and the classic `kick`, `snare` and `hat`.

## The kit with a patch

Stock hits combine damped sines and filtered noise. `thump` sweeps down; `rim` adds wire noise; `tick` rings like a bell. Edit the layer's `drum` patch with `set`: `{"op":"set","layer":"hat","param":"noise","value":0}`.

| Field | What it does | Reference (two pieces each) |
| --- | --- | --- |
| `noise` | Hiss around the pitched hit; zero switches the noise off. | `rim: noise 0.02–0.07`, `thump: noise 0` |
| `strike` | Weight of the upper modes: a harder, clickier attack. | `thump: strike 0.5–0.57`, `rim: strike 0.67–0.71` |
| `body` | Weight of the lower modes: more boom or shell. | `thump: body 0.91–0.92`, `rim: body 0.77–0.78` |
| `damping` | More damping shortens the ring and darkens the upper modes and the noise. | `thump: damping 0.63–0.64`, `rim: damping 0.59–0.6` |
| `decay_ms` | The longest the dry hit can last. A shorter note ends it sooner; echoes can outlast it. | `thump: decay_ms 256–306`, `rim: decay_ms 160–172` |
| `tune_semitones` | Tuning relative to the note's key. | `rim: tune_semitones -0.75–-0.25` |

Only one finished piece has a `tick`, so it has no range: start from its default (`phyzome params`, `patch_defaults`).

Lanes and gestures change the next hit, not a ringing one.

## Pitch, velocity and length

- The key sets where the hit settles. In two finished pieces each: `thump: key 33–34`, `rim: key 57–58`.
- Velocity sets level: from `vel 100` to `vel 70` each kit voice fell by about three and a half decibels, evenly across the bands. Accents are velocity: `pattern` writes them with `X` and `accent`, and the `velocity` op shifts a range of hits.
- A short note cuts the hit early with a quick fade, which tightens a hat without touching the patch.
- No choke: a new hit does not stop the previous one.

## Starting moves

- Less hiss: find the layer (mute layers in an audition) and measure its `above_5000`. From a hissy test patch, the first move differs by voice:
  - `rim` and `thump`: less `noise` took about seventeen decibels off, more `damping` about eight; `strike` left that band alone.
  - `tick` depends on the key. At `tick: key 80`, more `damping` took seven off and less `strike` or `noise` about two each; at `tick: key 70`, less `noise` took fifteen and more `damping` eight.
  - More `damping` took five to eight off in every case tested, defaults included.
- Tighter: raise `damping`, lower `decay_ms` or shorten the notes.
- Attack: `strike` from low to high raised `500_1500` by about eight decibels on a test `thump` and `1500_5000` by about seven on `rim`: the click sits differently on each.

## Replace the pitched modes

Try `{"op":"resonators","layer":"hat","modes":[{"frequency_hz":880,"amplitude":0.4,"decay_ms":600}]}`. One to five fixed-frequency modes replace the pitched bank, ignoring key and patch. Noise stays unchanged. Restore with `{"op":"clear_resonators","layer":"hat"}`.

## The classic drums

`kick`, `snare` and `hat` have no patch: `tone`, velocity and CC1 brighten them, and a hat opens with longer notes. Switching one to `thump`, `rim` or `tick` with `set` keeps the notes and loads that voice's patch.

## Placement

In the two finished pieces with a kit, `thump: pan 0` and `thump: space 0` (centred and dry), and `rim: pan 0.02–0.05` and `rim: space 0.01–0.04`, near the centre and nearly dry. See `phyzome guide space` and `phyzome guide rhythm`.
