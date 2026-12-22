# Filter

A cutoff you set yourself, band-pass and high-pass, and a filter that follows the key, velocity and time.

A filter shapes every note of `poly`, `velvet` and `round`. Left alone it follows `tone`, the key, velocity and CC1, and that is the place to start (`phyzome guide synths`). Take it over for an exact cutoff, a thin or hollow part, or a sweep.

## Set the cutoff

`{"op":"set","layer":"pad","values":{"cutoff_hz":900,"resonance":0.6}}`

- `cutoff_hz` fixes the cutoff in hertz. `tone`, CC1, velocity and the key no longer move it; the LFOs and envelopes still do.
- `resonance` lifts the sound at the cutoff, so that a sweep is heard as one. `resonance 0.4` is nearly flat, `resonance 0.8` a clear peak and `resonance 1` the strongest, about twelve decibels.
- Each works without the other. The value "auto" gives the filter back to the voice: `{"op":"set","layer":"pad","param":"resonance","value":"auto"}`.
- A lane or gesture on the same control wins over the set value.

## Follow the key

A set cutoff is the same for every note, so high notes sound duller than low ones. The `performance` option `cutoff_tracking` moves it with the key: `cutoff_tracking 1` adds an octave of cutoff per octave of key, counted from middle C, where nothing changes. Use it on wide parts; `cutoff_tracking 0.5` is a gentler version.

`{"op":"performance","layer":"pad","performance":{"cutoff_tracking":1}}`

It needs a cutoff that is set or on a lane: the voice's own already follows the key.

## `filter_mode`

- `low`, the default, keeps what is below the cutoff.
- `band` keeps a region around it: a telephone, a small radio, a wah when it moves. More `resonance` makes it narrower.
- `high` keeps what is above it: thin, airy parts that leave the lows to the bass.

`band` and `high` take away the strongest part of a sound, so it gets quieter, and PHYZOME does not make up for it. On a test chord with `cutoff_hz 1200` both lost about six decibels on `poly` and `velvet`, and a low note on `round`, whose sub they remove, lost twelve. Bring the part back with `gain_db`:

`{"op":"set","layer":"lead","values":{"filter_mode":"band","cutoff_hz":1200,"gain_db":{"by":5}}}`

## Move it

- Over bars: a `cutoff_hz` lane or a gesture (`phyzome guide motion`).
- In cycles: an LFO on `filter` (`phyzome guide modulation`).
- In every note: `mod_cutoff_octaves` with a short decay is a pluck; a negative amount closes the filter first and lets it open. `filter_octaves` does the same with its own times, so the two can be combined. `mod_resonance` moves the resonance along.
- By touch: a positive `vel_cutoff_octaves` opens the filter for hard notes. Every note gets some of it, so set the cutoff lower: `cutoff_hz 600` with `vel_cutoff_octaves 2`.

`{"op":"performance","layer":"bass","performance":{"mod_cutoff_octaves":3,"mod_attack_ms":1,"mod_decay_ms":250}}`

The movements add up in octaves, and the result stays within `cutoff_hz 35–16000`.

## A whole layer, recordings too

The lanes `low_pass_hz` and `high_pass_hz` filter any layer with its echoes, twelve decibels per octave. `low_pass_hz 20000` and `high_pass_hz 20` are open and change nothing. `pass_resonance` adds a peak: start near `pass_resonance 0.3`. An opening sweep:

`{"op":"lane","layer":"kick","lane":{"param":"low_pass_hz","points":[{"beat":0,"value":300,"curve":"smooth"},{"beat":16,"value":20000}]}}`

## What goes around it

The tones of `fm_index`, `am_depth` and `ring_mix` pass beside the filter unless `mod_filter` sends them through. The noise of a `continuous` bed has filters of its own (`phyzome guide voices`).

Deeper: `phyzome guide modulation`, `phyzome guide mixing`; limits: `phyzome params --voice poly`.
