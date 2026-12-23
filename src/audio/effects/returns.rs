use super::{Line, RATE, Stereo, filter};
use crate::control::{Cursor, Param::*};
use std::f32::consts::{PI, TAU};

#[derive(Clone)]
pub(super) struct Sends {
    delay: Option<Delay>,
    room: Option<Room>,
    chorus: Option<Buffer>,
    /// Frames per beat at the base tempo, for a synced delay.
    beat: f64,
}

impl Sends {
    pub(super) fn new(controls: &Cursor) -> Self {
        Self {
            delay: controls.active(DelaySend).then(Delay::new),
            room: controls.active(RoomSend).then(Room::new),
            chorus: controls.active(ChorusSend).then(|| Buffer::new(1024)),
            beat: 0.,
        }
    }

    pub(super) fn at_tempo(self, beat: f64) -> Self {
        Self { beat, ..self }
    }

    // Parallel taps, not inserts: ride the write level, never the output
    // of the line. Keep advancing even while a send is closed.
    pub(super) fn add(&mut self, dry: Stereo, sum: &mut Stereo, c: &Cursor, frame: usize) {
        let mut add = |wet: Stereo, gain: f32| {
            sum[0] += gain * wet[0];
            sum[1] += gain * wet[1];
        };
        if let Some(delay) = &mut self.delay {
            let send = c.get(DelaySend).unwrap();
            let beats = c.get(DelaySyncBeats).unwrap_or(0.);
            let ms = if beats > 0. {
                // The lane rounded the beats: take back a time it moved off a
                // whole frame, or the line would blend two frames.
                let frames = f64::from(beats) * self.beat;
                let whole = frames.round();
                let frames = if (frames - whole).abs() < 0.01 {
                    whole
                } else {
                    frames
                };
                ((frames / (RATE / 1000) as f64) as f32).clamp(10., 1500.)
            } else {
                c.get(DelayMs).unwrap_or(375.)
            };
            let mut input = dry.map(|x| x * send);
            let ping_pong = c.get(PingPong).unwrap_or(0.);
            if ping_pong > 0. {
                // Toward the power sum on the left alone: the cross-fed line
                // then alternates, and a centred source keeps its echo energy.
                let both = (input[0] + input[1]) * std::f32::consts::FRAC_1_SQRT_2;
                input = [
                    input[0] + ping_pong * (both - input[0]),
                    input[1] * (1. - ping_pong),
                ];
            }
            let wet = delay.process(
                input,
                ms,
                c.get(DelayFeedback).unwrap_or(0.32),
                c.get(DelayHz).unwrap_or(6000.),
            );
            add(wet, 0.34 * c.get(DelayLevel).unwrap_or(1.));
        }
        if let Some(room) = &mut self.room {
            let send = c.get(RoomSend).unwrap();
            let wet = room.process(
                dry.map(|x| x * send),
                c.get(RoomDecay).unwrap_or(1.8),
                c.get(RoomDamping).unwrap_or(0.5),
            );
            add(wet, 0.27 * c.get(RoomLevel).unwrap_or(1.));
        }
        if let Some(chorus) = &mut self.chorus {
            let send = c.get(ChorusSend).unwrap();
            let [left, right] = sweep(frame);
            let wet = [chorus.read(1, left), chorus.read(0, right)];
            chorus.push(dry.map(|x| x * send));
            add(wet, 0.35);
        }
    }
}

/// How far back either side of a chorus reads, in frames. In f64: an f32 cannot
/// tell two neighbouring frames apart late in a long song.
pub(in crate::audio) fn sweep(frame: usize) -> Stereo {
    let t = frame as f64 / RATE as f64;
    [
        (640. + 88. * (2.61 * t).sin()) as f32,
        (797. + 110. * (2.07 * t).cos()) as f32,
    ]
}

#[derive(Clone)]
struct Buffer {
    data: Vec<Stereo>,
    head: usize,
}

