//! `osc_wave` (w1) and `pulse_width` (p1). Everything is judged on whole dry
//! layer renders; the filter is opened with the existing lanes.
use super::*;
use crate::model::OscWave;
use std::f64::consts::{PI, TAU as TURN};

pub(super) const VOICES: [&str; 3] = ["poly", "round", "velvet"];
const PULSED: [&str; 2] = ["poly", "velvet"];
const SHAPES: [OscWave; 4] = [
    OscWave::Saw,
    OscWave::Pulse,
    OscWave::Triangle,
    OscWave::Sine,
];
const START: usize = 12_000;

pub(super) fn patch(l: &mut Layer) -> &mut Synth {
    l.synth.as_mut().unwrap()
}

pub(super) fn perf(l: &mut Layer) -> &mut Performance {
    l.performance.get_or_insert_default()
}

/// A layer with the default performance sounds as the plain one does, but
/// goes through the scheduler, which `preview` uses too.
pub(super) fn paths(l: &Layer) -> [(&'static str, Layer); 2] {
    let mut scheduled = l.clone();
    perf(&mut scheduled);
    [("as written", l.clone()), ("scheduled", scheduled)]
}

pub(super) fn held(param: Param, value: f64) -> Lane {
    lane(param, value, value)
}

pub(super) fn gesture(param: Param, value: f64) -> Gesture {
    Gesture {
        id: format!("g-{param:?}"),
        points: lane(param, 0., 1.).points,
        links: vec![Link {
            param,
            from: value,
            to: value,
        }],
    }
}

pub(super) fn play(l: &Layer, frames: usize, seed: u64) -> Vec<Stereo> {
    let mut audio = vec![[0.; 2]; frames];
    voices::perform(&mut audio, &vec![0.5; frames], l, BEAT as f64, seed);
    assert!(
        audio
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() < 32.)
    );
    audio
}

pub(super) fn peak(audio: &[Stereo]) -> f32 {
    audio.iter().flatten().fold(0., |a, x| a.max(x.abs()))
}

/// Equal up to `tolerance` of the expected peak.
pub(super) fn close(actual: &[Stereo], expected: &[Stereo], tolerance: f32, what: &str) {
    let scale = peak(expected);
    assert!(scale > 0.001, "{what}: silent reference");
    let error = actual
        .iter()
        .flatten()
        .zip(expected.iter().flatten())
        .fold(0_f32, |a, (x, y)| a.max((x - y).abs()));
    assert!(
        error <= tolerance * scale,
        "{what}: differs by {} of the peak",
        error / scale
    );
}

pub(super) fn sum(a: &[Stereo], b: &[Stereo]) -> Vec<Stereo> {
    a.iter()
        .zip(b)
        .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
        .collect()
}

/// Overlapping and separate notes, low, middle and high.
pub(super) fn phrase(voice: &str) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![
        note(0., 0.6, 33),
        note(0.25, 0.75, 64),
        note(0.5, 0.25, 96),
        note(1., 0.25, 52),
    ];
    l
}

fn shaped(l: &Layer, shape: OscWave) -> Layer {
    let mut l = l.clone();
    patch(&mut l).osc_wave = shape;
    l
}

