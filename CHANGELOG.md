# Changelog

What changed between public versions of PHYZOME. [The contract](docs/contract.md) says what stays the same.

## 0.6.0

20 December 2026. Nothing that 0.5.1 promised was removed, renamed or retyped. Everything below is an addition.

### New

- **Recordings.** A layer can play WAV clips beside the synth layers. `audio probe` measures a file and `audio import` stages it with the project. The `clip` edit adds, moves, trims, splits, repeats and removes clips, with fades, gain, reverse and tape speed. Pitch and length can also change independently, with curves and an optional vowel correction. See `phyzome guide audio` and `phyzome guide stretch`.
- **Music under speech.** `duck` lowers one layer while another plays. `voice_processing` adds a de-esser and a peak limiter to a recorded layer.
- **A sung line.** `audio pitch` reports the pitch of a single voice. `audio snap` proposes a correction to a scale, hard or gentle, which you apply as an ordinary edit. `harmony` writes a second part as editable clips. See `phyzome guide pitch`, [docs/snap.md](docs/snap.md) and [docs/harmony.md](docs/harmony.md).
- **Cutting.** `audio slices` proposes hit and loop points in a recording. See `phyzome guide slices`.
- **Tempo that changes.** `tempo` takes a `tempo_map` of steps and ramps. `cues` can export note and clip events in frames from any seek point, and a project can carry a `video` reference. See [docs/delivery.md](docs/delivery.md).
- **Synth additions.** A pitch lane in semitones, continuous seeded noise with filter lanes, amplitude, frequency and ring modulation at audio rate, a second oscillator locked to the first at a ratio of two whole numbers, and editable resonators on the kit. See `phyzome guide motion`, `phyzome guide voices` and `phyzome guide drums`.
- **Working on a project.** `summary` prints a short description of a project and `levels` each layer's peaks and gain; `set` takes `gain_db`; `audition` can write two versions as a pair of aligned files to switch between ([docs/audition.md](docs/audition.md)). `watch` reports each saved change with a cursor a program can resume from ([docs/watch.md](docs/watch.md)), and `transport` keeps a play position against a client's clock ([docs/transport.md](docs/transport.md)).

[COMMANDS.md](COMMANDS.md) and `phyzome schema` list every command, edit and field.

### Known limits

- `audio pitch` can report a note an octave too high, with high confidence, when the fundamental is about 30 dB or more below a strong second harmonic. `audio snap` and `harmony` accept that reading, so check the detected octaves first.
- In `harmony`, a note change inside a legato line can count as a gap, and the new part can then land an octave away from where the line before it would lead. Each note is still in the scale. Check the generated part.
- With `max_cents` lowered in `audio snap`, a line that hovers near the limit can alternate between corrected and uncorrected.
- The `ceiling_dbtp` of `voice_processing` is an estimate rather than a bound: an extreme burst near the top of the spectrum measured up to 1.6 dB over it.
- The vowel correction (`formant_preservation`) is partial and lowers the level.
- `audio slices` can place a hit up to about 2 ms early in a file that is not at 48 kHz, and can miss quiet hits that fall in the decay of louder ones.
- `watch` and `transport` lock the project's folder, not the file. Two programs working on projects in the same folder can refuse each other; the second one exits 1 and can try again.
- Splitting or repeating a clip that is placed by beat now keeps the pieces together when the tempo changes (the clip field `beat_offset_frames`). Pieces that an earlier build split or repeated stay where they were and are not repaired. Clips placed separately that only touch can still gap or overlap after a tempo change, because recorded audio does not stretch with tempo.

### Upgrading from 0.5.1

- Run the install line again; it installs the latest version ([docs/install.md](docs/install.md)).
- A project saved by 0.5.1 opens in 0.6.0. In a comparison of 22 projects on one machine, with the same kind of build, 0.6.0 rendered each to the same bytes as 0.5.1.
- A project that uses anything new cannot be opened by 0.5.1, which refuses the fields it does not know. That includes a project in which 0.6.0 has split or repeated a clip placed by beat. A project that uses nothing new still opens in 0.5.1.
- New files appear beside a project only when you use what makes them: `watch` and `transport` create a hidden `.NAME.phyzome-feed`, `audio import` creates the `NAME.audio` folder, and saving a take adds a small file to the takes folder. Keep them with the project.
- The stem cache from 0.5.1 is not reused. The first render of each layer builds it again.
- The install address serves 0.6.0 only. The installer can no longer install 0.5.1; to run it, build it from the source of that version.

## 0.5.1

17 December 2026. The first public release.
