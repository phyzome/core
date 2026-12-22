//! LFO shapes (l1), the second LFO (l2) and the level and pan targets (l3).
//! An LFO's value is read back from the pitch of a lone sine, or from the
//! gain it puts on a sound, never from the code that makes it.
use super::osc::{VOICES, close, held, patch, paths, peak, perf, phrase, play, sum};
use super::*;
use crate::model::OscWave;

const SHAPES: [Wave; 5] = [
    Wave::Sine,
    Wave::Triangle,
    Wave::Square,
    Wave::SampleHold,
    Wave::SmoothRandom,
];

/// round's octave has faded out by key 108, leaving its sine.
fn sine_key(voice: &str) -> u8 {
    if voice == "round" { 108 } else { 84 }
}

/// A lone sine whose pitch the LFO moves, 45 cents to a unit.
fn pitched(voice: &str, key: u8, shape: Wave, hz: f64) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![note(0., 2000., key)];
    let synth = patch(&mut l);
    synth.osc_wave = OscWave::Sine;
    synth.drive = 0.;
    synth.detune_cents = 0.;
    synth.lfo_target = Target::Pitch;
    synth.lfo_wave = shape;
    synth.lfo_hz = hz;
    synth.lfo_depth = 1.;
    if synth.pwm.is_some() {
        synth.pwm = Some(0.);
    }
    l.performance = Some(Performance {
        drift: 0.,
        scoop: 0.,
        stack: if voice == "round" { 1. } else { 0. },
        ..Performance::default()
    });
    l.lanes = vec![held(Param::CutoffHz, 16000.), held(Param::Resonance, 0.)];
    l
}

/// The pitch of each cycle of the tone as `(frame, value)`, from its upward
/// zero crossings. Accurate to about 0.01 of a unit.
struct Read(Vec<(f64, f64)>);

impl Read {
    fn new(audio: &[Stereo], key: u8) -> Self {
        let base = f64::from(frequency(f32::from(key)));
        let mut last = None;
        let mut values = vec![];
        for (i, x) in audio.windows(2).enumerate() {
            let (a, b) = (f64::from(x[0][0]), f64::from(x[1][0]));
            if a < 0. && b >= 0. {
                let at = i as f64 + a / (a - b);
                if let Some(from) = last {
                    let cents = 1200. * f64::log2(RATE as f64 / (at - from) / base);
                    values.push(((from + at) / 2., cents / 45.));
                }
                last = Some(at);
            }
        }
        Self(values)
    }

    fn of(l: &Layer, frames: usize, seed: u64) -> Self {
        Self::new(&play(l, frames, seed), l.notes[0].key)
    }

    /// The mean value over a span of frames.
    fn over(&self, from: f64, to: f64) -> f64 {
        let first = self.0.partition_point(|x| x.0 < from);
        let x: Vec<_> = self.0[first..].iter().take_while(|x| x.0 < to).collect();
        assert!(!x.is_empty(), "no cycle of the tone in {from}..{to}");
        x.iter().map(|x| x.1).sum::<f64>() / x.len() as f64
    }

    /// The value at `at` cycles of an LFO of this rate.
    fn at(&self, hz: f64, at: f64) -> f64 {
        let period = RATE as f64 / hz;
        self.over((at - 0.02) * period, (at + 0.02) * period)
    }

    /// The level in the middle of each cycle.
    fn levels(&self, hz: f64, cycles: std::ops::Range<usize>) -> Vec<f64> {
        let period = RATE as f64 / hz;
        cycles
            .map(|k| self.over((k as f64 + 0.3) * period, (k as f64 + 0.7) * period))
            .collect()
    }
}

fn frames(hz: f64, cycles: f64) -> usize {
    (cycles * RATE as f64 / hz) as usize
}

fn near(a: &[f64], b: &[f64], tolerance: f64) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < tolerance)
}

/// Sequences that are not the same one: most cycles differ.
fn unlike(a: &[f64], b: &[f64]) -> bool {
    a.iter()
        .zip(b)
        .filter(|(a, b)| (*a - *b).abs() > 0.1)
        .count()
        > a.len() / 2
}

// 0.02 of a unit is under a cent: the reading's own error.
const SAME: f64 = 0.02;

#[test]
fn l1_sine_and_triangle_are_where_they_were() {
    for voice in VOICES {
        let key = sine_key(voice);
        for (shape, points) in [
            (Wave::Sine, [(1.25, 1.), (1.5, 0.), (1.75, -1.), (2., 0.)]),
            (
                Wave::Triangle,
                [(1.25, 0.), (1.5, 1.), (1.75, 0.), (2., -1.)],
            ),
        ] {
            let read = Read::of(&pitched(voice, key, shape, 2.), frames(2., 2.2), 42);
            for (at, want) in points {
                let x = read.at(2., at);
                // A triangle's tip is rounded by the reading's 40 ms window.
                assert!((x - want).abs() < 0.05, "{voice} {shape:?} {at}: {x}");
            }
        }
    }
}

#[test]
fn l1_square_is_high_for_the_first_half_and_low_for_the_second() {
    for voice in VOICES {
        for hz in [0.5, 3., 12.] {
            let l = pitched(voice, sine_key(voice), Wave::Square, hz);
            let read = Read::of(&l, frames(hz, 3.), 42);
            for cycle in 0..3 {
                for (at, want) in [(0.12, 1.), (0.38, 1.), (0.62, -1.), (0.88, -1.)] {
                    let x = read.at(hz, f64::from(cycle) + at);
                    assert!((x - want).abs() < SAME, "{voice} {hz} {cycle} {at}: {x}");
                }
            }
        }
    }
}

