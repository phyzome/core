# Endings

How a piece ends: the fixed tail, releases and echoes, and the ending `deliver` writes.

## The print's tail

`render` and `audition` print the score plus a fixed tail of four seconds (none when every layer is a dry audio layer), and fade the last quarter of a second to silence. Releases, echoes and rooms ring into that tail. Everything after the score's last beat belongs to the tail, not to the music: notes must end by the score's length.

## When the tail is too short

A long `release_ms`, a high `space`, a long `room_decay` or a high `delay_feedback` on the last notes can still be sounding when the fade arrives, and the fade cuts it.

1. Look at `tail_risk` in `render`'s response: one flag for the whole print, true when any stem was still at or above about −80 dBFS in its last two seconds (a very low level; many pieces with any room or echo set it). To see which stem, render with `PHYZOME_METERS=1`: stderr then has one JSON object whose `stems` give each stem's `last_2s_peak` and `fade_window_peak` (the last quarter of a second), as linear peaks.
2. Give the ending room: add empty beats with the `length` op, keeping the notes where they are, for example `{"op":"length","beats":72}` on a piece of sixty-four beats. The tail then starts later.
3. Or shorten what rings: lower `release_ms` on the last chord, close a send before the end with a lane, or lower `delay_feedback`.
4. Render again and compare the last seconds.

A flag is not proof of a cut, and no flag is not proof of silence: listen to the end.

## Musical endings

- Let the last chord hold: a long final note with a slow release is a way to end without a fade.
- Thin out before the end: drop the drums a bar or two early, then the bass, and let the harmony ring alone.
- End on a rest: a final hit followed by empty beats lets the room answer it.
- Close the room or echo sends after the last phrase if the tail should be dry.

## Endings in `deliver`

`deliver` writes exactly the seconds you ask for, from the start of the print, and replaces the tail with one of:

| Request | `ending` | What happens |
| --- | --- | --- |
| shorter than the print | `fade` | a straight fade to exactly zero over `fade_seconds` (one second by default) |
| shorter, with `fade_seconds` zero | `cut` | a hard cut |
| as long as the print | `print` | the print, with its own short fade |
| longer than the print | `padded` | the print, then digital silence |

The response's `ending` reports the peaks in the last second and the last tenth of a second, and `ends_at_zero`. Every delivery also carries `print_tail_audible`, the print's own `tail_risk`, whatever the ending. It concerns the file only when `print_tail_in_file` is true (`print` or `padded`): then the print's own fade may have cut an echo, which the silence exposes, and empty beats in the score are the better fix. With `fade` or `cut` the print's end is not in the file, so `print_tail_audible` true asks nothing of you; judge that ending by its peaks and `ends_at_zero`.

For a piece that must repeat, see `phyzome guide loops`.

Delivery meters the finished signal after its ending and applies level checks to that result.

Deeper: `phyzome guide delivery`, `phyzome guide space`; `phyzome schema deliver`.
