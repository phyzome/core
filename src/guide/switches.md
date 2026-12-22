# Switches

Switch an effect of a layer off and keep its settings, or take it out.

`{"op":"effects","layer":"pad","off":["room"],"on":["delay"],"remove":["chorus"]}` takes any of the three.

- `off` keeps every setting, lane and gesture link of the effect, but the layer sounds as if they were not there. `on` brings it back.
- `remove` takes out its lanes and gesture links and sets its amounts to zero. The speed of an LFO and the times of an envelope stay. `undo` brings everything back.
- A change to an effect that is off is kept and not heard; the edit warns.

## The names

- Space: `space`, `delay`, `room`, `chorus`. `dry` belongs to none of them.
- Shape: `cuts` (`high_pass_hz`, `low_pass_hz`, `pass_resonance`), `eq`, `vowel`, `comp`, `color`, `crush`, `fold`, `hard_clip`, `duck`.
- Voice: `filter` (its own cutoff, resonance and mode; the voice's filter stays), `filter_env`, `free_env`, `lfo`, `lfo2`, `drive`, `noise` (`noise_level`).

A list on the layer holds them: `"off":["room"]`. `phyzome inspect FILE` shows it. PHYZOME 0.7.4 and earlier refuse a score that has one.

Deeper: `phyzome guide mixing`, `phyzome guide space`.
