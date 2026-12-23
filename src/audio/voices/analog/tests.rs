use super::*;
use crate::audio::voices;
use crate::control::{Cursor, Curve, Gesture, Lane, Link, Param, Point};
use crate::model::Drum;

mod bell;
mod edge;
mod envelope;
mod filter;
mod lfo;
mod movement;
mod osc;
mod together;

const BEAT: usize = 12_000;
const FRAMES: usize = 18_000;

fn note(beat: f64, len: f64, key: u8) -> Note {
    Note {
        beat,
        len,
        key,
        vel: 98,
    }
}

fn layer(voice: &str) -> Layer {
    let mut l = crate::testing::ensemble().layers.remove(0);
    l.voice = voice.into();
    l.synth = Synth::for_voice(voice);
    l.drum = Drum::for_voice(voice);
    l.notes = vec![note(0., 1., 60)];
    l.automation.clear();
    l
}

fn lane(param: Param, start: f64, end: f64) -> Lane {
    Lane {
        param,
        points: vec![
            Point {
                beat: 0.,
                value: start,
                curve: Curve::Hold,
                c1: None,
                c2: None,
            },
            Point {
                beat: 0.5,
                value: end,
                curve: Curve::Linear,
                c1: None,
                c2: None,
            },
        ],
    }
}

fn cc() -> Vec<f32> {
    (0..FRAMES).map(|i| i as f32 / FRAMES as f32).collect()
}

fn dry(l: &Layer) -> Vec<Stereo> {
    let mut audio = vec![[0.; 2]; FRAMES];
    voices::perform(&mut audio, &cc(), l, BEAT as f64, 42);
    assert!(
        audio
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() < 32.)
    );
    audio
}

#[test]
fn only_analog_performance_and_held_controls_need_the_scheduler() {
    for name in ["round", "poly", "velvet"] {
        let plain = layer(name);
        assert!(!needs_scheduler(&plain), "{name}: plain");
        let mut l = plain.clone();
        l.performance = Some(Performance::default());
        assert!(needs_scheduler(&l), "{name}: performance");
        for param in HELD {
            let mut l = plain.clone();
            l.lanes = vec![lane(param, 0.5, 0.5)];
            assert!(needs_scheduler(&l), "{name}: {param:?} lane");
            let mut l = plain.clone();
            l.gestures = vec![Gesture {
                id: "g".into(),
                points: lane(param, 0., 1.).points,
                links: vec![Link {
                    param,
                    from: 0.5,
                    to: 0.5,
                }],
            }];
            assert!(needs_scheduler(&l), "{name}: {param:?} gesture");
        }
        let mut l = plain.clone();
        l.lanes = vec![lane(Param::RoomSend, 0., 1.), lane(Param::Gain, 0., 1.)];
        assert!(!needs_scheduler(&l), "{name}: effects only");
    }
    for name in ["thump", "rim", "tick", "kick", "bass", "pad", "lead"] {
        let mut l = layer(name);
        l.performance = Some(Performance::default());
        l.lanes = vec![lane(Param::Tone, 0., 1.)];
        assert!(!needs_scheduler(&l), "{name}");
    }
}

#[test]
fn original_voice_order_and_cc_survive_fx_and_unity_performance_controls() {
    for name in [
        "round", "poly", "velvet", "thump", "rim", "tick", "pad", "lead",
    ] {
        let mut l = layer(name);
        l.notes = vec![note(0.25, 1., 67), note(0., 1., 62), note(0., 1., 69)];
        let mut reference = vec![[0.; 2]; FRAMES];
        let cc = cc();
        for n in &l.notes {
            let at = (n.beat * BEAT as f64) as usize;
            voices::sound(
                &mut reference[at..],
                &cc[at..],
                &l,
                n,
                BEAT,
                42 ^ (at as u64 * 128 + u64::from(n.key)),
                at,
            );
        }
        l.lanes.push(lane(Param::RoomSend, 0., 1.));
        assert!(dry(&l) == reference, "{name}: FX-only");
        if let Some(s) = l.synth {
            l.performance = Some(Performance::default());
            l.lanes.extend([
                lane(Param::PitchSemitones, 0., 0.),
                lane(Param::AmDepth, 0., 0.),
                lane(Param::RingMix, 0., 0.),
                lane(Param::FmIndex, 0., 0.),
                lane(Param::ModRatio, 16., 16.),
                lane(Param::LfoHz, s.lfo_hz, s.lfo_hz),
                lane(Param::DetuneCents, s.detune_cents, s.detune_cents),
                lane(Param::Tone, l.tone, l.tone),
            ]);
            assert!(dry(&l) == reference, "{name}: static equivalents");
        }
    }
}

