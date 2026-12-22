# Mixing

Balance levels, placement and inserts.

The mix sums all stems; limiting is for delivery only.

## The signal path of one layer

1. The voice plays the notes. With `space` above zero, echoes and a room are added (`phyzome guide space`), and the sends add their returns.
2. The inserts, all off by default: `high_pass_hz` and `low_pass_hz` (`phyzome guide filter`), EQ (`eq_db`, `eq_hz`, `eq_q`), then a compressor (`comp_mix`, `threshold_db`, `ratio`, `comp_attack_ms`, `comp_release_ms`, `makeup_db`), then saturation (`color`), `crush`, `fold` and `hard_clip`.
3. `width` and `bass_mono_hz`, `pan`, `gain`, then the end fade.

`gain`, `pan`, `width`, `bass_mono_hz`, `tone` and `space` are layer fields you `set`. The inserts and sends are lane controls: give each a point for fixed values: `{"op":"lane","layer":"pad","lane":{"param":"eq_db","points":[{"beat":0,"value":-3}]}}`.

## Levels

`phyzome levels FILE` reports isolated peaks and base gain. For `set`, use exactly one of `value` (absolute) or numeric `by` (relative, only for `gain_db` and `tone`); `values` sets several of one layer's controls at once (not `voice`).

`{"op":"set","layer":"bass","param":"gain_db","by":3}` adds three decibels: `gain 0.42` becomes about `gain 0.593266`. Silence stays silent. `{"op":"set","layer":"bass","param":"gain_db","value":3}` replaces the level. Maximum: about +6.02 dB. Use "silence" for zero.

`{"op":"set","layer":"bass","param":"tone","by":0.05}` takes `tone 0.40` to `tone 0.45`; stay within `tone 0–1`. Out-of-range results are refused, not clamped. Preview with `phyzome diff FILE JSON`, check `before`, use `--if-match`.

- `gain` is linear: `gain 1` is the voice's own level, `gain 0.5` about six decibels lower. It scales the whole stem, echoes included.
- Turn parts down: one loud stem or mix can trigger common trim across every stem. Check `render`'s `common_trim_db`, `stems[].peak_dbfs` and, when trimmed, `loudest_before_trim`.

## Placement

- `pan` places a mono part and balances a stereo one. Finished pieces kept parts near the centre: `poly: pan -0.16–-0.06`, `pad: pan 0.09–0.14`.
- `width` scales the difference between left and right: zero is mono, above one is wider. On a mono voice (`phyzome guide voices`) it changes only the echoes, room and chorus. Reference: `velvet: width 0.94–1.17`, `poly: width 0.71–0.75`.
- `bass_mono_hz` narrows only the lows of a layer, gradually below the frequency you give: `pad: bass_mono_hz 197–216` in finished pieces.

## Inserts

- EQ: `eq_db` boosts or cuts around `eq_hz`; a larger `eq_q` narrows the band; at zero decibels it does nothing.
- Compressor: `comp_mix` blends compressed and dry; at zero it does nothing. Above `threshold_db` the level is reduced by the `ratio`. A partial blend (`comp_mix 0.3–0.6`) with `ratio 2–4` keeps the attacks.
- `color` blends in soft saturation; at zero it does nothing. It adds harmonics and rounds peaks.
- Grit: `crush` lowers bits and sample rate, `fold` turns peaks back for metallic overtones, `hard_clip` drives into a flat ceiling. Start at `crush 0.3`, `fold 0.2` or `hard_clip 0.1`. The last two add level: on a test chord `fold 0.3` added five decibels and `hard_clip 0.3` eight, so lower `gain` to compare. All three alias (fold harmonics back down) by design, and strong `color` can on bright material.

## A balance in five steps

1. Start with kick and bass, then harmony, lead and the rest.
2. Compare at the same loudness: an audition given `"compare":["before","after"]` (`phyzome audition FILE OUT.wav JSON`) matches two takes (`phyzome guide takes`).
3. Solo a part in an audition to fix it, then judge it in the mix.
4. Measure: `phyzome diagnose FILE MIX.wav` gives levels, five bands and the mono fold per window; to judge one layer, measure its stem (`phyzome guide measure`).
5. Check mono: a `check_mono` flag means left and right partly cancel in that window. Narrow the layer that causes it with `width` or `bass_mono_hz`.

Deeper: `phyzome guide space`, `phyzome guide bass`, `phyzome guide diagnose`.