/// One long note with everything that moves or bends the sound switched off
/// and the filter open. `stack` 0 leaves the centre oscillator alone.
fn steady(voice: &str, shape: OscWave, key: u8) -> Layer {
    let mut l = shaped(&layer(voice), shape);
    l.notes = vec![note(0., 1000., key)];
    let synth = patch(&mut l);
    synth.lfo_depth = 0.;
    synth.drive = 0.;
    synth.detune_cents = 0.;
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

fn hz(key: u8) -> f64 {
    f64::from(frequency(f32::from(key)))
}

/// Amplitude of one frequency, Hann windowed.
pub(super) fn tone(audio: &[Stereo], channel: usize, hz: f64) -> f64 {
    let (mut a, mut b) = (0., 0.);
    for (i, frame) in audio.iter().enumerate() {
        let w = 1. - (TURN * i as f64 / audio.len() as f64).cos();
        let (sin, cos) = (TURN * hz * i as f64 / RATE as f64).sin_cos();
        a += w * f64::from(frame[channel]) * sin;
        b += w * f64::from(frame[channel]) * cos;
    }
    2. * a.hypot(b) / audio.len() as f64
}

fn db(x: f64) -> f64 {
    20. * x.max(1e-12).log10()
}

/// Harmonics of `base` against the first one, in dB.
fn harmonics(audio: &[Stereo], channel: usize, base: f64, count: usize) -> Vec<f64> {
    let first = tone(audio, channel, base);
    assert!(first > 0.005, "nothing at {base} Hz: {first}");
    (1..=count)
        .map(|h| db(tone(audio, channel, base * h as f64) / first))
        .collect()
}

/// The textbook amplitude of harmonic `h` against the first.
fn textbook(shape: OscWave, width: f64, h: usize) -> f64 {
    let n = h as f64;
    match shape {
        OscWave::Saw => 1. / n,
        OscWave::Pulse => (PI * n * width).sin().abs() / (n * (PI * width).sin()),
        OscWave::Triangle if h % 2 == 1 => 1. / (n * n),
        OscWave::Sine if h == 1 => 1.,
        _ => 0.,
    }
}

/// `slack` in dB for partials the text says are there; `floor` in dB for those
/// it says are not. Partials under -36 dB only need to stay quiet.
fn matches(found: &[f64], shape: OscWave, width: f64, slack: f64, floor: f64, what: &str) {
    for (i, &x) in found.iter().enumerate() {
        let want = textbook(shape, width, i + 1);
        let h = i + 1;
        if want < 1e-9 {
            assert!(x < floor, "{what}: harmonic {h} is {x:.1} dB, wants none");
        } else if db(want) > -36. {
            assert!(
                (x - db(want)).abs() < slack,
                "{what}: harmonic {h} is {x:.1} dB, wants {:.1}",
                db(want)
            );
        } else {
            assert!(x < db(want) + 6., "{what}: harmonic {h} is {x:.1} dB");
        }
    }
}

/// How many harmonics of `base` lie under 8 kHz, where the open filter and
/// polyBLEP each take under 1 dB.
fn below_8k(base: f64, most: usize) -> usize {
    ((8000. / base) as usize).min(most)
}

/// Power away from the harmonics of `base`, against all of it, in dB.
fn aliases(signal: &[f32], base: f64) -> f64 {
    let n = signal.len();
    assert!(n.is_power_of_two());
    // Blackman-Harris: side lobes under -90 dB, main lobe 4 bins each way.
    let mut x: Vec<(f64, f64)> = signal
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let a = TURN * i as f64 / n as f64;
            let w =
                0.35875 - 0.48829 * a.cos() + 0.14128 * (2. * a).cos() - 0.01168 * (3. * a).cos();
            (w * f64::from(v), 0.)
        })
        .collect();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            x.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (-TURN * k as f64 / len as f64).sin_cos();
                let (a, b) = (x[start + k], x[start + k + len / 2]);
                let t = (b.0 * c - b.1 * s, b.0 * s + b.1 * c);
                x[start + k] = (a.0 + t.0, a.1 + t.1);
                x[start + k + len / 2] = (a.0 - t.0, a.1 - t.1);
            }
        }
        len *= 2;
    }
    let (mut stray, mut all) = (0., 0.);
    for (i, v) in x.iter().take(n / 2).enumerate() {
        let power = v.0 * v.0 + v.1 * v.1;
        let f = i as f64 * RATE as f64 / n as f64;
        let near = (f - (f / base).round() * base).abs();
        all += power;
        if near > 5. * RATE as f64 / n as f64 {
            stray += power;
        }
    }
    assert!(all > 0.001, "silent");
    10. * (stray / all).max(1e-30).log10()
}

const WINDOW: usize = 32_768;

fn left(audio: &[Stereo]) -> Vec<f32> {
    audio[START..START + WINDOW].iter().map(|x| x[0]).collect()
}

/// Today's saw through the same open filter as `steady`.
fn saw_reference(voice: &str, base: f64) -> f64 {
    let g = (std::f32::consts::PI * DT * 16_000.).tan();
    let step = base as f32 * DT;
    let (mut phase, mut first, mut second) = (0.3, LowPass::default(), LowPass::default());
    let signal: Vec<f32> = (0..START + WINDOW)
        .map(|_| {
            phase = (phase + step).fract();
            let x = first.tick(ramp(phase, step), g, 1.6);
            if voice == "velvet" {
                second.tick(x, g, 1.42)
            } else {
                x
            }
        })
        .collect();
    aliases(&signal[START..], base)
}

#[test]
fn w1_every_choice_is_heard_on_both_paths_and_default_gives_the_sound_back() {
    for voice in VOICES {
        let l = phrase(voice);
        let own = dry(&l);
        let mut seen: Vec<Vec<Stereo>> = vec![own.clone()];
        for shape in SHAPES {
            let [(_, plain), (_, scheduled)] = paths(&shaped(&l, shape));
            let audio = dry(&plain);
            assert!(peak(&audio) > 0.001, "{voice} {shape:?}: silent");
            assert!(audio == dry(&scheduled), "{voice} {shape:?}: paths differ");
            assert!(
                seen.iter().all(|x| *x != audio),
                "{voice} {shape:?}: sounds like another choice"
            );
            assert!(dry(&shaped(&plain, OscWave::Default)) == own, "{voice}");
            seen.push(audio);
        }
    }
}

#[test]
fn w1_the_centre_oscillator_has_the_textbook_harmonics() {
    for voice in PULSED {
        for key in [33, 57, 81] {
            for shape in SHAPES {
                let audio = play(&steady(voice, shape, key), START + RATE, 42);
                let found = harmonics(&audio[START..], 0, hz(key), below_8k(hz(key), 16));
                let what = format!("{voice} {shape:?} key {key}");
                // 1.5 dB: filter droop and polyBLEP below 8 kHz. None: -40 dB
                // is a hundredth; a pure sine has nothing at all, -60.
                let floor = if shape == OscWave::Sine { -60. } else { -40. };
                matches(&found, shape, 0.5, 1.5, floor, &what);
            }
        }
    }
}

