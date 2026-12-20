# MIDI

Exporting a score as MIDI and importing a MIDI file as a new project.

Export approximates ramps with tempo steps. Keep the JSON: tempo changes cannot be imported.

## Export

`render` writes `song.mid` beside the audio; `phyzome midi FILE OUT.mid` writes MIDI alone. It is a type 1 file at 480 ticks per quarter note, with one track and channel per layer, notes and CC1 rounded to ticks and to seven-bit values. PHYZOME's own settings (voices, patches, lanes, gestures, performance, memory) travel as metadata that other programs may ignore or strip. MIDI is a score for other tools, not a backup: keep the JSON.

## Import

`phyzome import IN.mid FILE` writes a new project. It accepts type 0 and 1 files in 4/4 with one tempo from the start, notes and CC1. It refuses tempo changes, other meters, pitch bend, sustain and other controllers, program changes and pressure: export a simplified copy from the source program, and keep the original.

A file from another program has no PHYZOME settings: each channel becomes a layer named ch1, ch2 and so on, playing `pluck`.

## After importing

1. `phyzome inspect FILE` and find which layers hold the chords, the bass and the drums. A channel number does not say what a part is; ask if it is unclear.
2. Give each layer a voice, then shape it, in one batch: the `set` of `voice` first (`{"op":"set","layer":"pad","param":"voice","value":"poly"}`, with the real layer id), patch fields after.
3. Leave the person's notes, timing and velocities as they are unless asked.
4. Render and compare with what they expect.

Deeper: `phyzome guide voices`, `phyzome guide errors`, `phyzome guide limits`.
