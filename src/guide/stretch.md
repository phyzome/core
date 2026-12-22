# Pitch, stretch and speed

Fit a sound to a time slot, transpose without moving its end or bend a recording while it rings.

Use `phyzome guide audio` to import and place a clip, then `phyzome edit FILE JSON` with op clip, its layer and a change object. Use action set and the zero-based clip index. Undo with `phyzome undo FILE`. See `phyzome schema edit clip` for every field.

* Speed behaves like tape. Doubling it halves duration and raises pitch an octave. Keep the other settings neutral for the original tape path.
* Stretch multiplies duration without transposing. Speed and stretch each run from one sixteenth to sixteen, default one.
* Pitch transposes by −48 to +48 semitones, default zero. For a known frequency, use twelve times the base-two logarithm of target divided by original. Subtract the transposition already caused by tape speed.

To turn four seconds of source at 220 Hz into three seconds at 330 Hz, leave speed at unity and use this change:

    {"action":"set","index":0,"stretch":0.75,"pitch":7.01955}

The score must be large enough after each edit. If the original does not fit, include those settings when adding the clip. A complete piece is at most two minutes. Check the output length with `phyzome audio probe SOURCE.wav` after delivery. Probe reports levels and attacks, not fundamental frequency.

## Curves

Each of speed_curve, pitch_curve and stretch_curve replaces its fixed value until set to []. Use two to sixty-four points. The at coordinate runs strictly from zero to one as a fraction of output time. Values interpolate linearly. For a rise followed by a return:

    {"action":"set","index":0,"pitch_curve":[{"at":0,"value":0},{"at":0.7,"value":12},{"at":1,"value":0}]}

Duration is source length divided by the time average of speed divided by stretch, rounded to a frame. A straight speed ramp from half to one and a half averages unity. For a tape stop, ramp from normal down to one sixteenth, then fade. To keep the length, copy the same ramp to stretch_curve. For an exact fit with a moving pitch, prefer a pitch curve and constant stretch.

## Keep vowel colour

For a solo vocal, try lowering the note an octave while pulling the vowel resonances back toward their original frequencies:

    {"action":"set","index":0,"pitch":-12,"formant_preservation":0.8}

Formant preservation ranges from zero (default, off) to one (full correction). It adjusts the balance of existing harmonics after transposition, including a pitch curve or reviewed snap corrections. Tape speed still changes vowel colour. To compare at the same pitch, set only formant_preservation to zero. No transposition means no correction.

The spectral path softens cuts over up to five milliseconds. Start with modest changes on one sustained sound. Large changes smear transients, introduce grain or flutter and may lose upper partials above Nyquist. Correction can change levels and cannot replace missing harmonics. Compare against the unedited take; ask a person to listen.