#[test]
fn every_held_control_changes_the_current_voice_only_from_the_edit() {
    for name in ["round", "poly", "velvet"] {
        let mut l = layer(name);
        for param in HELD {
            let (a, b) = match param {
                Param::Thickness | Param::Pwm if name != "velvet" => continue,
                Param::PulseWidth if name == "round" => continue,
                Param::PulseWidth => (0.1, 0.5),
                Param::DetuneCents => (0., 30.),
                Param::CutoffHz => (35., 16000.),
                Param::LfoHz => (0.01, 12.),
                Param::ModRatio => (0.25, 16.),
                _ => (0., 1.),
            };
            l.lanes = vec![lane(param, a, a)];
            if param == Param::ModRatio {
                l.lanes.push(lane(Param::RingMix, 1., 1.));
            }
            let flat = dry(&l);
            l.lanes[0] = lane(param, a, b);
            let moved = dry(&l);
            assert!(flat[..BEAT / 2] == moved[..BEAT / 2], "{name} {param:?}");
            assert!(
                flat[BEAT / 2..BEAT]
                    .iter()
                    .zip(&moved[BEAT / 2..BEAT])
                    .any(|(x, y)| (x[0] - y[0]).abs() > 0.00001),
                "{name} {param:?}"
            );
        }
    }
}

#[test]
fn kit_latches_each_control_at_the_strike_not_on_a_ringing_tail() {
    for name in ["thump", "rim", "tick"] {
        let mut l = layer(name);
        l.notes = vec![note(0.5, 0.5, 48), note(0., 1., 45)];
        for (param, a, b) in [
            (Param::Strike, 0., 1.),
            (Param::Body, 0., 1.),
            (Param::Noise, 0., 1.),
            (Param::Damping, 0., 1.),
            (Param::TuneSemitones, -12., 12.),
            (Param::DecayMs, 600., 20.),
        ] {
            l.lanes = vec![lane(param, a, a)];
            let flat = dry(&l);
            let mut change = lane(param, a, b);
            change.points[1].beat = 0.125;
            l.lanes = vec![change];
            let early = dry(&l);
            l.lanes = vec![lane(param, a, b)];
            let on = dry(&l);
            assert!(flat[..BEAT / 2] == early[..BEAT / 2], "{name} {param:?}");
            assert!(early == on && flat != on, "{name} {param:?}");
        }
    }
}

#[test]
fn stable_reuses_the_key_stream_for_kit_and_older_voices_too() {
    let cc = vec![0.5; FRAMES];
    for name in ["pad", "hat", "rim", "tick"] {
        let mut l = layer(name);
        l.performance = Some(Performance {
            stable: true,
            ..Performance::default()
        });
        let play = |layer: &Layer| {
            let mut audio = vec![[0.; 2]; FRAMES];
            voices::perform(&mut audio, &cc, layer, BEAT as f64, 42);
            audio
        };
        let origin = play(&l);
        l.notes[0].beat = 1. / BEAT as f64;
        assert!(origin[..FRAMES - 1] == play(&l)[1..], "{name}");
        l.performance = None;
        assert!(origin[..FRAMES - 1] != play(&l)[1..], "{name}");
    }
}