#[test]
fn l1_sample_hold_holds_a_new_level_each_cycle() {
    for voice in VOICES {
        for hz in [1.5, 12.] {
            let l = pitched(voice, sine_key(voice), Wave::SampleHold, hz);
            let read = Read::of(&l, frames(hz, 20.), 42);
            let levels = read.levels(hz, 0..19);
            for (k, &level) in levels.iter().enumerate() {
                for at in [0.15, 0.5, 0.85] {
                    let x = read.at(hz, k as f64 + at);
                    assert!((x - level).abs() < SAME, "{voice} {hz} cycle {k} {at}");
                }
                assert!(level.abs() < 1. + SAME, "{voice}: {level}");
            }
            let changes = levels.windows(2).filter(|x| (x[0] - x[1]).abs() > SAME);
            // Two equal draws in a row are possible; most are not.
            assert!(changes.count() >= 15, "{voice} {hz}: {levels:.2?}");
        }
    }
}

#[test]
fn l1_smooth_random_glides_from_level_to_level_without_corners() {
    for voice in VOICES {
        for hz in [1., 3.] {
            let l = pitched(voice, sine_key(voice), Wave::SmoothRandom, hz);
            let read = Read::of(&l, frames(hz, 30.), 42);
            let step = 0.02;
            let period = RATE as f64 / hz;
            let x: Vec<f64> = (10..1450)
                .map(|i| {
                    let at = f64::from(i) * step * period;
                    read.over(at - 0.5 * step * period, at + 0.5 * step * period)
                })
                .collect();
            let (low, high) = x
                .iter()
                .fold((0_f64, 0_f64), |a, &x| (a.0.min(x), a.1.max(x)));
            assert!(high - low > 1., "{voice} {hz}: barely moves");
            assert!(
                low > -1. - SAME && high < 1. + SAME,
                "{voice}: {low} {high}"
            );
            // A raised cosine between -1 and 1 reaches 3.1 units a cycle and
            // bends by 10 a cycle each cycle; a smoothstep 3 and 12. Room for
            // a cubic through neighbours. A straight-line glide turns by
            // several units a cycle at once.
            let slope: Vec<f64> = x.windows(2).map(|x| (x[1] - x[0]) / step).collect();
            let steepest = slope.iter().fold(0_f64, |a, x| a.max(x.abs()));
            assert!(steepest < 6., "{voice} {hz}: jumps, {steepest}");
            let bend = slope
                .windows(2)
                .fold(0_f64, |a, x| a.max((x[1] - x[0]).abs()));
            assert!(bend < 0.7, "{voice} {hz}: corner, {bend}");
            // One level per cycle: it cannot turn round more often than that,
            // and it does turn.
            let moving: Vec<_> = slope.iter().filter(|x| x.abs() > 0.2).collect();
            let turns = moving
                .windows(2)
                .filter(|x| x[0].signum() != x[1].signum())
                .count();
            assert!((8..=32).contains(&turns), "{voice} {hz}: {turns} turns");
        }
    }
}

#[test]
fn l1_a_jump_takes_about_3_ms_at_any_rate() {
    // A short tone period: 0.3 ms between readings. Jumps under a quarter
    // are too small to time.
    let key = 103;
    for voice in ["poly", "velvet"] {
        for shape in [Wave::Square, Wave::SampleHold] {
            for hz in [0.5, 3., 12.] {
                let read = Read::of(&pitched(voice, key, shape, hz), frames(hz, 9.), 42);
                let period = RATE as f64 / hz;
                let mut jumps = 0;
                let every = if shape == Wave::Square { 0.5 } else { 1. };
                let mut at = every;
                while at < 8. {
                    let edge = at * period;
                    let from = read.over(edge - 960., edge - 480.);
                    let to = read.over(edge + 480., edge + 960.);
                    at += every;
                    if (to - from).abs() < 0.25 {
                        continue;
                    }
                    jumps += 1;
                    let part = |x: f64| (x - from) / (to - from);
                    let window = read
                        .0
                        .iter()
                        .filter(|x| (x.0 - edge).abs() < 480.)
                        .collect::<Vec<_>>();
                    let done = window.iter().find(|x| part(x.1) > 0.9).unwrap().0;
                    let begun = window
                        .iter()
                        .rev()
                        .find(|x| x.0 < done && part(x.1) < 0.1)
                        .unwrap()
                        .0;
                    // 10 to 90 percent of a 3 ms ramp is 1.8 to 2.4 ms; a
                    // step reads as at most 0.6.
                    let ms = (done - begun) * 1000. / RATE as f64;
                    assert!((1. ..4.5).contains(&ms), "{voice} {shape:?} {hz}: {ms} ms");
                }
                assert!(jumps >= 2, "{voice} {shape:?} {hz}: {jumps} jumps seen");
            }
        }
    }
}

#[test]
fn l1_random_levels_follow_the_clock_not_the_note() {
    let hz = 8.;
    for voice in VOICES {
        for shape in [Wave::SampleHold, Wave::SmoothRandom] {
            let key = sine_key(voice);
            let mut l = pitched(voice, key, shape, hz);
            let first = Read::of(&l, frames(hz, 16.), 42);
            // Another key, starting 3.4 cycles in.
            l.notes = vec![note(1.7, 2000., key + 3)];
            let later = Read::of(&l, frames(hz, 16.), 42);
            for i in 0..100 {
                // Never within a jump of the next cycle.
                let at = 4.25 + 0.1 * f64::from(i);
                let (a, b) = (first.at(hz, at), later.at(hz, at));
                assert!((a - b).abs() < 2. * SAME, "{voice} {shape:?} {at}: {a} {b}");
            }
            assert!(unlike(&first.levels(hz, 0..8), &first.levels(hz, 8..16)));
        }
    }
}

