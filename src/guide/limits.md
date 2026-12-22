# Limits

What PHYZOME does not do, and the size limits of a project.

## Not in this version

- No audio input other than WAV; see `phyzome guide audio` for formats and clip limits.
- No time signature in the score: bars are named in 4/4 unless `cues` or `fit` are told otherwise; MIDI is written in 4/4.
- No live playing from a keyboard, no audio device output, no user interface.
- No master compressor or dither. Delivery can limit peaks on request.
- No MP3 or other encoded formats. Output is WAV only, 48 kHz stereo 24-bit.
- No chord or key names: notes are MIDI keys.
- No automatic composing: recipes and patterns write what you ask for.

## Size limits

`phyzome schema` reports every limit under `limits`; the main ones:

- 1 to 32 layers per project, with 2,048 clips in a layer and 4,096 in all.
- A score of at most 360 seconds before the tail, and a tempo from 30 to 300 beats per minute with up to 128 tempo points (`phyzome guide delivery`).
- A print of at most 3 GiB, stems and mix together: 32 layers fit up to about five and a half minutes.
- 16,384 notes, 8,192 CC1 points and 16,384 lane and gesture points per project, in a file of at most 4 MiB. Over six minutes that is 45 notes a second.
- 1 to 256 operations and 131,072 bytes per edit, from a file too: send longer work as several edits.
- 1 GiB of recordings per project once converted, about 46 minutes of stereo in all: every command that opens the project loads them.
- Titles up to 256 bytes; ids of lowercase letters, digits and underscores, starting with a letter, up to 32 characters.

## Sound and numbers

- Renders are byte-identical for the same build on the same machine. Another machine or another build can differ in the last bits.
- The print adds a fixed tail of four seconds after the score, none when every layer is a dry audio layer (`phyzome guide audio`).
- If stems or the mix would pass the renderer's peak limit, every stem is lowered by one common trim. That keeps the files below full scale; it is not a limiter or a loudness match.
- Loudness is ITU-R BS.1770 integrated loudness. Delivery measures sample and true peak (`phyzome guide delivery`).
- An agent cannot listen. Measurements describe the files; a person decides how they sound.

## MIDI

Export rounds notes to 480 ticks per quarter note and CC1 to seven bits. Import accepts one constant tempo with four beats to the bar, and refuses pitch bend, the sustain pedal, program changes and other controllers (`phyzome guide midi`).

Deeper: `phyzome guide contract`, `phyzome guide errors`.