#[test]
fn half_frame_legato_joins_are_one_attack_before_and_after_midi() {
    let mut p = crate::testing::ensemble();
    p.bpm = 96.;
    p.layers = vec![layer("velvet")];
    let line = &mut p.layers[0];
    line.id = "line".into();
    line.notes.clear();
    line.performance = Some(Performance {
        legato: true,
        ..Performance::default()
    });
    let beat = 60. * RATE as f64 / p.bpm;
    // First join at frame 11562.5; fifth triplet join at 52812.5.
    for (start, step) in [(65., 120.), (45., 160.)] {
        let op = serde_json::json!({"op":"pattern","pattern":{
            "layer":"line","chord":[60,67],"start":start/480.,"end":(start+6.*step)/480.,
            "step":step/480.,"gate":1}});
        let printed = crate::edit::apply(&p, &op.to_string()).unwrap();
        let midi = crate::midi::encode(&printed).unwrap();
        let recalled = crate::midi::decode(&midi).unwrap();
        for mut project in [printed, recalled] {
            let l = &mut project.layers[0];
            assert_eq!(l.notes.len(), 6);
            assert_eq!(performance::attack_count(l, beat), 1);
            l.performance = None;
            assert_eq!(performance::attack_count(l, beat), 6);
        }
    }
    p.layers[0].notes = vec![note(0., 0.5, 60), note(0.5 + 1. / beat, 0.25, 67)];
    assert_eq!(performance::attack_count(&p.layers[0], beat), 2);
}

#[test]
fn half_frame_join_can_return_to_a_covered_key_expiring_with_the_winner() {
    let beat = 60. * RATE as f64 / 96.;
    let mut l = layer("velvet");
    l.performance = Some(Performance {
        legato: true,
        ..Performance::default()
    });
    l.notes = vec![
        note(65. / 480., 0.25, 60),
        note(0.25, 0.1354, 67),
        note(185. / 480., 0.125, 72),
    ];
    // Both offs round down to 11562, but only key 60 reaches the tie.
    let play = |line: &Layer| {
        let mut audio = vec![[0.; 2]; FRAMES];
        voices::perform(&mut audio, &cc(), line, beat, 42);
        audio
    };
    assert_eq!(performance::attack_count(&l, beat), 1);
    let joined = play(&l);
    // An unambiguous off at 11562.75 returns to key 60 for one frame.
    l.notes[0].len += 0.25 / beat;
    assert!(play(&l) == joined);

    // Leave both offs at 11562 with no rounding tie: do not fill the rest.
    l.notes[0].len = 11562. / beat - l.notes[0].beat;
    assert_eq!(performance::attack_count(&l, beat), 2);
    assert!(play(&l)[11563..] != joined[11563..]);
    l.notes[2].beat = 11563. / beat;
    assert_eq!(performance::attack_count(&l, beat), 2);
}

#[test]
fn a_one_sample_rest_restarts_pitch_phase_filters_and_contours() {
    let mut l = layer("velvet");
    l.performance = Some(Performance {
        legato: true,
        glide_ms: 500.,
        filter_octaves: 2.,
        ..Performance::default()
    });
    let second = note(0.5, 0.5, 76);
    l.notes = vec![second];
    let fresh = dry(&l);
    l.notes.push(note(0., 0.5 - 1. / BEAT as f64, 60));
    let rest = dry(&l);
    let after_fade = BEAT / 2 + SLEW;
    assert!(fresh[after_fade..] == rest[after_fade..]);
    l.notes[1].len = 0.5;
    assert!(rest[after_fade..] != dry(&l)[after_fade..]);
}