#[test]
fn l1_a_render_repeats_and_both_paths_agree() {
    for voice in VOICES {
        for target in [Target::Filter, Target::Pitch] {
            let mut l = phrase(voice);
            patch(&mut l).lfo_target = target;
            patch(&mut l).lfo_hz = 12.;
            patch(&mut l).lfo_depth = 1.;
            let mut seen = vec![];
            for shape in SHAPES {
                patch(&mut l).lfo_wave = shape;
                let [(_, plain), (_, scheduled)] = paths(&l);
                let audio = dry(&plain);
                assert!(audio == dry(&plain), "{voice} {shape:?}: not repeatable");
                assert!(audio == dry(&scheduled), "{voice} {shape:?}: paths differ");
                assert!(!seen.contains(&audio), "{voice} {shape:?} {target:?}: idle");
                seen.push(audio);
            }
            patch(&mut l).lfo_depth = 0.;
            let still = dry(&l);
            assert!(!seen.contains(&still), "{voice}: a shape does nothing");
            // Depth 0 is silent whatever the shape, so no note draws anew.
            for shape in SHAPES {
                patch(&mut l).lfo_wave = shape;
                assert!(dry(&l) == still, "{voice} {shape:?}: depth 0");
            }
        }
    }
}

#[test]
fn l1_layers_with_other_seeds_get_other_levels() {
    let hz = 12.;
    for voice in VOICES {
        for shape in [Wave::SampleHold, Wave::SmoothRandom] {
            let mut l = pitched(voice, sine_key(voice), shape, hz);
            let levels = |seed| Read::of(&l, frames(hz, 24.), seed).levels(hz, 0..23);
            assert!(unlike(&levels(42), &levels(43)), "{voice} {shape:?}: seed");
            assert!(unlike(&levels(1), &levels(2)), "{voice} {shape:?}: seed");

            // Two layers of one song, whole, effects and all.
            l.space = 0.;
            l.pan = 0.;
            l.notes = vec![note(0., 8., sine_key(voice))];
            let mut whole = |id: &str| {
                l.id = id.into();
                let audio = crate::audio::layer_audio(&l, frames(hz, 24.), BEAT as f64, 7).0;
                Read::new(&audio, sine_key(voice)).levels(hz, 0..23)
            };
            let (a, b) = (whole("one"), whole("two"));
            assert!(unlike(&a, &b), "{voice} {shape:?}: layers {a:.2?}");
        }
    }
}

#[test]
fn l1_random_levels_spread_evenly_over_the_range() {
    let hz = 12.;
    let l = pitched("poly", 84, Wave::SampleHold, hz);
    for seed in [42, 7] {
        let levels = Read::of(&l, frames(hz, 401.), seed).levels(hz, 0..400);
        let mean = levels.iter().sum::<f64>() / 400.;
        // 400 even draws: the mean is within 0.09 and each quarter within 7%
        // of 25% three times in a thousand or less often.
        assert!(mean.abs() < 0.12, "seed {seed}: mean {mean}");
        for quarter in 0..4 {
            let from = -1. + 0.5 * f64::from(quarter);
            let count = levels
                .iter()
                .filter(|&&x| x >= from && x < from + 0.5)
                .count();
            assert!((68..=132).contains(&count), "seed {seed} {from}: {count}");
        }
        assert!(levels.iter().any(|&x| x > 0.9) && levels.iter().any(|&x| x < -0.9));
    }
    let l = pitched("poly", 84, Wave::SmoothRandom, hz);
    let read = Read::of(&l, frames(hz, 101.), 42);
    let x: Vec<_> = read.0.iter().map(|x| x.1).collect();
    assert!(x.iter().any(|&x| x > 0.8) && x.iter().any(|&x| x < -0.8));
    let mean = x.iter().sum::<f64>() / x.len() as f64;
    assert!(mean.abs() < 0.2, "{mean}");
}

#[test]
fn l1_a_moving_rate_keeps_the_sequence_one_level_a_cycle() {
    for voice in VOICES {
        for shape in [Wave::SampleHold, Wave::SmoothRandom] {
            let mut l = pitched(voice, sine_key(voice), shape, 10.);
            let total = frames(10., 25.);
            let fixed = Read::of(&l, total, 42);
            let levels = fixed.levels(10., 0..24);
            assert!(
                unlike(&levels[..12], &levels[12..]),
                "{voice} {shape:?}: flat"
            );
            // A lane at the set rate is that rate.
            let mut steady = l.clone();
            steady.lanes.push(held(Param::LfoHz, 10.));
            let laned = Read::of(&steady, total, 42);
            assert!(near(
                &laned.levels(10., 0..24),
                &fixed.levels(10., 0..24),
                SAME
            ));

            // From 4 to 12 Hz: find where each cycle falls.
            let mut rate = lane(Param::LfoHz, 4., 12.);
            rate.points[0].curve = Curve::Linear;
            rate.points[1] = Point {
                beat: 8.,
                value: 12.,
                curve: Curve::Linear,
                c1: None,
                c2: None,
            };
            l.lanes.push(rate);
            let total = 3 * RATE;
            let moving = Read::of(&l, total, 42);
            let mut cursor = Cursor::new(&l, BEAT as f64);
            let mut phase = 0_f64;
            let cycle: Vec<f64> = (0..total)
                .map(|_| {
                    cursor.advance();
                    let now = phase;
                    phase += f64::from(cursor.get(Param::LfoHz).unwrap()) / RATE as f64;
                    now
                })
                .collect();
            let frame = |at: f64| cycle.partition_point(|&x| x < at) as f64;
            let cycles = phase as usize;
            assert!(cycles >= 19, "{cycles}");
            for k in 0..cycles.min(24) {
                for at in [0.3, 0.5, 0.7] {
                    let at = k as f64 + at;
                    let x = moving.over(frame(at - 0.03), frame(at + 0.03));
                    let want = fixed.at(10., at);
                    // A smooth glide crosses the reading window at 3 a cycle.
                    assert!(
                        (x - want).abs() < 0.08,
                        "{voice} {shape:?} {at}: {x} {want}"
                    );
                }
            }

            // Cycles are counted through a rest.
            let whole = play(&l, total, 42);
            l.notes = vec![
                note(0., 0.5, sine_key(voice)),
                note(8., 2000., sine_key(voice)),
            ];
            let broken = play(&l, total, 42);
            let [a, b] = [whole, broken].map(|x| Read::new(&x[100_000..], sine_key(voice)));
            for i in 1..40 {
                let at = f64::from(i) * 1000.;
                let (x, y) = (a.over(at, at + 500.), b.over(at, at + 500.));
                assert!((x - y).abs() < 2. * SAME, "{voice} {shape:?} rest: {x} {y}");
            }
        }
    }
}