impl Buffer {
    fn new(length: usize) -> Self {
        Self {
            data: vec![[0.; 2]; length],
            head: 0,
        }
    }

    fn read(&self, ch: usize, delay: f32) -> f32 {
        let len = self.data.len();
        let index = self.head + len - delay as usize;
        let x = self.data[index % len][ch];
        let y = self.data[(index - 1) % len][ch];
        x + (y - x) * delay.fract()
    }

    fn push(&mut self, input: Stereo) {
        self.data[self.head] = input;
        self.head = (self.head + 1) % self.data.len();
    }
}

#[derive(Clone)]
struct Delay {
    line: Buffer,
    low: Stereo,
    /// The low-pass coefficient, with the bits of the frequency it is for.
    alpha: Option<(u32, f32)>,
    tap: f32,
    next: f32,
    elapsed: usize,
}

impl Delay {
    fn new() -> Self {
        Self {
            line: Buffer::new(3 * RATE / 2 + 2),
            low: [0.; 2],
            alpha: None,
            tap: 0.,
            next: 0.,
            elapsed: 0,
        }
    }

    fn process(&mut self, input: Stereo, ms: f32, feedback: f32, hz: f32) -> Stereo {
        // Crossfade fixed taps instead of racing a moving head across the
        // buffer. A second request waits for this 20 ms ramp to finish.
        const RAMP: usize = RATE / 50;
        let target = ms * (RATE / 1000) as f32;
        if self.tap == 0. {
            self.tap = target;
        }
        if self.elapsed == 0 {
            self.next = target;
        }
        let t = self.elapsed as f32 / RAMP as f32;
        let blend = t * t * (3. - 2. * t);
        // Exact one-pole -3 dB point. Interpolation, crossfade and low-pass
        // are all convex: the cross-feedback path cannot gain above 0.85.
        let alpha = match self.alpha {
            Some((bits, alpha)) if bits == hz.to_bits() => alpha,
            _ => {
                let u = 1. - (TAU * hz / RATE as f32).cos();
                let alpha = (u * (u + 2.)).sqrt() - u;
                self.alpha = Some((hz.to_bits(), alpha));
                alpha
            }
        };
        for ch in 0..2 {
            let mut x = self.line.read(ch, self.tap);
            if self.next != self.tap {
                x += (self.line.read(ch, self.next) - x) * blend;
            }
            filter(&mut self.low[ch], x, alpha);
        }
        if self.next != self.tap {
            self.elapsed += 1;
            if self.elapsed == RAMP {
                self.tap = self.next;
                self.elapsed = 0;
            }
        }
        self.line.push([
            input[0] + self.low[1] * feedback,
            input[1] + self.low[0] * feedback,
        ]);
        self.low
    }
}

#[derive(Clone)]
struct Room {
    /// The bits of the decay and damping that `pair` and `gains` are for.
    set: Option<[u32; 2]>,
    /// The all-pass pair for the damping.
    pair: [f32; 2],
    /// Each line's loss.
    gains: [f32; 8],
    dampers: [f32; 8],
    lines: [Line; 8],
    bass: Stereo,
}

impl Room {
    fn new() -> Self {
        Self {
            set: None,
            pair: [0.; 2],
            gains: [0.; 8],
            dampers: [0.; 8],
            lines: [1301, 1553, 1759, 1987, 2203, 2557, 2917, 3301].map(Line::new),
            bass: [0.; 2],
        }
    }