#[test]
fn phase_is_the_integral_of_smoothed_rate_including_silence_and_overlap() {
    let mut l = layer("poly");
    l.synth.as_mut().unwrap().lfo_depth = 1.;
    l.notes = vec![note(0.25, 1., 60), note(0.75, 0.5, 67)];
    let mut rate = lane(Param::LfoHz, 2., 12.);
    rate.points[0].curve = Curve::Smooth;
    l.lanes = vec![rate];
    let actual = dry(&l);
    let mut controls = Controls::new(&l);
    let mut rates = Cursor::new(&l, BEAT as f64);
    let mut expected = vec![[0.; 2]; FRAMES];
    let mut sum = 0_f64;
    let cc = cc();
    let mut voices = vec![];
    for n in &l.notes {
        let start = (n.beat * BEAT as f64) as usize;
        let seed = 42 ^ (start as u64 * 128 + u64::from(n.key));
        voices.push((start, Voice::new(n, BEAT * 5 / 4 - start, seed, &controls)));
    }
    for (i, frame) in expected.iter_mut().enumerate() {
        rates.advance();
        controls.lfo((sum / RATE as f64).fract() as f32, 1.);
        sum += f64::from(rates.get(Param::LfoHz).unwrap());
        for (start, voice) in &mut voices {
            if i >= *start {
                voice.tick(frame, i - *start, cc[i], &controls);
            }
        }
    }
    let error = actual
        .iter()
        .flatten()
        .zip(expected.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0., f32::max);
    assert!(error < 0.00001, "phase reference error {error}");
}

#[test]
fn envelope_releases_from_current_level_and_filter_has_its_own_clock() {
    let env = Envelope::new(10., 20., 0.25, 10.);
    assert_eq!(env.at(0, 2400, env.tail), 0.);
    assert_eq!(env.at(480, 2400, env.tail), 1.);
    assert_eq!(env.at(960, 2400, env.tail), 0.625);
    assert_eq!(env.at(1440, 2400, env.tail), 0.25);
    assert_eq!(env.at(2400, 2400, env.tail), 0.25);
    for gate in [240, 960, 2400] {
        assert_eq!(
            env.at(gate + 240, gate, env.tail),
            env.at(gate, gate, env.tail) * 0.5
        );
        assert_eq!(env.at(gate + 480, gate, env.tail), 0.);
    }
    let mut l = layer("round");
    l.performance = Some(Performance {
        decay_ms: 30.,
        sustain: 0.4,
        filter_octaves: -2.,
        filter_sustain: 0.8,
        filter_release_ms: 10.,
        ..Performance::default()
    });
    let fast = dry(&l);
    l.performance.as_mut().unwrap().filter_release_ms = 2000.;
    let slow = dry(&l);
    assert!(fast[..BEAT] == slow[..BEAT] && fast[BEAT..] != slow[BEAT..]);
    l.performance.as_mut().unwrap().sustain = 0.;
    assert!(dry(&l)[BEAT / 2..].iter().all(|x| *x == [0.; 2]));
}

#[test]
fn zero_glide_does_not_switch_drive_on_the_ringing_filter_in_one_sample() {
    let mut l = layer("round");
    let patch = l.synth.as_mut().unwrap();
    patch.drive = 1.;
    patch.lfo_depth = 0.;
    l.performance = Some(Performance {
        legato: true,
        scoop: 0.,
        ..Performance::default()
    });
    l.lanes = vec![
        lane(Param::CutoffHz, 55., 55.),
        lane(Param::Resonance, 1., 1.),
    ];
    l.notes = vec![note(0., 1., 33)];
    let held = dry(&l);
    // Eleven 55 Hz cycles: the resonant low-pass is carrying a large signal.
    let at = BEAT * 4 / 5;
    l.notes = vec![note(0., 0.8, 33), note(0.8, 0.2, 108)];
    let jump = dry(&l);
    assert!(jump[..at] == held[..at]);
    assert!(held[at][0].abs() > 0.25);
    // Only the new excitation through the two integrators should differ.
    let residual = (jump[at][0] - held[at][0]).abs();
    assert!(residual < 0.00005, "join residual {residual}");
    assert!(jump[at + SLEW..] != held[at + SLEW..]);
}

#[test]
fn interrupted_glide_continues_from_current_pitch() {
    let mut key = Slide::new(60.);
    key.join(100, 72., 400);
    key.join(200, 51., 400);
    assert_eq!(key.at(200), 63.);
    assert_eq!(key.at(400), 57.);
    key.join(400, 66., 0);
    assert_eq!(key.at(400), 66.);
}