#[test]
fn l1_every_shape_is_bounded_at_the_extremes() {
    for voice in VOICES {
        for shape in SHAPES {
            for target in [Target::Filter, Target::Pitch] {
                let mut l = phrase(voice);
                l.notes.extend([note(0., 1.4, 0), note(0., 1.4, 127)]);
                let synth = patch(&mut l);
                synth.lfo_wave = shape;
                synth.lfo_target = target;
                synth.lfo_depth = 1.;
                synth.lfo_hz = 12.;
                synth.drive = 1.;
                l.lanes = vec![
                    lane(Param::LfoHz, 0.01, 12.),
                    held(Param::Resonance, 1.),
                    lane(Param::CutoffHz, 35., 16000.),
                ];
                let audio = dry(&l);
                assert!(
                    peak(&audio) > 0.001 && peak(&audio) < 8.,
                    "{voice} {shape:?}"
                );
                patch(&mut l).lfo_depth = 0.;
                assert!(audio != dry(&l), "{voice} {shape:?} {target:?}: idle");
            }
        }
    }
}

// The second LFO.

fn second(l: &mut Layer, target: Target, shape: Wave, hz: f64, depth: f64) {
    let synth = patch(l);
    synth.lfo2_target = target;
    synth.lfo2_wave = shape;
    synth.lfo2_hz = hz;
    synth.lfo2_depth = depth;
}

fn first(l: &mut Layer, target: Target, shape: Wave, hz: f64, depth: f64) {
    let synth = patch(l);
    synth.lfo_target = target;
    synth.lfo_wave = shape;
    synth.lfo_hz = hz;
    synth.lfo_depth = depth;
}

#[test]
fn l2_at_depth_0_it_changes_nothing() {
    for voice in VOICES {
        let l = phrase(voice);
        let expected = dry(&l);
        for (target, shape) in [
            (Target::Pitch, Wave::Square),
            (Target::Filter, Wave::SampleHold),
            (Target::Level, Wave::Sine),
            (Target::Pan, Wave::SmoothRandom),
        ] {
            let mut idle = l.clone();
            second(&mut idle, target, shape, 9., 0.);
            for (path, idle) in paths(&idle) {
                assert!(dry(&idle) == expected, "{voice} {target:?} {path}");
            }
        }
    }
}

#[test]
fn l2_alone_it_is_the_first_lfo() {
    for voice in VOICES {
        for target in [Target::Filter, Target::Pitch] {
            for shape in [Wave::Sine, Wave::Triangle, Wave::Square] {
                let mut one = phrase(voice);
                first(&mut one, target, shape, 5., 0.8);
                let mut two = phrase(voice);
                first(&mut two, Target::Filter, Wave::Sine, 0.3, 0.);
                second(&mut two, target, shape, 5., 0.8);
                let expected = dry(&one);
                let mut none = one.clone();
                patch(&mut none).lfo_depth = 0.;
                assert!(expected != dry(&none), "{voice} {target:?} {shape:?}: idle");
                for (path, two) in paths(&two) {
                    assert!(dry(&two) == expected, "{voice} {target:?} {shape:?} {path}");
                }
            }
        }
    }
}

#[test]
fn l2_it_has_its_own_rate_and_random_levels() {
    for voice in VOICES {
        let key = sine_key(voice);
        let mut l = pitched(voice, key, Wave::Sine, 10.);
        patch(&mut l).lfo_depth = 0.;
        second(&mut l, Target::Pitch, Wave::Square, 3., 1.);
        let read = Read::of(&l, frames(3., 3.), 42);
        for (at, want) in [(0.25, 1.), (0.75, -1.), (2.25, 1.), (2.75, -1.)] {
            assert!((read.at(3., at) - want).abs() < SAME, "{voice} {at}");
        }
        for shape in [Wave::SampleHold, Wave::SmoothRandom] {
            let hz = 12.;
            let levels = |lfo: usize, seed| {
                let mut l = pitched(voice, key, shape, hz);
                if lfo == 2 {
                    patch(&mut l).lfo_depth = 0.;
                    second(&mut l, Target::Pitch, shape, hz, 1.);
                }
                Read::of(&l, frames(hz, 24.), seed).levels(hz, 0..23)
            };
            assert!(unlike(&levels(1, 42), &levels(2, 42)), "{voice} {shape:?}");
            assert!(unlike(&levels(2, 42), &levels(2, 43)), "{voice} {shape:?}");
            assert!(near(&levels(2, 42), &levels(2, 42), 1e-9));
        }
    }
}

#[test]
fn l2_two_on_pitch_add_in_cents_whichever_is_which() {
    for voice in VOICES {
        let key = sine_key(voice);
        let mut l = pitched(voice, key, Wave::Square, 2.);
        patch(&mut l).lfo_depth = 0.6;
        second(&mut l, Target::Pitch, Wave::Square, 5., 0.3);
        let audio = play(&l, RATE, 42);
        let read = Read::new(&audio, key);
        let square = |hz: f64, frame: f64| {
            if (frame * hz / RATE as f64).fract() < 0.5 {
                1.
            } else {
                -1.
            }
        };
        // Between the jumps of both: every 0.1 s of the first second.
        // 2 Hz also jumps inside the third and eighth.
        for i in [0, 1, 3, 4, 5, 6, 8, 9] {
            let at = f64::from(i) * 4800. + 2400.;
            let want = 0.6 * square(2., at) + 0.3 * square(5., at);
            let x = read.over(at - 1000., at + 1000.);
            assert!((x - want).abs() < SAME, "{voice} {at}: {x} wants {want}");
        }
        let mut swapped = pitched(voice, key, Wave::Square, 5.);
        patch(&mut swapped).lfo_depth = 0.3;
        second(&mut swapped, Target::Pitch, Wave::Square, 2., 0.6);
        // Only the order of f32 operations may differ.
        close(&play(&swapped, RATE, 42), &audio, 1e-2, voice);
    }
}