#[test]
fn w1_round_keeps_its_sine_and_puts_one_shaped_oscillator_an_octave_up() {
    for key in [33, 57, 81] {
        let base = hz(key);
        let own = play(&steady("round", OscWave::Default, key), START + RATE, 42);
        for shape in SHAPES {
            let audio = play(&steady("round", shape, key), START + RATE, 42);
            let x = &audio[START..];
            let what = format!("round {shape:?} key {key}");
            // Without the old edge's share the fundamental drops 2.2 dB.
            let kept = db(tone(x, 0, base) / tone(&own[START..], 0, base));
            assert!(kept.abs() < 3., "{what}: fundamental moved {kept} dB");
            let octave = harmonics(x, 0, 2. * base, below_8k(2. * base, 8));
            let floor = if shape == OscWave::Sine { -55. } else { -40. };
            matches(&octave, shape, 0.5, 1.5, floor, &what);
            assert!(
                db(tone(x, 0, 2. * base) / tone(x, 0, base)) > -20.,
                "{what}"
            );
            // The edge was the only thing on the odd harmonics.
            for h in [3., 5., 7.] {
                let odd = db(tone(x, 0, h * base) / tone(x, 0, base));
                assert!(odd < -45., "{what}: harmonic {h} of the note is {odd} dB");
            }
        }
    }
}

#[test]
fn w1_rounds_octave_still_fades_out_at_high_keys() {
    for shape in SHAPES {
        let share = |key: u8| {
            let audio = play(&steady("round", shape, key), START + RATE, 42);
            db(tone(&audio[START..], 0, 2. * hz(key)) / tone(&audio[START..], 0, hz(key)))
        };
        let [low, middle, high] = [93, 100, 108].map(share);
        assert!(low > -20., "{shape:?}: no octave at key 93, {low}");
        // Today's fade is about 2.6 dB by key 100 and complete by 107.
        assert!(
            (1. ..12.).contains(&(low - middle)),
            "{shape:?}: {low} {middle}"
        );
        assert!(high < -50., "{shape:?}: octave left at key 108, {high}");
        let l = steady("round", shape, 93);
        assert!(
            dry(&l) != dry(&shaped(&l, OscWave::Default)),
            "{shape:?}: idle"
        );
    }
}

#[test]
fn w1_the_side_pairs_take_the_shape_and_velvet_keeps_its_sub() {
    let key = 69;
    let base = hz(key);
    let ratio = (30_f64 / 1200.).exp2();
    let inner = ratio.powf(0.37);
    for voice in PULSED {
        let spread = |shape| {
            let mut l = steady(voice, shape, key);
            patch(&mut l).detune_cents = 30.;
            perf(&mut l).stack = 1.;
            play(&l, START + 2 * RATE, 42).split_off(START)
        };
        let own = spread(OscWave::Default);
        for shape in SHAPES {
            let x = spread(shape);
            let mut lines = vec![(0, base / ratio), (1, base * ratio), (0, base)];
            if voice == "velvet" {
                lines.extend([(0, base * inner), (1, base / inner)]);
                let sub = db(tone(&x, 0, base / 2.) / tone(&own, 0, base / 2.));
                assert!(sub.abs() < 3., "{shape:?}: sub moved {sub} dB");
                assert!(tone(&x, 0, base / 2.) > 0.01, "{shape:?}: no sub");
            }
            for (ch, line) in lines {
                let what = format!("{voice} {shape:?} channel {ch} at {line:.1} Hz");
                assert!(db(tone(&x, ch, line) / tone(&x, ch, base)) > -20., "{what}");
                // Neighbouring oscillators leak into the window, hence the
                // wider limits. The sine's octave is the centre's: also none.
                matches(&harmonics(&x, ch, line, 6), shape, 0.5, 2.5, -36., &what);
            }
        }
    }
}

#[test]
fn w1_detune_drift_stack_and_thickness_keep_their_meaning() {
    for voice in PULSED {
        for shape in SHAPES {
            let mut l = shaped(&layer(voice), shape);
            patch(&mut l).lfo_depth = 0.;
            perf(&mut l).drift = 0.;
            perf(&mut l).stack = 0.;
            let what = format!("{voice} {shape:?}");
            let centre = dry(&l);
            assert!(centre != dry(&shaped(&l, OscWave::Default)), "{what}: idle");
            patch(&mut l).detune_cents = 30.;
            assert!(dry(&l) == centre, "{what}: detune with no stack");
            perf(&mut l).stack = 1.;
            let stacked = dry(&l);
            assert!(stacked != centre, "{what}: stack");
            patch(&mut l).detune_cents = 3.;
            assert!(dry(&l) != stacked, "{what}: detune");
            patch(&mut l).detune_cents = 30.;
            perf(&mut l).drift = 1.;
            assert!(dry(&l) != stacked, "{what}: drift");
            if voice == "velvet" {
                patch(&mut l).thickness = Some(0.);
                let thin = dry(&l);
                patch(&mut l).thickness = Some(1.);
                assert!(dry(&l) != thin, "{what}: thickness");
            }
        }
    }
}