#[test]
fn clean_center_has_no_pitch_modulation_and_no_detuned_side_or_sub() {
    for name in ["velvet", "poly", "round"] {
        let mut l = layer(name);
        l.synth.as_mut().unwrap().lfo_depth = 0.;
        l.performance = Some(Performance {
            drift: 0.,
            scoop: 0.,
            stack: if name == "round" { 1. } else { 0. },
            ..Performance::default()
        });
        let clean = dry(&l);
        assert!(clean.iter().all(|x| x[0] == x[1]));
        if name != "round" {
            l.synth.as_mut().unwrap().detune_cents = 30.;
            assert!(clean == dry(&l));
            l.performance.as_mut().unwrap().stack = 1.;
            assert!(clean != dry(&l));
            l.performance.as_mut().unwrap().stack = 0.;
        }
        let c = Controls::new(&l);
        let mut voice = Voice::new(&note(0., 1., 69), BEAT, 37, &c);
        let mut phase = if c.bass {
            voice.phase
        } else {
            voice.bank[0].phase
        };
        for i in 0..BEAT {
            voice.tick(&mut [0.; 2], i, 0.75, &c);
            phase = (phase + 440. / RATE as f64).fract();
            assert_eq!(
                phase,
                if c.bass {
                    voice.phase
                } else {
                    voice.bank[0].phase
                }
            );
        }
        l.performance.as_mut().unwrap().scoop = 1.;
        assert!(clean != dry(&l));
        l.performance.as_mut().unwrap().scoop = 0.;
        l.performance.as_mut().unwrap().drift = 1.;
        assert!(clean != dry(&l));
    }
}

#[test]
fn gear_long_render_against_integer_frame_oracle() {
    use std::f64::consts::TAU;
    assert_eq!(RATE, 48_000);
    let mut l = layer("poly");
    l.performance = Some(Performance {
        gear_num: 7,
        gear_den: 3,
        gear_phase: 0.125,
        gear_mix: 1.,
        ..Performance::default()
    });
    let c = Controls::new(&l);
    let gate = 120 * 48_000;
    let mut voice = Voice::new(&note(0., 1., 69), gate, 42, &c);
    let mut worst = 0_f64;
    let mut drift = 0_f64;
    let mut control = 0_f64;
    let now = std::time::Instant::now();
    for i in 0..gate {
        let mut frame = [0.; 2];
        voice.tick(&mut frame, i, 0.5, &c);
        let n = (i + 1) as u64;
        let master = (n * 440 % 48_000) as f64 / 48_000.;
        let slave = (n * 440 * 7 % 144_000) as f64 / 144_000. + 0.125;
        let (a, b) = voice.gear.phases(&c.p);
        for delta in [a - master, b - slave] {
            drift = drift.max((delta - delta.round()).abs());
        }
        let gain = 0.32 * (98. / 127.) * f64::from(c.amp.at(i, gate, c.amp.tail));
        let pair = |s| gain * 0.5 * ((TAU * master).sin() + f64::sin(TAU * s));
        let expected = pair(slave);
        assert_eq!(frame[0], frame[1]);
        worst = worst.max((f64::from(frame[0]) - expected).abs());
        // Negative control: even an f64 clock drifts at rounded f32 Hz.
        let free = n as f64 * f64::from(440_f32 * 7. / 3.) / 48_000. + 0.125;
        control = control.max((pair(free) - expected).abs());
    }
    println!(
        "120s 7:3 max drift {drift:e} cycles, sample error {worst:e}, free {control:e}, {:?}",
        now.elapsed()
    );
    assert!(drift < 1e-14 && worst < 1e-7 && control > 1e-3);
}

