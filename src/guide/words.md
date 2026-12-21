# Words

Ordinary sound words (warm, soft, bright, dark, punchy, wide, close, distant, thick, thin, tight, loose) as first moves on real controls.

Try one move, measure the stem (`phyzome guide measure`) and ask the listener. For bass, check register first (`phyzome guide bass`).

## Warm and dark

- Try a small step down, for example from `tone 0.45` to `tone 0.40`. Stay within `tone 0–1` and preview with `phyzome diff FILE JSON`.
- Lower `tone`. On the patches `new` writes, four-note chords across `poly: key 45–67`: `tone 0.25` to `tone 0.55` raised `above_5000` up to seven to nine decibels on `poly`, eleven to thirteen on `velvet`; a smaller step moves less. On `pad`, `1500_5000` moves instead (`phyzome guide measure`).
- Lower CC1 (`automation`), which also brightens.
- `drive` depends on the voice: on `velvet` less of it took about two decibels off the top band, on `poly` under one, and on `round` it changed level, not colour.
- Darker space: a higher `room_damping`, a lower `delay_hz`.
- Drums: more `damping` took five to eight decibels off `above_5000` on every kit voice tested and shortens the hit; less `noise` did more on `rim` and `thump`, and on `tick` it depends on the key (`phyzome guide drums`).

Bright is the reverse: raise `tone`, CC1, `strike`, `noise`; less `damping`.

## Soft

- A slower front: raise `attack_ms` on synths so notes swell in.
- Lower `gain` for level. Velocity is mostly level too: from `vel 84` to `vel 64` every voice fell by about two and a half decibels, the top band by under one more.
- Drums: lower `strike` and a shorter `decay_ms`.

## Punchy

- Quick attacks: short `attack_ms` on synths, more `strike` on drums, accents (`X` and `accent`) where they matter.
- Little `space` on the punchy parts, and a kick and bass that do not start on top of each other (`phyzome guide bass`).

## Wide

- Only some voices are stereo by themselves (`phyzome guide voices`). On a mono voice such as `round`, `pluck` or the kit, `width` changes only its echoes, room and chorus.
- On a stereo voice, `width` above one widens it, up to `width 1.6`; reference `velvet: width 0.94–1.17`.
- `detune_cents` on `poly` and `velvet` spreads the oscillators; `chorus_send` adds moving copies.
- Pan parts apart rather than widening all; keep the kick and bass centred and check mono (`check_mono`, `phyzome guide diagnose`).

## Close and distant

- Close: less `space` and fewer sends, a little more `gain`, a brighter `tone`.
- Distant: more `space` or `room_send`, a longer `room_decay`, lower `gain`, a darker `tone`. Reference: `pad: space 0.17–0.77`, `velvet: room_decay 2.45–2.85`. Turning down the only stereo part narrows the mix: halving a `pad` beside a mono bass and hat raised the mix's `correlation` by about a tenth; more `space` did not.

## Thick and thin

- Thick: a lower register, the notes doubled an octave below on another layer, or `thickness` on `velvet` (reference `velvet: thickness 0.48–0.78`). On `poly` and `velvet` more `detune_cents` spreads the sound; on `round` it only adds beating in the upper octave, not weight.
- Thin: less of each, a higher register, or an EQ cut in the lows.

## Tight and loose

- Tight: shorter notes (`gate` in patterns), shorter `release_ms`, drums with more `damping` and a shorter `decay_ms`, little `space`, even velocities.
- Loose: velocity variation (`vary`), occasional omitted hits (`omit`), longer releases, more `space`; for notes off the beat, write their `beat` a little off the grid.

Deeper: `phyzome guide synths`, `phyzome guide drums`, `phyzome guide mixing`, `phyzome guide space`.