#[test]
fn w1_levels_stay_within_3_db_of_the_voices_own() {
    for voice in VOICES {
        for key in [45, 69, 93] {
            // Every oscillator running, detuned enough to average their beats.
            let level = |shape| {
                let mut l = shaped(&layer(voice), shape);
                l.notes = vec![note(0., 1000., key)];
                patch(&mut l).lfo_depth = 0.;
                patch(&mut l).detune_cents = 30.;
                l.lanes = vec![held(Param::CutoffHz, 16000.), held(Param::Resonance, 0.)];
                let audio = play(&l, START + 3 * RATE, 42);
                let power: f64 = audio[START..]
                    .iter()
                    .flatten()
                    .map(|&x| f64::from(x) * f64::from(x))
                    .sum();
                (10. * power.log10(), audio)
            };
            let (own, reference) = level(OscWave::Default);
            for shape in SHAPES {
                let (x, audio) = level(shape);
                assert!(audio != reference, "{voice} {shape:?} {key}: idle");
                let by = x - own;
                assert!(by.abs() < 3., "{voice} {shape:?} key {key}: {by:.2} dB");
            }
        }
    }
}

#[test]
fn w1_no_shape_builds_up_dc() {
    for voice in VOICES {
        for key in [33, 69, 96] {
            for shape in SHAPES {
                let mut l = steady(voice, shape, key);
                if voice != "round" {
                    perf(&mut l).stack = 1.;
                    patch(&mut l).detune_cents = 7.;
                }
                let audio = play(&l, START + RATE, 42);
                assert!(
                    audio != play(&shaped(&l, OscWave::Default), START + RATE, 42),
                    "{voice} {shape:?}: idle"
                );
                for ch in 0..2 {
                    let x = audio[START..].iter().map(|f| f64::from(f[ch]));
                    let mean = x.clone().sum::<f64>() / RATE as f64;
                    let rms = (x.map(|v| v * v).sum::<f64>() / RATE as f64).sqrt();
                    // -34 dB; a window holds 55 cycles or more.
                    assert!(
                        rms > 0.005 && mean.abs() < 0.02 * rms,
                        "{voice} {shape:?} key {key}: mean {mean} rms {rms}"
                    );
                }
            }
        }
    }
}

#[test]
fn w1_aliasing_is_no_worse_than_a_saw_and_sine_has_none() {
    for voice in VOICES {
        for key in [84, 96, 103] {
            let base = hz(key);
            let saw = saw_reference(voice, base);
            for shape in SHAPES {
                let audio = play(&steady(voice, shape, key), START + WINDOW, 42);
                let found = aliases(&left(&audio), base);
                // 3 dB for another band-limiting recipe than the reference's.
                let limit = if shape == OscWave::Sine {
                    -70.
                } else {
                    saw + 3.
                };
                assert!(
                    found < limit,
                    "{voice} {shape:?} key {key}: {found:.1} dB, limit {limit:.1}"
                );
            }
        }
        // Above 3800 Hz too.
        let audio = play(&steady(voice, OscWave::Sine, 115), START + WINDOW, 42);
        let found = aliases(&left(&audio), hz(115));
        assert!(found < -70., "{voice}: {found}");
    }
}

#[test]
fn w1_the_random_draws_at_the_start_of_a_note_are_unchanged() {
    for voice in VOICES {
        let start = |shape| {
            let l = shaped(&layer(voice), shape);
            let v = Voice::new(&note(0., 1., 60), BEAT, 37, &Controls::new(&l));
            let oscillators: Vec<_> = v
                .bank
                .iter()
                .chain(&v.pair)
                .map(|o| (o.phase, o.rate, o.offset))
                .collect();
            (v.lfo, oscillators)
        };
        for shape in SHAPES {
            assert_eq!(start(shape), start(OscWave::Default), "{voice} {shape:?}");
            // Or this would hold with the setting ignored.
            let l = layer(voice);
            assert!(
                dry(&shaped(&l, shape)) != dry(&l),
                "{voice} {shape:?}: idle"
            );
        }
    }
}

#[test]
fn w1_overlapping_notes_add_and_seeds_still_differ() {
    for voice in VOICES {
        for shape in SHAPES {
            let l = shaped(&layer(voice), shape);
            for (path, mut l) in paths(&l) {
                let (first, second) = (note(0., 1., 43), note(0.25, 0.5, 79));
                l.notes = vec![first];
                let a = dry(&l);
                l.notes = vec![second];
                let b = dry(&l);
                l.notes = vec![first, second];
                let what = format!("{voice} {shape:?} {path}");
                close(&dry(&l), &sum(&a, &b), 1e-6, &what);
                assert!(
                    dry(&l) != dry(&shaped(&l, OscWave::Default)),
                    "{what}: idle"
                );
                assert!(play(&l, FRAMES, 42) != play(&l, FRAMES, 43), "{what}: seed");
            }
        }
    }
}

