# Mixing

Balance levels, placement and inserts.

Each layer prints its own stem; the mix is the exact sum of the stems. There is no master bus, master compressor or limiter.

## The signal path of one layer

1. The voice plays the notes. With `space` above zero, echoes and a room are added (`phyzome guide space`), and the sends add their returns.
2. The inserts, all off by default: EQ (`eq_db`, `eq_hz`, `eq_q`), then a compressor (`comp_mix`, `threshold_db`, `ratio`, `comp_attack_ms`, `comp_release_ms`, `makeup_db`), then saturation (`color`).
3. `width` and `bass_mono_hz`, then `pan`, then `gain`, then the end fade.

`gain`, `pan`, `width`, `bass_mono_hz`, `tone` and `space` are layer fields you `set`. The inserts and sends are lane controls: give them a one-point lane for a fixed value, for example `{"op":"lane","layer":"pad","lane":{"param":"eq_db","points":[{"beat":0,"value":-3}]}}`.

## Levels

`phyzome levels FILE` reports isolated peaks and base gain. Set dB with `{"op":"set","layer":"pad","param":"gain_db","value":-6}` or use "silence".

- `gain` is linear: `gain 1` is the voice's own level, `gain 0.5` about six decibels lower. It scales the whole stem, echoes included.
- `new` and `add_layer` use tested starting levels.
- Balance by turning parts down. If any stem or the mix would pass the renderer's peak limit, every stem is lowered by one common trim: raising one layer can then make all the others quieter. `render`'s response gives it as `common_trim_db` (zero when no trim was needed), each stem's sample peak as `stems[].peak_dbfs`, and with a trim `loudest_before_trim`: the stems that set it, to turn down.
- Loudness of the finished file is `deliver`'s job, not the layer gains' (`phyzome guide delivery`).

## Placement

- `pan` places a mono part and balances a stereo one. Finished pieces made with PHYZOME kept parts near the centre: `poly: pan -0.16–-0.06`, `pad: pan 0.09–0.14`.
- `width` scales the difference between left and right: zero is mono, above one is wider. On a mono voice (`phyzome guide voices`) it changes only the echoes, room and chorus. Reference values: `velvet: width 0.94–1.17`, `poly: width 0.71–0.75`. Lowering the `gain` of the only stereo part narrows the mix too: in a test, halving a `pad` beside a mono bass and hat raised the mix's `correlation` by about a tenth.
- `bass_mono_hz` narrows only the lows of a layer, gradually below the frequency you give: `pad: bass_mono_hz 197–216` in finished pieces.

## Inserts

- EQ: `eq_db` boosts or cuts around `eq_hz`; a larger `eq_q` narrows the band; at zero decibels it does nothing.
- Compressor: `comp_mix` blends compressed and dry; at zero it does nothing. Above `threshold_db` the level is reduced by the `ratio`. A partial blend (`comp_mix 0.3–0.6`) with a moderate `ratio 2–4` keeps the attacks of the dry signal; listen for them before going further.
- `color` blends in soft saturation; at zero it does nothing. It adds harmonics and rounds peaks; on bright material strong settings can alias (fold harmonics back down).

## A balance in five steps

1. Start with kick and bass, then harmony, lead and everything else.
2. Compare at the same loudness: an audition given `"compare":["before","after"]` (`phyzome audition FILE OUT.wav JSON`) matches two takes (`phyzome guide takes`).
3. Solo a part in an audition to fix it, then judge it in the mix.
4. Measure: `phyzome diagnose FILE MIX.wav` gives levels, five bands and the mono fold per window; to judge one layer, measure its stem (`phyzome guide measure`).
5. Check mono: a `check_mono` flag means left and right partly cancel in that window. Narrow the layer that causes it with `width` or `bass_mono_hz`.

Deeper: `phyzome guide space`, `phyzome guide bass`, `phyzome guide diagnose`.