    fn process(&mut self, mut input: Stereo, decay: f32, damping: f32) -> Stereo {
        for (x, bass) in input.iter_mut().zip(&mut self.bass) {
            filter(bass, *x, 0.012);
            *x -= *bass;
        }
        let taps: [f32; 8] = std::array::from_fn(|i| self.lines[i].tap());
        let common = 0.25 * taps.iter().sum::<f32>();
        // Orthogonal reflection; each line loses 60 dB per `decay` seconds
        // at DC. The normalized all-pass lattice preserves energy even as
        // damping moves. Averaging its output with the input gives a low-pass.
        let set = Some([decay.to_bits(), damping.to_bits()]);
        if self.set != set {
            self.set = set;
            let loss = -3. * std::f32::consts::LN_10 / (decay * RATE as f32);
            let hz = 18000. * (-4. * damping).exp2();
            let g = (PI * hz / RATE as f32).tan();
            let a = (1. - g) / (1. + g);
            self.pair = [a, (1. - a * a).sqrt()];
            for (gain, line) in self.gains.iter_mut().zip(&self.lines) {
                *gain = (loss * line.data.len() as f32).exp();
            }
        }
        let [a, b] = self.pair;
        // Eight lanes, each with the arithmetic of one line, in the same order.
        const FEED: [f32; 8] = [0.35, 0.35, -0.35, -0.35, 0.35, 0.35, -0.35, -0.35];
        let mut out = [0f32; 8];
        let input = [
            input[0], input[1], input[0], input[1], input[0], input[1], input[0], input[1],
        ];
        for i in 0..8 {
            let x = FEED[i] * input[i] + self.gains[i] * (taps[i] - common);
            let damper = self.dampers[i];
            out[i] = 0.5 * ((1. - a) * x + b * damper);
            let damper = b * x + a * damper;
            self.dampers[i] = if damper.abs() < 1e-20 { 0. } else { damper };
        }
        for (line, y) in self.lines.iter_mut().zip(out) {
            line.store(y);
        }
        let [p, q, r, s, t, u, v, w] = taps;
        [0.5 * (p + q - r + s), 0.5 * (t + u + v - w)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Settings that move, rest and come back, over a noisy input.
    fn ride(i: usize) -> (Stereo, f32) {
        let u = match i / 500 % 4 {
            0 => 0.25,
            1 => (i % 500) as f32 / 500.,
            2 => 0.75,
            _ => 0.25 + (i % 3) as f32 * 0.1,
        };
        let x = ((i * 7919) % 1000) as f32 / 500. - 1.;
        ([x, -0.3 * x], u)
    }

    #[test]
    fn kept_coefficients_are_those_worked_out_afresh() {
        let (mut kept, mut fresh) = (Room::new(), Room::new());
        let (mut line, mut fresh_line) = (Delay::new(), Delay::new());
        for i in 0..8000 {
            let (input, u) = ride(i);
            fresh.set = None;
            let out = kept.process(input, 0.2 + 4. * u, u);
            let same = fresh.process(input, 0.2 + 4. * u, u);
            assert_eq!(out.map(f32::to_bits), same.map(f32::to_bits), "room {i}");
            fresh_line.alpha = None;
            let out = line.process(input, 20., 0.4, 500. + 9000. * u);
            let same = fresh_line.process(input, 20., 0.4, 500. + 9000. * u);
            assert_eq!(out.map(f32::to_bits), same.map(f32::to_bits), "delay {i}");
        }
    }

    /// From one frame to the next the chorus moves by hardly more or less than
    /// the frame before, ten minutes in as at the start: no frame stands still.
    #[test]
    fn a_chorus_moves_as_smoothly_late_in_a_long_song() {
        for second in [0, 60, 257, 351, 599] {
            let start = second * RATE;
            let mut last = [None; 2];
            for frame in start..start + 5 * RATE {
                let (now, next) = (sweep(frame), sweep(frame + 1));
                for ch in 0..2 {
                    let step = next[ch] - now[ch];
                    let before = last[ch].replace(step).unwrap_or(step);
                    // An f32 near 900 holds a delay to 0.00006 of a frame.
                    assert!((step - before).abs() < 2.5e-4, "{frame}: {before} {step}");
                }
            }
        }
    }

    #[test]
    fn closed_sends_keep_old_taps_and_reject_new_input_in_parallel() {
        let render = |params: &[&str], second_hit: bool| {
            let mut layer = crate::testing::ensemble().layers.remove(0);
            layer.lanes = params
                .iter()
                .map(|name| {
                    serde_json::from_value(json!({"param": name, "points":[
                        {"beat":0, "value":1, "curve":"hold"},
                        {"beat":0.005, "value":0}
                    ]}))
                    .unwrap()
                })
                .collect();
            let mut c = Cursor::new(&layer, 24000.);
            let mut sends = Sends::new(&c);
            let mut wet = vec![[0.; 2]; RATE];
            for (i, sum) in wet.iter_mut().enumerate() {
                c.advance();
                let dry = if i == 0 || (second_hit && i == 400) {
                    [1., -0.3]
                } else {
                    [0.; 2]
                };
                sends.add(dry, sum, &c, i);
            }
            wet
        };
        let params = ["delay_send", "room_send", "chorus_send"];
        let mut total = vec![[0f32; 2]; RATE];
        for (name, first) in params.into_iter().zip([18000, 1301, 640]) {
            let one = render(&[name], false);
            let arrival = one.iter().position(|s| *s != [0.; 2]).unwrap();
            assert!(arrival.abs_diff(first) < 5, "{name}: {arrival}");
            assert!(one == render(&[name], true));
            for (sum, x) in total.iter_mut().flatten().zip(one.iter().flatten()) {
                *sum += x;
            }
        }
        assert!(total == render(&params, true));
    }

    #[test]
    fn delay_bandwidth_feedback_and_time_changes_are_bounded() {
        let impulse = |hz| {
            let mut delay = Delay::new();
            (0..1200)
                .map(|i| {
                    let x = if i == 0 { 1. } else { 0. };
                    delay.process([x, 0.], 10., 0.85, hz)
                })
                .collect::<Vec<_>>()
        };
        let bright = impulse(18000.);
        assert!(bright[480][0] > 0.7 && bright[960][1] > 0.4);
        assert!(impulse(200.)[480][0] < 0.03);

        let mut delay = Delay::new();
        let mut last = 0.;
        for i in 0..RATE * 3 {
            let x = (i as f32 * TAU * 80. / RATE as f32).sin();
            let ms = if (i / 1471).is_multiple_of(2) {
                10.
            } else {
                1500.
            };
            let wet = delay.process([x; 2], ms, 0., 18000.);
            assert!((wet[0] - last).abs() < 0.02);
            last = wet[0];
        }
        for i in 0..RATE * 4 {
            let x = if i < RATE * 2 { 1. } else { 0. };
            let t = (i % 809) as f32 / 809.;
            let ms = if i < RATE * 2 { 10. + 1490. * t } else { 10. };
            let wet = delay.process([x; 2], ms, 0.85, 200. + 17800. * t);
            assert!(wet.iter().all(|x| x.abs() < 6.67));
            if i == RATE * 4 - 1 {
                assert!(wet[0].abs() < 1e-8);
            }
        }
    }

    #[test]
    fn room_damps_treble_and_longest_decay_eventually_settles() {
        let energy = |decay, damping, seconds| {
            let mut room = Room::new();
            let mut blocks = vec![0f32; seconds];
            for i in 0..seconds * RATE {
                let x = if i == 0 { 1. } else { 0. };
                let wet = room.process([x; 2], decay, damping);
                for sample in wet {
                    assert!(sample.abs() < 0.4);
                    blocks[i / RATE] += sample * sample;
                }
            }
            blocks
        };
        let long = energy(8., 0., 10);
        assert!(long[4] > 1e-7 && long[9] < long[4] * 0.001);
        assert!(energy(0.2, 0., 2)[1] < 1e-12);
        assert!(energy(8., 1., 1)[0] < long[0] * 0.25);
        let mut room = Room::new();
        for i in 0..RATE {
            let t = (i % 384) as f32 / 192.;
            let t = (1. - t).abs();
            let out = room.process([t - 0.5, 0.5 - t], 0.2 + 7.8 * t, t);
            assert!(out.iter().all(|x| x.abs() < 4.));
        }
    }
}