#[test]
fn w1_every_shape_is_bounded_with_everything_at_its_extreme() {
    for voice in VOICES {
        for shape in SHAPES {
            let mut l = shaped(&layer(voice), shape);
            l.notes = vec![note(0., 1., 0), note(0., 1., 127), note(0.25, 0.5, 60)];
            patch(&mut l).drive = 1.;
            patch(&mut l).detune_cents = 30.;
            patch(&mut l).lfo_depth = 1.;
            patch(&mut l).lfo_hz = 12.;
            if voice == "velvet" {
                patch(&mut l).thickness = Some(1.);
                patch(&mut l).pwm = Some(1.);
            }
            l.performance = Some(Performance {
                filter_octaves: 5.,
                gear_mix: 0.5,
                gear_num: 16,
                ..Performance::default()
            });
            l.lanes = vec![
                lane(Param::PitchSemitones, 12., -12.),
                lane(Param::CutoffHz, 16000., 35.),
                held(Param::Resonance, 1.),
                held(Param::FmIndex, 0.7),
            ];
            let audio = dry(&l);
            assert!(
                peak(&audio) > 0.001 && peak(&audio) < 8.,
                "{voice} {shape:?}"
            );
            assert!(audio != dry(&shaped(&l, OscWave::Default)), "{voice}: idle");
        }
    }
}

// pulse_width.

fn wide(l: &Layer, width: f64) -> Layer {
    let mut l = l.clone();
    patch(&mut l).pulse_width = Some(width);
    l
}

#[test]
fn p1_a_set_width_is_a_lane_held_for_the_whole_song() {
    for voice in PULSED {
        for shape in [OscWave::Default, OscWave::Pulse] {
            let l = shaped(&phrase(voice), shape);
            let unset = dry(&l);
            for width in [0.05, 0.3, 0.5, 0.95] {
                let mut laned = l.clone();
                laned.lanes = vec![held(Param::PulseWidth, width)];
                let expected = dry(&laned);
                // Half and half is what the pulse shape is already.
                if shape == OscWave::Default || width != 0.5 {
                    assert!(expected != unset, "{voice} {shape:?} {width}: not heard");
                }
                for (path, l) in paths(&wide(&l, width)) {
                    assert!(dry(&l) == expected, "{voice} {shape:?} {width} {path}");
                }
            }
        }
    }
}

#[test]
fn p1_a_lane_or_gesture_wins_over_the_set_width() {
    for voice in PULSED {
        for shape in [OscWave::Default, OscWave::Pulse] {
            let base = shaped(&phrase(voice), shape);
            let mut lanes = base.clone();
            lanes.lanes = vec![lane(Param::PulseWidth, 0.1, 0.8)];
            let mut gestures = base.clone();
            gestures.gestures = vec![gesture(Param::PulseWidth, 0.2)];
            for (by, controlled) in [("lane", lanes), ("gesture", gestures)] {
                let expected = dry(&controlled);
                assert!(expected != dry(&base), "{voice} {shape:?} {by}: idle");
                for (path, l) in paths(&wide(&controlled, 0.9)) {
                    assert!(dry(&l) == expected, "{voice} {shape:?} {by} {path}");
                }
                assert!(dry(&wide(&base, 0.9)) != expected, "{voice} {shape:?} {by}");
            }
        }
    }
}

#[test]
fn p1_auto_gives_back_the_voices_own_width() {
    for voice in PULSED {
        let mut project = crate::testing::ensemble();
        project.layers = vec![phrase(voice)];
        let id = project.layers[0].id.clone();
        let own = dry(&project.layers[0]);
        let edit = |p: &_, value: serde_json::Value| {
            let op = serde_json::json!({"op":"set","layer":id,"param":"pulse_width","value":value});
            crate::edit::apply(p, &op.to_string()).unwrap()
        };
        let set = edit(&project, 0.2.into());
        assert!(dry(&set.layers[0]) != own, "{voice}: not heard");
        assert!(dry(&edit(&set, "auto".into()).layers[0]) == own, "{voice}");
    }
}

#[test]
fn p1_the_width_shapes_the_voices_own_pulse() {
    for voice in PULSED {
        let spectrum = |width| {
            let audio = play(
                &wide(&steady(voice, OscWave::Default, 57), width),
                START + RATE,
                42,
            );
            harmonics(&audio[START..], 0, hz(57), 8)
        };
        let [narrow, half] = [0.2, 0.5].map(spectrum);
        let most = narrow
            .iter()
            .zip(&half)
            .fold(0_f64, |a, (x, y)| a.max((x - y).abs()));
        // A saw with a pulse in it moves several harmonics by many dB.
        assert!(most > 3., "{voice}: {narrow:.1?} {half:.1?}");
    }
}

