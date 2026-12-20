# Measure a single sung line

Find voiced pitch and note spans without changing the WAV or project.

For editable vocal parts see `phyzome guide harmony`.

Run `phyzome audio pitch SOURCE.wav` on an isolated line (8 kHz minimum; other WAV limits in `phyzome guide audio`). It reads no project and changes nothing. In a fresh directory:

```sh
phyzome new tone.json '{"title":"Pitch","bpm":120,"beats":2,"layers":[{"id":"lead","voice":"poly"}]}'
phyzome edit tone.json '{"op":"insert","layer":"lead","note":{"beat":0,"len":2,"key":57,"vel":90}}'
phyzome render tone.json print
phyzome audio pitch print/mix.wav
```

Expect key 57, about 220 Hz. `source` is the original WAV's BLAKE3, as in import. Unlike import, `sample_rate`, `frames` and half-open ranges use the original clock. `start_seconds` and `end_seconds` are `start_frame` and exclusive `end_frame` over `sample_rate`.

`observations` covers the file in 10 ms cells (last may be short). A 60 ms window estimates 65–1100 Hz from the stereo average. `midi` is continuous (A4 = 69 at 440 Hz); `key` is nearest MIDI integer, ties up; `cents` is signed relative to it. Confidence measures periodicity and fundamental support, not probability. Below 0.6 or without local support, confidence is zero and all four pitch fields are null; never fill gaps. `notes` summarizes sustained runs of at least five supported cells with median MIDI and mean confidence. Use cells for slides and vibrato, not the note average.

The detector separates connected notes roughly 0.8 semitones apart or more. Fast runs need about 50 ms of steady pitch each side, varying little relative to the step; otherwise about 280 ms of voiced observations per side. Short or wavering notes can merge; slides can share one summary key. Even counts take the lower middle pitch; windowing blurs boundaries.

A nearly pure tone with a weak lower octave can be marked unvoiced. A fundamental about 30 dB or more below a dominant second harmonic (on a vowel formant) reads an octave high with confidence above 0.8, which `audio snap` and `harmony` accept: check detected octaves first. Chords, backing tracks, missing fundamentals and phase cancellation can give wrong octaves or none. This is not transcription. See `phyzome musician` under `pitch` and `phyzome schema` under `outputs` then `pitch`.

## Preview a correction

Run `phyzome audio snap SOURCE.wav JSON` on an isolated line up to 120 seconds. Compare hard snap (defaults) with gentler tuning:

```sh
phyzome audio snap print/mix.wav '{"root":0,"scale":"minor"}'
phyzome audio snap print/mix.wav '{"root":0,"scale":"minor","retune_ms":50,"strength":0.65,"vibrato":0.8}'
```

Give the tonic as a pitch class (C is zero, B eleven) and major, minor (natural) or chromatic (root ignored). See `phyzome schema snap`. Nearest scale tone wins; ties start lower. By default the previous target holds ten cents past the midpoint, including equality. Set hysteresis_cents to zero to disable it. Missing pitch, confidence below 0.8 or a shift beyond max_cents (default 120) resets it, giving a null target and zero shift.

Retune time (integer 0–500 ms, default 0) smooths changes with a trailing average. Dry gaps reset it. Strength (0–1, default 1) scales correction; zero bypasses it. Vibrato (0–1, default 0) blends correction toward the local mean within each target, retaining more pitch motion.

`correction_cents` holds one signed integer per 480 converted frames (nearest cent; last possibly short). A rounded-away final source interval adds only a dry cell. Zero bypasses correction even at window overlaps. Playback blends over up to five milliseconds on the wet side of dry boundaries. Rapid changes may smear; shifting can alter vowel colour. Listen before keeping the edit.

Match the source hash to the import. Use an unsplit forward clip from zero without other motion. Set `correction_cents` to the checked array; clear it with `[]` before splitting or transforming. See `phyzome guide stretch` for vowel correction at playback, `phyzome guide audio` and docs/snap.md.