#[test]
fn l2_two_on_the_filter_add_in_octaves() {
    for voice in VOICES {
        for shape in [Wave::Sine, Wave::Square] {
            let mut l = phrase(voice);
            first(&mut l, Target::Filter, shape, 5., 0.5);
            second(&mut l, Target::Filter, shape, 5., 0.4);
            for (path, both) in paths(&l) {
                let mut one = both.clone();
                first(&mut one, Target::Filter, shape, 5., 0.9);
                second(&mut one, Target::Filter, shape, 5., 0.);
                let what = format!("{voice} {shape:?} {path}");
                let expected = dry(&one);
                close(&dry(&both), &expected, 1e-4, &what);
                patch(&mut one).lfo_depth = 0.5;
                assert!(dry(&one) != expected, "{what}: idle");
            }
        }
        let mut l = phrase(voice);
        first(&mut l, Target::Filter, Wave::Sine, 5., 0.5);
        second(&mut l, Target::Filter, Wave::Triangle, 3., 0.8);
        let a = dry(&l);
        first(&mut l, Target::Filter, Wave::Triangle, 3., 0.8);
        second(&mut l, Target::Filter, Wave::Sine, 5., 0.5);
        close(&dry(&l), &a, 1e-4, voice);
    }
}

#[test]
fn l2_different_targets_leave_each_other_alone() {
    for voice in VOICES {
        let key = sine_key(voice);
        for pitch_first in [true, false] {
            let mut l = pitched(voice, key, Wave::Square, 3.);
            // Low enough for the filter LFO to be heard in the level.
            l.lanes = vec![held(Param::CutoffHz, 3000.), held(Param::Resonance, 0.)];
            if pitch_first {
                second(&mut l, Target::Filter, Wave::Square, 7., 1.);
            } else {
                patch(&mut l).lfo_depth = 0.;
                first(&mut l, Target::Filter, Wave::Square, 7., 1.);
                second(&mut l, Target::Pitch, Wave::Square, 3., 1.);
            }
            let audio = play(&l, RATE, 42);
            let read = Read::new(&audio, key);
            for (at, want) in [(1.25, 1.), (1.75, -1.)] {
                let x = read.at(3., at);
                assert!((x - want).abs() < 0.05, "{voice} {pitch_first}: {x}");
            }
            if pitch_first {
                patch(&mut l).lfo2_depth = 0.;
            } else {
                patch(&mut l).lfo_depth = 0.;
            }
            assert!(audio != play(&l, RATE, 42), "{voice}: filter LFO is idle");
        }
    }
}

#[test]
fn l2_the_lfo_lanes_move_only_the_first() {
    for voice in VOICES {
        for target in [Target::Filter, Target::Pitch] {
            let mut l = phrase(voice);
            first(&mut l, Target::Filter, Wave::Sine, 4., 0.);
            second(&mut l, target, Wave::Triangle, 6., 0.8);
            perf(&mut l);
            let expected = dry(&l);
            let mut still = l.clone();
            patch(&mut still).lfo2_depth = 0.;
            assert!(expected != dry(&still), "{voice} {target:?}: idle");
            let what = format!("{voice} {target:?}");
            let mut rate = l.clone();
            rate.lanes = vec![lane(Param::LfoHz, 0.5, 12.)];
            assert!(dry(&rate) == expected, "{what}: lfo_hz lane");
            let mut depth = l.clone();
            depth.lanes = vec![held(Param::LfoDepth, 0.)];
            assert!(dry(&depth) == expected, "{what}: lfo_depth lane");
            // And they still move the first beside it.
            depth.lanes = vec![held(Param::LfoDepth, 1.)];
            assert!(dry(&depth) != expected, "{what}: the first is deaf");
        }
    }
}

#[test]
fn l2_overlaps_add_and_extremes_stay_bounded() {
    for voice in VOICES {
        let mut l = layer(voice);
        first(&mut l, Target::Pitch, Wave::SampleHold, 12., 1.);
        second(&mut l, Target::Filter, Wave::SmoothRandom, 11., 1.);
        for (path, mut l) in paths(&l) {
            let (a_note, b_note) = (note(0., 1., 43), note(0.25, 0.5, 79));
            l.notes = vec![a_note];
            let a = dry(&l);
            l.notes = vec![b_note];
            let b = dry(&l);
            l.notes = vec![a_note, b_note];
            close(&dry(&l), &sum(&a, &b), 1e-6, &format!("{voice} {path}"));
            patch(&mut l).lfo2_depth = 0.;
            assert!(dry(&l) != sum(&a, &b), "{voice} {path}: idle");
        }
        for target in [Target::Filter, Target::Pitch] {
            let mut l = phrase(voice);
            l.notes.extend([note(0., 1.4, 0), note(0., 1.4, 127)]);
            first(&mut l, target, Wave::Square, 12., 1.);
            second(&mut l, target, Wave::SampleHold, 12., 1.);
            patch(&mut l).drive = 1.;
            l.lanes = vec![
                held(Param::Resonance, 1.),
                lane(Param::CutoffHz, 35., 16000.),
                lane(Param::PitchSemitones, -12., 12.),
            ];
            let audio = dry(&l);
            assert!(
                peak(&audio) > 0.001 && peak(&audio) < 8.,
                "{voice} {target:?}"
            );
            patch(&mut l).lfo2_depth = 0.;
            assert!(audio != dry(&l), "{voice} {target:?}: idle");
        }
    }
}