#[test]
fn p1_the_pulse_has_the_width_asked_and_cancels_what_it_should() {
    for voice in PULSED {
        for key in [45, 69, 93] {
            for width in [0.1, 0.25, 0.3, 0.5, 0.75, 0.9] {
                let l = wide(&steady(voice, OscWave::Pulse, key), width);
                let audio = play(&l, START + RATE, 42);
                let found = harmonics(&audio[START..], 0, hz(key), below_8k(hz(key), 12));
                let what = format!("{voice} key {key} width {width}");
                matches(&found, OscWave::Pulse, width, 1.5, -40., &what);
            }
        }
        // And on every oscillator: the pairs' fourth harmonic at a quarter.
        let mut l = wide(&steady(voice, OscWave::Pulse, 69), 0.25);
        patch(&mut l).detune_cents = 30.;
        perf(&mut l).stack = 1.;
        let x = play(&l, START + 2 * RATE, 42).split_off(START);
        let ratio = (30_f64 / 1200.).exp2();
        for (ch, line) in [(0, hz(69) / ratio), (1, hz(69) * ratio)] {
            let found = harmonics(&x, ch, line, 4);
            assert!(
                found[3] < -36. && found[1] > -8.,
                "{voice} {line}: {found:.1?}"
            );
        }
    }
}

#[test]
fn p1_a_narrow_pulse_is_still_band_limited() {
    for voice in PULSED {
        for key in [84, 96] {
            let saw = saw_reference(voice, hz(key));
            let half = play(&steady(voice, OscWave::Pulse, key), START + WINDOW, 42);
            for width in [0.1, 0.25, 0.9] {
                let l = wide(&steady(voice, OscWave::Pulse, key), width);
                let audio = play(&l, START + WINDOW, 42);
                assert!(audio != half, "{voice} key {key} {width}: not heard");
                let found = aliases(&left(&audio), hz(key));
                // Two edges alias as much as two saws, over a fundamental up
                // to 4 dB weaker than one saw's: 9 dB covers both.
                assert!(found < saw + 9., "{voice} key {key} {width}: {found} {saw}");
            }
        }
    }
}

#[test]
fn p1_velvets_pwm_movement_stays_on_top_of_the_set_width() {
    for shape in [OscWave::Default, OscWave::Pulse] {
        let mut l = wide(&steady("velvet", shape, 69), 0.25);
        let still = play(&l, START + 4 * RATE, 42);
        patch(&mut l).pwm = Some(1.);
        let moving = play(&l, START + 4 * RATE, 42);
        assert!(still != moving, "{shape:?}: pwm is idle");
        if shape == OscWave::Pulse {
            let fourth = |x: &[Stereo]| {
                x[START..]
                    .chunks(RATE / 2)
                    .map(|x| harmonics(x, 0, hz(69), 4)[3])
                    .fold(f64::NEG_INFINITY, f64::max)
            };
            assert!(fourth(&still) < -40., "{}", fourth(&still));
            assert!(fourth(&moving) > -30., "{}", fourth(&moving));
        }
    }
}

fn steps(points: &[(f64, f64)], curve: Curve) -> Lane {
    Lane {
        param: Param::PulseWidth,
        points: points
            .iter()
            .map(|&(beat, value)| Point {
                beat,
                value,
                curve,
                c1: None,
                c2: None,
            })
            .collect(),
    }
}

#[test]
fn p1_a_moved_width_cancels_cleanly_once_it_arrives() {
    for voice in PULSED {
        for (from, to) in [(0.5, 0.25), (0.05, 0.5), (0.95, 0.25)] {
            let mut l = steady(voice, OscWave::Pulse, 69);
            l.lanes.push(steps(&[(0., from), (0.5, to)], Curve::Linear));
            let audio = play(&l, START + RATE, 42);
            let cancelled = if to == 0.5 { 2 } else { 4 };
            let found = harmonics(&audio[START..], 0, hz(69), 4);
            assert!(
                found[cancelled - 1] < -40.,
                "{voice} {from} {to}: {found:.1?}"
            );
            l.lanes.pop();
            assert!(audio != play(&l, START + RATE, 42), "{voice}: idle");
        }
    }
}

#[test]
fn p1_moving_the_width_at_any_speed_does_not_click() {
    let step = |audio: &[Stereo]| {
        audio
            .windows(2)
            .fold(0_f32, |a, x| a.max((x[1][0] - x[0][0]).abs()))
    };
    for voice in PULSED {
        for key in [33, 69, 93] {
            let mut l = steady(voice, OscWave::Pulse, key);
            // What the edges of a still pulse do, at several widths.
            let still = [0.05, 0.3, 0.5, 0.7, 0.95]
                .map(|w| step(&play(&wide(&l, w), FRAMES, 42)[2400..]))
                .into_iter()
                .fold(0_f32, f32::max);
            let parked = play(&l, FRAMES, 42);
            // Back and forth over the whole range, every 2, 20 and 100 ms.
            for every in [0.008, 0.08, 0.4] {
                for curve in [Curve::Linear, Curve::Hold] {
                    let points: Vec<_> = (0..(1.5 / every) as usize + 1)
                        .map(|i| (i as f64 * every, if i % 2 == 0 { 0.05 } else { 0.95 }))
                        .collect();
                    l.lanes.push(steps(&points, curve));
                    let audio = play(&l, FRAMES, 42);
                    l.lanes.pop();
                    assert!(audio != parked, "{voice}: idle");
                    // An edge missed or doubled adds most of a whole step.
                    assert!(
                        step(&audio[2400..]) < 1.35 * still,
                        "{voice} key {key} every {every} {curve:?}: {} over {still}",
                        step(&audio[2400..])
                    );
                }
            }
        }
    }
}