#[test]
fn gear_silent_settings_preserve_locked_bass_and_high_ratios_do_not_fold() {
    let mut l = layer("round");
    let original = dry(&l);
    let mut p = Performance {
        gear_num: 16,
        gear_phase: 0.25,
        ..Performance::default()
    };
    l.performance = Some(p);
    assert!(original == dry(&l));
    p.gear_mix = 1.;
    l.performance = Some(p);
    let linked = dry(&l);
    assert!(linked != original && linked.iter().all(|f| f[0] == f[1]));
    let mut clock = gear::Clock::default();
    for n in 1..=480 {
        let expected = 0.5 * (TAU * n as f32 / 24.).sin();
        assert!((clock.tick(2000., &p) - expected).abs() < 1e-5);
    }
}

#[test]
fn gear_overlap_is_the_sum_of_independent_voices() {
    for gear_mix in [0.4, 1.] {
        let mut l = layer("poly");
        l.performance = Some(Performance {
            gear_mix,
            gear_num: 7,
            gear_den: 3,
            ..Performance::default()
        });
        l.notes = vec![note(0., 1., 60), note(0.25, 1., 67)];
        let chord = dry(&l);
        let second = l.notes.pop().unwrap();
        let a = dry(&l);
        l.notes = vec![second];
        let b = dry(&l);
        for i in 0..FRAMES {
            assert_eq!(chord[i], [a[i][0] + b[i][0], a[i][1] + b[i][1]]);
        }
    }
}

#[test]
fn gear_round_fundamental_across_attacks_and_sustain() {
    // 33 A1 cycles and 77 linked cycles per window, no spectral leakage
    // between the two sines. Vary onset seeds as the scheduler does.
    let window = RATE * 3 / 5;
    let gate = 20 * window;
    let n = note(0., 48., 33);
    for stable in [false, true] {
        let mut l = layer("round");
        l.performance = Some(Performance {
            stable,
            gear_num: 7,
            gear_den: 3,
            gear_phase: 0.125,
            gear_mix: 0.4,
            ..Performance::default()
        });
        let c = Controls::new(&l);
        let mut low = f64::INFINITY;
        let mut high = 0_f64;
        for attack in 0..4 {
            let seed = voices::variation(42, &n, attack * (gate + RATE), stable);
            let mut voice = Voice::new(&n, gate, seed, &c);
            for block in 0..if attack == 0 { 20 } else { 1 } {
                let (mut a, mut b) = (0., 0.);
                for i in 0..window {
                    let mut frame = [0.; 2];
                    voice.tick(&mut frame, block * window + i, 0.5, &c);
                    assert_eq!(frame[0], frame[1]);
                    let phase = std::f64::consts::TAU * 55. * i as f64 / RATE as f64;
                    a += f64::from(frame[0]) * phase.sin();
                    b += f64::from(frame[0]) * phase.cos();
                }
                let magnitude = 2. * a.hypot(b) / window as f64;
                low = low.min(magnitude);
                high = high.max(magnitude);
            }
        }
        println!("round A1 mix 0.4 stable={stable}: fundamental {low}..{high}");
        assert!(low > 0.30 && high < 1.05 * low);
    }
}

/// The bottom of `round` and every oscillator that does not drift keep step with
/// the gear, which is exact, through a note of two minutes.
#[test]
fn oscillators_and_gear_stay_in_step_through_a_long_note() {
    for (name, key) in [("round", 68), ("round", 33), ("poly", 68)] {
        let mut l = layer(name);
        l.synth.as_mut().unwrap().detune_cents = 0.;
        l.performance = Some(Performance {
            drift: 0.,
            scoop: 0.,
            gear_num: 1,
            gear_den: 1,
            gear_mix: 0.45,
            ..Performance::default()
        });
        let c = Controls::new(&l);
        let gate = 120 * RATE;
        let mut voice = Voice::new(&note(0., 1., key), gate, 42, &c);
        let phase = |v: &Voice| if c.bass { v.phase } else { v.bank[0].phase };
        let first = phase(&voice);
        for i in 0..gate {
            voice.tick(&mut [0.; 2], i, 0.5, &c);
        }
        let apart = phase(&voice) - first - voice.gear.phases(&c.p).0;
        let apart = (apart - apart.round()).abs();
        assert!(apart < 1e-6, "{name} {key}: {apart} of a turn");
    }
}

