# Find a hit or a loop

Choose a low-click one-shot or a repeating sustain before you trim a clip.

Run `phyzome audio slices SOURCE.wav` on a short sample (at most 30 seconds, at least 8 kHz). This reads just the WAV. It writes no files and takes no undo step. Check that the source hash matches the import. The original frame count and rate describe the WAV, but **all suggested positions use the converted 48 kHz clip**, not the original rate or the score clock. Start is inclusive and end is exclusive.

Look for the strike in `transients` and a sustained fundamental in `tone`. The monophonic detector uses the stereo average (65–1100 Hz); chords, noise and opposite polarities can mislead it. For a drum, try the first of the `cuts`. For a drone, try the first of the `loops`: these look for sustained material away from attacks and compare the waveform and slope across the join in both channels. A loop seam can match even when the ends would click against silence.

Read `regions` as guesses, not a transcript. Analysis uses 10 ms steps. Sharp peaks suggest `percussive` sounds, bright noise an `unvoiced_consonant`, quieter mid-band noise a `breath` and pitch near a sustained note a `stable_vowel`. A `syllable` overlaps a vowel of at least 50 ms and may include a nearby leading consonant. Instruments can trigger these labels too. Use the reason and confidence to choose what to audition; region boundaries are not click-checked cuts.

Each range gives `start_frame`, `end_frame`, `start_seconds` and `end_seconds`. Tones and cuts covered at least 80% by one detected note give `hz`, continuous `midi` (69 is A4) and `cents` from the nearest semitone. These summarise the note, not every point on a slide.

Quiet hits and fading tails can drop out. Activity requires at least 5% of the loudest 1 ms block's RMS and at least 0.001 full scale. Between strikes the search looks back up to 1 ms from the detected onset, never past it. Sustained bass may have no quiet crossing that close. Even a very low noise floor on one channel can rule out a stereo loop.

Suggested cuts last at least 10 ms. A short hit may include quiet space after it. Two strikes can share a cut if splitting at the quiet crossing would make either cut too short. For a manual override, use the clip trim edit in `phyzome guide audio` with any valid pair, even off the list. Divide each frame position by 48000: frames 4800 through 47999 give `from` 0.1 and `to` 1.

For one-shots at normal speed, set `fade_in` to `fade_in_frames` divided by 48000 and `fade_out` to `fade_out_frames` divided by 48000. Each scales with the louder channel at that end, from zero for silence to 2 ms near 0.04 full scale. The fade-in stops at the detected strike, so a cut with no lead-in can still click. Repeat a trimmed loop at normal speed with no fades between copies. Check the join by ear. Undo separate repeat, fade and trim edits one at a time.

Confidence runs from zero to one, not a probability. Cuts and loops are ranked best first; attacks and tones run in time order. Empty lists are normal for silence or uncertain matches. The search is selective: up to 64 attacks, 32 cuts and 16 loops, testing loop lengths between 0.1 and 8 seconds in the four longest active regions. See `phyzome schema` for the output fields.