fn swung(voice: &str, shape: OscWave, depth: f64) -> Layer {
    let mut l = steady(voice, shape, 57);
    let synth = patch(&mut l);
    synth.lfo_target = Target::PulseWidth;
    synth.lfo_wave = Wave::Square;
    synth.lfo_hz = 1.;
    synth.lfo_depth = depth;
    l
}

/// The settled part of each half of a 1 Hz square LFO's first cycle.
const HIGH: std::ops::Range<usize> = 6_000..22_000;
const LOW: std::ops::Range<usize> = 30_000..46_000;

#[test]
fn p1_the_lfo_swings_the_width_by_up_to_045_times_its_depth() {
    for voice in PULSED {
        for (set, depth, high, low) in [
            (None, 0.5, 0.725, 0.275),
            (Some(0.6), 0.4, 0.78, 0.42),
            (Some(0.8), 1., 0.95, 0.35),
            (Some(0.2), 1., 0.65, 0.05),
        ] {
            let mut l = swung(voice, OscWave::Pulse, depth);
            patch(&mut l).pulse_width = set;
            let audio = play(&l, RATE, 42);
            patch(&mut l).lfo_depth = 0.;
            assert!(
                audio != play(&l, RATE, 42),
                "{voice} {set:?}: the LFO is idle"
            );
            for (window, width) in [(HIGH, high), (LOW, low)] {
                let there = play(&wide(&l, width), RATE, 42);
                let what = format!("{voice} {set:?} depth {depth}: wants {width}");
                close(&audio[window.clone()], &there[window], 1e-3, &what);
            }
            // A lane is swung around just as a set value is.
            if let Some(value) = set {
                patch(&mut l).pulse_width = None;
                patch(&mut l).lfo_depth = depth;
                l.lanes.push(held(Param::PulseWidth, value));
                close(&play(&l, RATE, 42), &audio, 1e-4, voice);
            }
        }
    }
}

#[test]
fn p1_the_width_lfo_moves_the_voices_own_pulse_on_both_paths() {
    for voice in PULSED {
        let mut l = phrase(voice);
        patch(&mut l).lfo_target = Target::PulseWidth;
        patch(&mut l).lfo_hz = 7.;
        patch(&mut l).lfo_depth = 0.;
        let still = dry(&l);
        patch(&mut l).lfo_depth = 0.8;
        let [(_, plain), (_, scheduled)] = paths(&l);
        assert!(dry(&plain) != still, "{voice}: idle");
        assert!(dry(&plain) == dry(&scheduled), "{voice}: paths differ");
    }
}

#[test]
fn p1_two_lfos_on_the_width_add_up() {
    for voice in PULSED {
        let mut l = swung(voice, OscWave::Pulse, 0.3);
        let synth = patch(&mut l);
        synth.lfo2_target = Target::PulseWidth;
        synth.lfo2_wave = Wave::Square;
        synth.lfo2_hz = 1.;
        synth.lfo2_depth = 0.4;
        let both = play(&l, RATE, 42);
        patch(&mut l).lfo_depth = 0.7;
        patch(&mut l).lfo2_depth = 0.;
        let one = play(&l, RATE, 42);
        close(&both, &one, 1e-3, voice);
        patch(&mut l).lfo_depth = 0.;
        assert!(one != play(&l, RATE, 42), "{voice}: idle");
    }
}

#[test]
fn p1_saw_triangle_and_sine_ignore_every_way_of_setting_it() {
    for voice in PULSED {
        for shape in [OscWave::Saw, OscWave::Triangle, OscWave::Sine] {
            let mut l = shaped(&phrase(voice), shape);
            patch(&mut l).lfo_target = Target::PulseWidth;
            patch(&mut l).lfo_depth = 0.;
            let expected = dry(&l);
            assert!(
                expected != dry(&shaped(&l, OscWave::Default)),
                "{voice}: idle"
            );
            let mut laned = l.clone();
            laned.lanes = vec![lane(Param::PulseWidth, 0.05, 0.95)];
            let mut linked = l.clone();
            linked.gestures = vec![gesture(Param::PulseWidth, 0.1)];
            let mut swung = l.clone();
            patch(&mut swung).lfo_depth = 1.;
            patch(&mut swung).lfo2_target = Target::PulseWidth;
            patch(&mut swung).lfo2_depth = 1.;
            for (by, l) in [
                ("set", wide(&l, 0.1)),
                ("lane", laned),
                ("gesture", linked),
                ("lfo", swung),
            ] {
                for (path, l) in paths(&l) {
                    assert!(dry(&l) == expected, "{voice} {shape:?} {by} {path}");
                }
            }
        }
    }
}

