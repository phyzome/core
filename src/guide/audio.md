# Audio layers

Bring in a recording, cut it up or put music under speech without altering the original.

Run `phyzome audio probe SOURCE.wav` first. Read the duration, sample rate, channels, sample peak and integrated LUFS (null when unmeasurable). The silence estimates use a −60 dBFS threshold. One-second windows show RMS and LUFS; transient times are approximate, on a five-millisecond grid. Check the cut by audition.

Input is mono or stereo RIFF WAV: signed PCM at 16, 24 or 32 bits, or finite float32 (clipped to full scale). Convert MP3, M4A or FLAC to WAV first. Limit: ten minutes, 512 MiB and 60 million input frames per file. Import converts to 48 kHz. A project can load 2 GiB of distinct originals and 512 MiB of converted samples.

Cuts: `phyzome guide slices`. Breaks: `phyzome guide chop`. Singing: `phyzome guide pitch`.

## First clip

Use `phyzome new FILE JSON` with a layer like {"id":"speech","voice":"audio"}. Choose enough beats for the recording at the score tempo. Or use add_layer on an existing piece. Run `phyzome audio import PROJECT.json SOURCE.wav`. It stages a copy and a conversion in PROJECT.audio beside the score. Keep both: a missing file or a hash mismatch stops playback, even with a warm cache. Import alone places nothing.

Use `phyzome edit FILE JSON` with this single argument, replacing HASH and PCM with the returned source and converted hashes and END with a number, at most the returned length_seconds:

    {"op":"clip","layer":"speech","change":{"action":"add","clip":{"source":"HASH","converted":"PCM","start":0,"from":0,"to":END}}}

Placement is start in seconds or beat, never both. Source seconds run from inclusive to exclusive. Each clip must fit the score. At most 2048 clips and thirty minutes of summed playback per layer. A dry recording alone with no lanes or gestures has no extra tail. Default layer controls give unity. Common overload trim still applies.

Replace the change object with any of these. Indexes start at zero, in list order. Split uses absolute score seconds outside fades. Repeat adds copies. Split or repeated pieces of a beat-placed clip stay joined when tempo changes. Each edit has one `phyzome undo FILE` step.

    {"action":"move","index":0,"beat":2}
    {"action":"trim","index":0,"from":0.1,"to":1}
    {"action":"split","index":0,"at":0.5}
    {"action":"repeat","index":0,"count":2}
    {"action":"set","index":0,"fade_in":0.01,"fade_out":0.02,"reverse":true,"speed":0.5}
    {"action":"remove","index":0}

`phyzome params` lists `clip` controls. Each fade is at most the playback duration in seconds. Clip gain is linear from zero to four. Tape speed changes pitch.

## Voice dynamics

After layer gain and before sidechain ducking, optionally tame sibilance and then limit reconstructed peaks. `ceiling_dbtp` is an estimate rather than a bound: extreme near-Nyquist bursts measured up to 1.6 dB over. Both stages link the channels. Replace the settings together; omit either to bypass it. This is not a master ceiling.

    {"op":"voice_processing","layer":"speech","settings":{"de_ess_db":-15.03,"ceiling_dbtp":-1}}
    {"op":"clear_voice_processing","layer":"speech"}

## Under speech

For pitch, stretch and curves see `phyzome guide stretch`, for filters `phyzome guide filter`. For printed synth experiments see `phyzome guide metal`.

Add speech to the skill's song. `duck` replaces the pad's ducking settings; `settings.layer` names another layer:

```sh
phyzome edit song.json '{"op":"add_layer","id":"speech","voice":"audio"}'
phyzome edit song.json '{"op":"duck","layer":"pad","settings":{"layer":"speech","drop_db":9,"attack_ms":8,"release_ms":250}}'
```

Add the speech clip as above. The key is the other layer before ducking. It triggers at −30 dBFS with a ten-millisecond hold. Drop is 0–60 dB. Attack and recovery are time constants in milliseconds, from 0.1 up to 5000 and 10000 respectively. Remove with {"op":"clear_duck","layer":"pad"}. Measure with `phyzome fit FILE JSON` before `phyzome deliver FILE OUT.wav JSON`. For example, pass {"seconds":10,"target_lufs":-18,"ceiling_dbfs":-1} to both. If it fails, rebalance or lower the target rather than clip. See `phyzome guide delivery`.

If the key is quieter than the trigger, raise clip gain before balancing the bed. Compare the same passage of the music stem with and without ducking. The whole-file peak can stay the same when the loudest hit falls in a pause.