// Level and pan.

const LONG: usize = 48_000;

fn note_of(voice: &str, key: u8) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![note(0., 1000., key)];
    patch(&mut l).lfo_depth = 0.;
    l
}

fn aimed(l: &Layer, target: Target, shape: Wave, hz: f64, depth: f64) -> Layer {
    let mut l = l.clone();
    first(&mut l, target, shape, hz, depth);
    l
}

/// `audio` against `plain` with a gain on each side, frame by frame.
fn scaled(audio: &[Stereo], plain: &[Stereo], gain: impl Fn(usize) -> [f64; 2], what: &str) {
    let scale = peak(plain);
    assert!(scale > 0.001, "{what}: silent reference");
    for (i, (x, y)) in audio.iter().zip(plain).enumerate() {
        let g = gain(i);
        for ch in 0..2 {
            let want = f64::from(y[ch]) * g[ch];
            // f32 rounding of one multiplication, with room.
            assert!(
                (f64::from(x[ch]) - want).abs() < 2e-5 * f64::from(scale),
                "{what}: frame {i} channel {ch}: {} wants {want}",
                x[ch]
            );
        }
    }
}

/// The frames of a 2 Hz square LFO clear of its jumps, and whether it is high.
fn plateaus() -> [(std::ops::Range<usize>, bool); 4] {
    [
        (500..11_800, true),
        (12_500..23_800, false),
        (24_500..35_800, true),
        (36_500..47_800, false),
    ]
}

/// `pan`'s own law, made 1 at the centre.
fn law(pan: f64) -> [f64; 2] {
    let angle = (1. + pan) * std::f64::consts::FRAC_PI_4;
    let unit = std::f64::consts::SQRT_2;
    [unit * angle.cos(), unit * angle.sin()]
}

fn square_gains(l: &Layer, target: Target, depth: f64, what: &str) {
    let plain = play(&aimed(l, target, Wave::Square, 2., 0.), LONG, 42);
    let audio = play(&aimed(l, target, Wave::Square, 2., depth), LONG, 42);
    for (span, high) in plateaus() {
        let gain = match (target, high) {
            (Target::Level, true) => [1., 1.],
            (Target::Level, false) => [1. - depth; 2],
            (_, true) => law(depth),
            (_, false) => law(-depth),
        };
        let what = format!("{what} {target:?} depth {depth} high {high}");
        scaled(&audio[span.clone()], &plain[span], |_| gain, &what);
    }
}

#[test]
fn l3_level_is_1_at_the_top_and_1_minus_depth_at_the_bottom() {
    for voice in VOICES {
        for key in [33, 60, 96] {
            for depth in [0.25, 0.7, 1.] {
                for (path, l) in paths(&note_of(voice, key)) {
                    let what = format!("{voice} key {key} {path}");
                    square_gains(&l, Target::Level, depth, &what);
                }
            }
        }
    }
}

#[test]
fn l3_pan_moves_by_the_pan_law_and_reaches_each_side_at_depth_1() {
    for voice in VOICES {
        for key in [33, 60, 96] {
            for depth in [0.3, 1.] {
                for (path, mut l) in paths(&note_of(voice, key)) {
                    l.pan = 0.;
                    let what = format!("{voice} key {key} {path}");
                    square_gains(&l, Target::Pan, depth, &what);
                }
            }
        }
    }
}

/// Gain read sample by sample, where the sound is strong enough to tell.
fn gains(audio: &[Stereo], plain: &[Stereo], channel: usize) -> Vec<(usize, f64)> {
    let strong = 0.2 * peak(plain);
    audio
        .iter()
        .zip(plain)
        .enumerate()
        .filter(|(_, (_, y))| y[channel].abs() > strong)
        .map(|(i, (x, y))| (i, f64::from(x[channel] / y[channel])))
        .collect()
}

#[test]
fn l3_a_sine_carries_level_and_pan_smoothly_between_the_ends() {
    for voice in VOICES {
        let mut l = note_of(voice, 96);
        l.pan = 0.;
        for target in [Target::Level, Target::Pan] {
            let plain = play(&aimed(&l, target, Wave::Sine, 2., 0.), LONG, 42);
            let audio = play(&aimed(&l, target, Wave::Sine, 2., 0.8), LONG, 42);
            let read = gains(&audio, &plain, 1);
            let at = |cycles: f64| {
                let frame = (cycles * 24_000.) as usize;
                let i = read.partition_point(|x| x.0 < frame);
                read[i].1
            };
            // Right channel: top, middle, bottom, middle.
            let [top, down, bottom, up] = [1.25, 1.5, 1.75, 1.999].map(at);
            let what = format!("{voice} {target:?}: {top} {down} {bottom} {up}");
            if target == Target::Level {
                assert!((top - 1.).abs() < 0.01, "{what}");
                assert!((bottom - 0.2).abs() < 0.01, "{what}");
                assert!(down > bottom + 0.1 && down < top - 0.1, "{what}");
                assert!((down - up).abs() < 0.02, "{what}");
            } else {
                assert!((top - law(0.8)[1]).abs() < 0.01, "{what}");
                assert!((bottom - law(-0.8)[1]).abs() < 0.01, "{what}");
                // No change at centre.
                assert!((down - 1.).abs() < 0.02 && (up - 1.).abs() < 0.02, "{what}");
            }
            let span = if target == Target::Level { 0.8 } else { 1.4 };
            for x in read.windows(2).filter(|x| x[1].0 > 2400) {
                // Half a cycle is 12000 frames: a sine covers the span at
                // most pi/2 times faster than a straight line.
                let most = 2. * span / 12_000. * (x[1].0 - x[0].0) as f64;
                assert!((x[1].1 - x[0].1).abs() < most + 1e-4, "{what}: {x:?}");
            }
        }
    }
}