#[test]
fn p1_an_edit_that_leaves_the_width_idle_warns() {
    for voice in PULSED {
        let mut project = crate::testing::ensemble();
        project.layers = vec![phrase(voice)];
        let id = project.layers[0].id.clone();
        let set = |param: &str, value: serde_json::Value| serde_json::json!({"op":"set","layer":id,"param":param,"value":value});
        let lane = serde_json::json!({"op":"lane","layer":id,"lane":{"param":"pulse_width",
            "points":[{"beat":0,"value":0.3}]}});
        let run = |ops: Vec<serde_json::Value>| {
            let input = serde_json::Value::from(ops).to_string();
            crate::edit::proposal(&project, &input, None).unwrap().1
        };
        let told = |w: &[String]| w.iter().any(|w| w.contains("pulse_width"));
        let depth = set("lfo_depth", 0.5.into());
        let target = set("lfo_target", "pulse_width".into());
        for wave in ["saw", "triangle", "sine"] {
            let shape = set("osc_wave", wave.into());
            for (name, ops) in [
                ("set", vec![shape.clone(), set("pulse_width", 0.3.into())]),
                ("lane", vec![shape.clone(), lane.clone()]),
                ("lfo", vec![shape.clone(), depth.clone(), target.clone()]),
                // The wave is what makes an earlier width idle.
                (
                    "wave last",
                    vec![set("pulse_width", 0.3.into()), shape.clone()],
                ),
            ] {
                let warnings = run(ops);
                assert!(told(&warnings), "{voice} {wave} {name}: {warnings:?}");
            }
        }
        for wave in ["default", "pulse"] {
            let warnings = run(vec![
                set("osc_wave", wave.into()),
                set("pulse_width", 0.3.into()),
                depth.clone(),
                target.clone(),
            ]);
            assert!(warnings.is_empty(), "{voice} {wave}: {warnings:?}");
        }
    }
}

#[test]
fn p1_overlapping_notes_add_and_seeds_still_differ() {
    for voice in PULSED {
        let mut l = wide(&shaped(&layer(voice), OscWave::Pulse), 0.2);
        patch(&mut l).lfo_target = Target::PulseWidth;
        patch(&mut l).lfo_wave = Wave::SampleHold;
        patch(&mut l).lfo_hz = 12.;
        patch(&mut l).lfo_depth = 1.;
        for (path, mut l) in paths(&l) {
            let (first, second) = (note(0., 1., 43), note(0.25, 0.5, 79));
            l.notes = vec![first];
            let a = dry(&l);
            l.notes = vec![second];
            let b = dry(&l);
            l.notes = vec![first, second];
            close(&dry(&l), &sum(&a, &b), 1e-6, &format!("{voice} {path}"));
            assert!(
                play(&l, FRAMES, 42) != play(&l, FRAMES, 43),
                "{voice} {path}"
            );
            patch(&mut l).pulse_width = None;
            patch(&mut l).lfo_depth = 0.;
            assert!(dry(&l) != sum(&a, &b), "{voice} {path}: idle");
        }
    }
}

#[test]
fn p1_everything_at_once_at_every_extreme_stays_finite_and_bounded() {
    let waves = [Wave::Square, Wave::SampleHold, Wave::SmoothRandom];
    let targets = [
        Target::Filter,
        Target::Pitch,
        Target::Level,
        Target::Pan,
        Target::PulseWidth,
    ];
    for voice in VOICES {
        for shape in SHAPES {
            for (i, &target) in targets.iter().enumerate() {
                let mut l = shaped(&phrase(voice), shape);
                l.notes.extend([note(0., 1.4, 0), note(0., 1.4, 127)]);
                let synth = patch(&mut l);
                synth.drive = 1.;
                synth.detune_cents = 30.;
                synth.lfo_target = target;
                synth.lfo_wave = waves[i % 3];
                synth.lfo_hz = 12.;
                synth.lfo_depth = 1.;
                synth.lfo2_target = targets[(i + 1) % targets.len()];
                synth.lfo2_wave = waves[(i + 1) % 3];
                synth.lfo2_hz = 11.3;
                synth.lfo2_depth = 1.;
                if voice == "velvet" {
                    synth.thickness = Some(1.);
                    synth.pwm = Some(1.);
                }
                if voice == "round" {
                    for t in [&mut synth.lfo_target, &mut synth.lfo2_target] {
                        if *t == Target::PulseWidth {
                            *t = Target::Pan;
                        }
                    }
                }
                l.performance = Some(Performance {
                    legato: i % 2 == 1,
                    glide_ms: if i % 2 == 1 { 200. } else { 0. },
                    filter_octaves: 5.,
                    gear_mix: 0.5,
                    gear_num: 16,
                    ..Performance::default()
                });
                l.lanes = vec![
                    lane(Param::PitchSemitones, 12., -12.),
                    lane(Param::CutoffHz, 16000., 35.),
                    held(Param::Resonance, 1.),
                    held(Param::FmIndex, 0.7),
                    lane(Param::LfoHz, 0.01, 12.),
                ];
                if voice != "round" {
                    l.lanes.push(lane(Param::PulseWidth, 0.05, 0.95));
                }
                let audio = dry(&l);
                let what = format!("{voice} {shape:?} {target:?}");
                assert!(peak(&audio) > 0.001 && peak(&audio) < 8., "{what}");
                assert!(audio != dry(&shaped(&l, OscWave::Default)), "{what}: idle");
                patch(&mut l).lfo_depth = 0.;
                patch(&mut l).lfo2_depth = 0.;
                assert!(audio != dry(&l), "{what}: the LFOs are idle");
            }
        }
    }
}