#[test]
fn gear_linked_fade_subsonic_ratio_and_cancellation() {
    use std::f64::consts::TAU;
    for (hz, num, den, offset, level) in [
        (4500., 4, 1, 0., 1.),
        (5000., 4, 1, 0., 0.5),
        (5500., 4, 1, 0., 0.),
        (41., 1, 16, 0., 1.),
        (440., 1, 1, 0.5, 1.),
    ] {
        let p = Performance {
            gear_num: num,
            gear_den: den,
            gear_phase: offset,
            gear_mix: 1.,
            ..Performance::default()
        };
        let mut clock = gear::Clock::default();
        for n in 1..=RATE {
            let phase = hz * n as f64 / RATE as f64;
            let linked = phase * f64::from(num) / f64::from(den) + offset;
            let expected = 0.5 * ((TAU * phase).sin() + level * (TAU * linked).sin());
            let sample = f64::from(clock.tick(hz as f32, &p));
            assert!((sample - expected).abs() < 1e-7);
            if offset == 0.5 {
                assert!(sample.abs() < 1e-7);
            }
        }
    }
}

#[test]
fn wet_phase_tracks_pitch_from_attack_through_glide_and_release() {
    let mut l = layer("poly");
    l.notes = vec![note(0.25, 0.5, 69), note(0.75, 0.5, 81)];
    l.performance = Some(Performance {
        legato: true,
        glide_ms: 50.,
        drift: 1.,
        ..Performance::default()
    });
    let synth = l.synth.as_mut().unwrap();
    synth.detune_cents = 30.;
    synth.lfo_target = Target::Pitch;
    synth.lfo_wave = Wave::Sine;
    synth.lfo_depth = 1.;
    synth.lfo_hz = 4.;
    l.lanes = vec![
        lane(Param::PitchSemitones, 5., 5.),
        lane(Param::RingMix, 1., 1.),
    ];
    let amp = Controls::new(&l).amp;
    let audio = dry(&l);
    l.lanes.pop();
    let p = l.performance.as_mut().unwrap();
    p.gear_mix = 1.;
    p.gear_num = 7;
    p.gear_den = 3;
    p.gear_phase = 0.125;
    let gears = dry(&l);
    let mut cycles = 0.;
    for (now, frame) in audio.iter().enumerate().skip(3000) {
        let glide = (now.saturating_sub(9000) as f32 / 2400.).min(1.);
        let wave = (TAU * (now % BEAT) as f32 * (1. / BEAT as f32)).sin();
        let hz =
            frequency(69. + 12. * glide) * ((wave * 45. / 1200.).exp2() * (5_f32 / 12.).exp2());
        cycles += f64::from(hz) / RATE as f64;
        let phase = std::f64::consts::TAU * cycles;
        let gain = 0.32 * (98. / 127.) * amp.at(now - 3000, BEAT, amp.tail);
        let expected = gain * (phase.sin() * (2. * phase).cos()) as f32;
        assert!((frame[0] - expected).abs() < 2e-5, "frame {now}");
        // Compare both audible phases together, including scheduler joins.
        let linked = phase * 7. / 3. + std::f64::consts::FRAC_PI_4;
        let pair = gain * 0.5 * (phase.sin() + linked.sin()) as f32;
        assert!((gears[now][0] - pair).abs() < 2e-5, "gear frame {now}");
    }
    assert!(audio[15000..].iter().any(|x| x[0].abs() > 0.01));
    assert!(gears[15000..].iter().any(|x| x[0].abs() > 0.01));
}