#[test]
fn l3_level_is_never_above_the_unmodulated_sound() {
    for voice in VOICES {
        let mut l = phrase(voice);
        patch(&mut l).drive = 1.;
        for shape in SHAPES {
            for depth in [0.4, 1.] {
                let plain = dry(&aimed(&l, Target::Level, shape, 11., 0.));
                let under = aimed(&l, Target::Level, shape, 11., depth);
                for (path, under) in paths(&under) {
                    let audio = dry(&under);
                    let what = format!("{voice} {shape:?} {depth} {path}");
                    assert!(audio != plain, "{what}: idle");
                    assert!(peak(&audio) > 0.001, "{what}: silent");
                    for (x, y) in audio.iter().flatten().zip(plain.iter().flatten()) {
                        assert!(x.abs() <= y.abs() * 1.000_001 + 1e-7, "{what}: {x} {y}");
                    }
                }
            }
        }
    }
}

#[test]
fn l3_the_jumps_of_level_take_about_3_ms() {
    for voice in VOICES {
        for shape in [Wave::Square, Wave::SampleHold] {
            for hz in [2., 12.] {
                let l = note_of(voice, 96);
                let plain = play(&aimed(&l, Target::Level, shape, hz, 0.), LONG, 42);
                let audio = play(&aimed(&l, Target::Level, shape, hz, 1.), LONG, 42);
                assert!(audio != plain, "{voice} {shape:?}: idle");
                let read = gains(&audio, &plain, 0);
                // Past the attack, no faster than 3 ms allows: 144 frames for
                // the whole range, with half as much again for a curve.
                for x in read.windows(2).filter(|x| x[0].0 > 500) {
                    let most = 1.6 * (x[1].0 - x[0].0) as f64 / 144.;
                    assert!(
                        (x[1].1 - x[0].1).abs() < most.max(1e-3),
                        "{voice} {shape:?} {hz}: {x:?}"
                    );
                }
                if shape == Wave::Square {
                    // And no slower: each half is settled 6 ms after its start.
                    let half = (RATE as f64 / hz / 2.) as usize;
                    for &(i, g) in read.iter().filter(|x| x.0 % half > 288) {
                        let want = if (i / half).is_multiple_of(2) { 1. } else { 0. };
                        if i % half < half - 144 {
                            assert!((g - want).abs() < 0.02, "{voice} {hz} {i}: {g}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn l3_overlapping_notes_and_other_notes_are_left_alone() {
    for voice in VOICES {
        for target in [Target::Level, Target::Pan] {
            let l = aimed(&layer(voice), target, Wave::Sine, 7., 1.);
            for (path, mut l) in paths(&l) {
                let notes = [note(0., 1., 43), note(0.25, 0.5, 79), note(0.25, 1., 55)];
                let mut expected = vec![[0.; 2]; FRAMES];
                for n in notes {
                    l.notes = vec![n];
                    expected = sum(&expected, &dry(&l));
                }
                l.notes = notes.to_vec();
                let what = format!("{voice} {target:?} {path}");
                close(&dry(&l), &expected, 1e-5, &what);
                patch(&mut l).lfo_depth = 0.;
                assert!(dry(&l) != expected, "{what}: idle");
            }
        }
    }
}

#[test]
fn l3_with_the_operator_and_the_gear_in_use() {
    for voice in VOICES {
        let mut l = note_of(voice, 60);
        l.pan = 0.;
        l.lanes = vec![held(Param::FmIndex, 0.7)];
        let performance = perf(&mut l);
        performance.gear_mix = 0.5;
        performance.gear_num = 7;
        performance.gear_den = 3;
        for target in [Target::Level, Target::Pan] {
            square_gains(&l, target, 1., &format!("{voice} operator and gear"));
            let mut chord = aimed(&l, target, Wave::Square, 2., 1.);
            let (a_note, b_note) = (note(0., 4., 48), note(0.5, 4., 67));
            chord.notes = vec![a_note];
            let a = play(&chord, LONG, 42);
            chord.notes = vec![b_note];
            let b = play(&chord, LONG, 42);
            chord.notes = vec![a_note, b_note];
            close(&play(&chord, LONG, 42), &sum(&a, &b), 1e-5, voice);
        }
    }
}

/// The layer as a render makes it, effects and bed included. A bed ends where
/// the instrument tail begins, so there is room for both.
fn whole(l: &Layer) -> Vec<Stereo> {
    crate::audio::layer_audio(l, LONG + 5 * RATE, BEAT as f64, 7).0
}

#[test]
fn l3_it_comes_before_the_effects() {
    for voice in VOICES {
        // One note in the high half, its echoes and tail in the low half.
        let mut l = note_of(voice, 72);
        l.notes = vec![note(0., 0.5, 72)];
        patch(&mut l).release_ms = 5.;
        l.space = 0.8;
        // Twice a second: high 0..12000, low 12000..24000.
        let l = aimed(&l, Target::Level, Wave::Square, 2., 1.);
        let audio = whole(&l);
        let mut dead = l.clone();
        dead.space = 0.;
        let without = whole(&dead);
        let tail = peak(&audio[13_000..23_000]);
        assert!(tail > 2e-4, "{voice}: the echoes were turned down, {tail}");
        assert!(peak(&without[13_000..23_000]) < 5e-5, "{voice}");
        // A note in the low half is turned down itself.
        dead.notes = vec![note(1., 0.5, 72)];
        assert!(peak(&whole(&dead)[13_000..18_000]) < 5e-5, "{voice}: idle");
        patch(&mut dead).lfo_depth = 0.;
        assert!(peak(&whole(&dead)[13_000..18_000]) > 0.01, "{voice}");
    }
}

#[test]
fn l3_the_noise_bed_is_untouched() {
    for voice in VOICES {
        for target in [Target::Level, Target::Pan] {
            let mut l = note_of(voice, 60);
            l.space = 0.;
            let l = aimed(&l, target, Wave::Square, 2., 1.);
            let mut bed = l.clone();
            bed.continuous = Some(
                serde_json::from_value(serde_json::json!({"color":"white","seed":5})).unwrap(),
            );
            let mut alone = bed.clone();
            alone.notes.clear();
            let noise = whole(&alone);
            assert!(peak(&noise) > 0.001, "{voice}: no bed");
            // Every effect in use here is linear, so the parts add.
            let expected = sum(&whole(&l), &noise);
            close(
                &whole(&bed),
                &expected,
                1e-4,
                &format!("{voice} {target:?}"),
            );
            let mut still = l.clone();
            patch(&mut still).lfo_depth = 0.;
            assert!(whole(&still) != whole(&l), "{voice} {target:?}: idle");
        }
    }
}

#[test]
fn l3_two_lfos_multiply_levels_and_add_positions() {
    for voice in VOICES {
        let mut l = note_of(voice, 60);
        l.pan = 0.;
        for (path, l) in paths(&l) {
            let plain = play(&l, LONG, 42);
            let both = |one: Target, a: f64, two: Target, b: f64| {
                let mut l = aimed(&l, one, Wave::Square, 2., a);
                second(&mut l, two, Wave::Square, 4., b);
                play(&l, LONG, 42)
            };
            // lfo2 at 4 Hz: high in the first quarter second of each half.
            let spans = [
                (500, 5_800),
                (6_500, 11_800),
                (12_500, 17_800),
                (18_500, 23_800),
            ];
            let signs = [(1., 1.), (1., -1.), (-1., 1.), (-1., -1.)];
            let level = both(Target::Level, 0.5, Target::Level, 0.4);
            let pan = both(Target::Pan, 0.5, Target::Pan, 0.3);
            let mixed = both(Target::Level, 0.5, Target::Pan, 0.6);
            let other = both(Target::Pan, 0.5, Target::Level, 0.6);
            for ((from, to), (a, b)) in spans.into_iter().zip(signs) {
                let what = format!("{voice} {path} {a} {b}");
                let down = |s: f64, depth: f64| if s > 0. { 1. } else { 1. - depth };
                let check = |x: &[Stereo], g: [f64; 2]| {
                    scaled(&x[from..to], &plain[from..to], |_| g, &what);
                };
                check(&level, [down(a, 0.5) * down(b, 0.4); 2]);
                check(&pan, law(0.5 * a + 0.3 * b));
                check(&mixed, law(0.6 * b).map(|g| g * down(a, 0.5)));
                check(&other, law(0.5 * a).map(|g| g * down(b, 0.6)));
            }
        }
    }
}

#[test]
fn l3_random_shapes_lanes_and_seeds() {
    for voice in VOICES {
        for target in [Target::Level, Target::Pan] {
            for shape in [Wave::SampleHold, Wave::SmoothRandom] {
                let l = aimed(&phrase(voice), target, shape, 12., 1.);
                let what = format!("{voice} {target:?} {shape:?}");
                let [(_, plain), (_, scheduled)] = paths(&l);
                let audio = dry(&plain);
                assert!(audio == dry(&scheduled), "{what}: paths differ");
                let mut steady = plain.clone();
                steady.lanes = vec![held(Param::LfoHz, 12.), held(Param::LfoDepth, 1.)];
                close(&dry(&steady), &audio, 1e-4, &what);
                steady.lanes = vec![lane(Param::LfoHz, 2., 12.)];
                assert!(dry(&steady) != audio, "{what}: rate lane");
                let mut still = plain.clone();
                patch(&mut still).lfo_depth = 0.;
                // Seeds move the voice too, so compare the gains they give.
                let gains_of = |seed| {
                    let (x, y) = (play(&plain, FRAMES, seed), play(&still, FRAMES, seed));
                    assert!(x != y, "{what}: idle");
                    (0..16)
                        .map(|k| {
                            let span = k * 1000 + 200..k * 1000 + 800;
                            let power = |a: &[Stereo]| {
                                a[span.clone()]
                                    .iter()
                                    .map(|f| f64::from(f[1]) * f64::from(f[1]))
                                    .sum::<f64>()
                            };
                            (power(&x) / power(&y).max(1e-12)).sqrt()
                        })
                        .collect::<Vec<_>>()
                };
                let (a, b) = (gains_of(42), gains_of(43));
                assert!(!near(&a, &b, 0.1), "{what}: seeds {a:.2?} {b:.2?}");
            }
        }
    }
}

#[test]
fn l3_every_extreme_together_is_finite_and_bounded() {
    for voice in VOICES {
        for shape in SHAPES {
            for (one, two) in [
                (Target::Level, Target::Pan),
                (Target::Pan, Target::Pan),
                (Target::Level, Target::Level),
            ] {
                let mut l = phrase(voice);
                l.notes.extend([note(0., 1.4, 0), note(0., 1.4, 127)]);
                first(&mut l, one, shape, 12., 1.);
                second(&mut l, two, shape, 11.3, 1.);
                patch(&mut l).drive = 1.;
                l.pan = 1.;
                l.performance = Some(Performance {
                    filter_octaves: 5.,
                    gear_mix: 0.5,
                    gear_num: 16,
                    ..Performance::default()
                });
                l.lanes = vec![
                    held(Param::Resonance, 1.),
                    lane(Param::CutoffHz, 35., 16000.),
                    held(Param::FmIndex, 0.7),
                    lane(Param::LfoHz, 0.01, 12.),
                ];
                let audio = dry(&l);
                let what = format!("{voice} {shape:?} {one:?} {two:?}");
                assert!(peak(&audio) > 0.001 && peak(&audio) < 8., "{what}");
                patch(&mut l).lfo_depth = 0.;
                patch(&mut l).lfo2_depth = 0.;
                assert!(audio != dry(&l), "{what}: idle");
            }
        }
    }
}