#[test]
fn wet_carrier_caps_after_max_bend_and_pitch_lfo() {
    let mut l = layer("poly");
    l.notes = vec![note(0., 1., 127)];
    let synth = l.synth.as_mut().unwrap();
    synth.lfo_target = Target::Pitch;
    synth.lfo_depth = 1.;
    synth.lfo_hz = 12.;
    synth.attack_ms = 5.;
    l.performance = Some(Performance {
        sustain: 1.,
        ..Performance::default()
    });
    l.lanes = vec![
        lane(Param::PitchSemitones, 12., 12.),
        lane(Param::ModRatio, 16., 16.),
        lane(Param::AmDepth, 1., 1.),
    ];
    let audio = dry(&l);
    // Integer cycles on the sustain plateau. 16 + 20 kHz would fold to 12 kHz.
    let bin = |hz: f64| {
        let (mut a, mut b) = (0., 0.);
        for (i, frame) in audio[BEAT / 2..BEAT].iter().enumerate() {
            let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin_cos();
            a += f64::from(frame[0]) * sin;
            b += f64::from(frame[0]) * cos;
        }
        4. * a.hypot(b) / BEAT as f64
    };
    let gain = 0.32 * 98. / 127.;
    assert!((bin(16000.) - gain * 0.5).abs() < 1e-6);
    assert!((bin(4000.) - gain * 0.25).abs() < 1e-6);
    assert!(bin(12000.) < 1e-6);
    println!("max pitch AM folded 12kHz={:e}", bin(12000.));
    l.lanes.truncate(1);
    l.performance.as_mut().unwrap().gear_mix = 1.;
    // Unity ratio, zero offset: the two sines reproduce the capped master.
    let amp = Controls::new(&l).amp;
    for (i, frame) in dry(&l).iter().take(BEAT).enumerate() {
        let phase = std::f64::consts::TAU * (i + 1) as f64 / 3.;
        let expected = gain * f64::from(amp.at(i, BEAT, amp.tail)) * phase.sin();
        assert!((f64::from(frame[0]) - expected).abs() < 1e-7);
    }
}

#[test]
fn simultaneous_extreme_sweeps_remain_finite_at_both_pitch_limits() {
    for name in ["velvet", "round", "poly"] {
        let mut l = layer(name);
        l.notes = vec![note(0., 1., 0), note(0., 1., 127)];
        l.performance = Some(Performance {
            filter_octaves: -5.,
            filter_attack_ms: 1.,
            filter_decay_ms: 1.,
            ..Performance::default()
        });
        l.lanes = vec![
            lane(Param::PitchSemitones, 12., -12.),
            lane(Param::CutoffHz, 35., 16000.),
            lane(Param::Resonance, 1., 1.),
            lane(Param::DetuneCents, 30., 0.),
            lane(Param::Drive, 1., 0.),
            lane(Param::LfoHz, 0.01, 12.),
            lane(Param::LfoDepth, 1., 0.),
        ];
        if name == "velvet" {
            l.lanes.push(lane(Param::Pwm, 1., 0.));
        }
        assert!(dry(&l).iter().flatten().any(|x| x.abs() > 0.001));
        l.lanes.extend([
            lane(Param::ModRatio, 16., 0.25),
            lane(Param::AmDepth, 0., 1.),
            lane(Param::RingMix, 0., 1.),
            lane(Param::FmIndex, 2., 0.),
        ]);
        assert!(dry(&l).iter().flatten().any(|x| x.abs() > 0.001));
    }
}

#[test]
fn pwm_edge_uses_displacement_and_high_register_fades_to_the_fundamental() {
    let mut osc = Osc::new(&mut Noise(123), 0.);
    osc.phase = 0.49125;
    osc.offset = 0.;
    osc.shaped(120., 0., 1., 0.49, 0.01);
    let moved = osc.shaped(120., 0., 1., 0.50475, 0.02);
    let edge = ramp(osc.phase as f32, 120. * DT) - moved;
    // The shifted edge just wrapped, by ~0.001 cycle out of a ~0.017 step.
    // Using only the carrier increment would leave it near -0.64.
    assert!(edge.abs() < 0.14, "{edge}");
    for i in 0..1024 {
        let x = osc.shaped(8200., i as f32 * DT, 0.9, 0.42, 0.07);
        assert!((x + 0.73 * (osc.phase as f32 * TAU).sin()).abs() < 0.000001);
    }
}
