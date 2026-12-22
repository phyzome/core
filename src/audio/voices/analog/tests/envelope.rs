//! The modulation envelope (m1) and velocity (v1), judged on whole dry layer
//! renders. Amounts are compared with controls that already sound: a lane, a
//! set value, the filter envelope, or a sine whose phase is known.
use super::*;

pub(super) const VOICES: [&str; 3] = ["poly", "round", "velvet"];
/// Held at every frame, so a voice's own cutoff and resonance are constants.
pub(super) const CC: f32 = 0.5;

pub(super) fn render(l: &Layer, frames: usize) -> Vec<Stereo> {
    let mut audio = vec![[0.; 2]; frames];
    voices::perform(&mut audio, &vec![CC; frames], l, BEAT as f64, 42);
    assert!(
        audio
            .iter()
            .flatten()
            .all(|x| x.is_finite() && x.abs() < 32.),
        "{}: out of bounds",
        l.voice
    );
    audio
}

/// One held note with a still pitch: no drift, scoop or LFO movement.
pub(super) fn still(voice: &str, key: u8, len: f64) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![note(0., len, key)];
    let synth = l.synth.as_mut().unwrap();
    synth.lfo_depth = 0.;
    synth.detune_cents = 0.;
    synth.pwm = synth.pwm.map(|_| 0.);
    l.performance = Some(Performance {
        drift: 0.,
        scoop: 0.,
        ..Performance::default()
    });
    l
}

pub(super) fn with(l: &Layer, edit: impl FnOnce(&mut Performance)) -> Layer {
    let mut l = l.clone();
    edit(l.performance.get_or_insert_default());
    l
}

/// The filter envelope's shape, written out: `i` frames after the attack of a
/// note held for `gate` frames; times in milliseconds.
pub(super) fn shape(i: usize, gate: usize, [a, d, s, r]: [f64; 4]) -> f64 {
    let ms = RATE as f64 / 1000.;
    let smooth = |u: f64| {
        let x = u.clamp(0., 1.);
        x * x * (3. - 2. * x)
    };
    let held = i.min(gate) as f64;
    let mut level = smooth(held / (a * ms));
    if s < 1. && held > a * ms {
        level = 1. - (1. - s) * smooth((held - a * ms) / (d * ms));
    }
    let tail = (r * ms).round();
    level * smooth(((gate as f64 + tail) - i as f64).max(0.) / tail)
}

/// The note level of an oscillator or operator heard at full share.
pub(super) fn gain(l: &Layer, i: usize, gate: usize, vel: f64) -> f64 {
    let synth = l.synth.unwrap();
    let p = l.performance.unwrap_or_default();
    let amp = [synth.attack_ms, p.decay_ms, p.sustain, synth.release_ms];
    let level = if l.voice == "round" { 0.49 } else { 0.32 };
    level * vel * shape(i, gate, amp)
}

/// The same layer with every new amount back at zero, to show that a render
/// compared here does hear them.
pub(super) fn unrouted(l: &Layer) -> Layer {
    with(l, |p| {
        p.mod_pitch_semitones = 0.;
        p.mod_cutoff_octaves = 0.;
        p.mod_resonance = 0.;
        p.mod_level_db = 0.;
        p.mod_fm_index = 0.;
        p.vel_cutoff_octaves = 0.;
        p.vel_fm_index = 0.;
        p.noise_level = 0.;
    })
}

pub(super) fn set_envelope(p: &mut Performance, [a, d, s, r]: [f64; 4]) {
    p.mod_attack_ms = a;
    p.mod_decay_ms = d;
    p.mod_sustain = s;
    p.mod_release_ms = r;
}

fn set_filter_envelope(p: &mut Performance, [a, d, s, r]: [f64; 4]) {
    p.filter_attack_ms = a;
    p.filter_decay_ms = d;
    p.filter_sustain = s;
    p.filter_release_ms = r;
}

pub(super) fn peak(audio: &[Stereo]) -> f32 {
    audio.iter().flatten().fold(0., |a, x| a.max(x.abs()))
}

/// Equal up to `tolerance` of the expected peak.
pub(super) fn close(actual: &[Stereo], expected: &[Stereo], tolerance: f32, what: &str) {
    let scale = peak(expected);
    assert!(scale > 0.001, "{what}: silent reference");
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        for ch in 0..2 {
            assert!(
                (a[ch] - b[ch]).abs() <= tolerance * scale,
                "{what}: frame {i} is {} not {} (peak {scale})",
                a[ch],
                b[ch]
            );
        }
    }
}

/// The two differ by more than rounding somewhere.
pub(super) fn differs(a: &[Stereo], b: &[Stereo], what: &str) {
    let least = 0.01 * peak(b).max(peak(a));
    assert!(
        a.iter()
            .zip(b)
            .any(|(x, y)| (x[0] - y[0]).abs() > least.max(1e-6)),
        "{what}: no audible difference"
    );
}

/// Amplitude of one frequency in the left channel, Hann windowed.
pub(super) fn partial(audio: &[Stereo], hz: f64) -> f64 {
    let n = audio.len() as f64;
    let (mut a, mut b, mut sum) = (0., 0., 0.);
    for (i, frame) in audio.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n).cos();
        let (sin, cos) = (std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin_cos();
        a += w * f64::from(frame[0]) * sin;
        b += w * f64::from(frame[0]) * cos;
        sum += w;
    }
    2. * a.hypot(b) / sum
}

/// Envelope times: attack, decay, sustain, release.
const PLUCK: [f64; 4] = [1., 80., 0., 40.];
const SWELL: [f64; 4] = [60., 120., 0.4, 90.];
const HELD_OPEN: [f64; 4] = [1., 1., 1., 3000.];
/// Note length in beats (250 ms each) with its envelope: whole, ending during
/// the attack, during the decay, releasing longer and shorter than the note.
const CASES: [(f64, [f64; 4]); 5] = [
    (1., [10., 100., 0.5, 50.]),
    (0.02, [20., 300., 0., 100.]),
    (0.25, [10., 300., 0.2, 3000.]),
    (1., [5., 20., 0.8, 10.]),
    (1., [200., 200., 1., 200.]),
];

/// `moved` is `flat` raised by `db(frame)` decibels, sample for sample.
fn raised(moved: &[Stereo], flat: &[Stereo], db: impl Fn(usize) -> f64, what: &str) {
    assert!(peak(flat) > 0.001, "{what}: silent");
    for (i, (a, b)) in moved.iter().zip(flat).enumerate() {
        let factor = 10_f64.powf(db(i) / 20.) as f32;
        for ch in 0..2 {
            let expected = b[ch] * factor;
            // A few f32 roundings, plus one part in 10^4 for the gain itself.
            assert!(
                (a[ch] - expected).abs() <= 2e-4 * expected.abs() + 2e-6,
                "{what}: frame {i} is {} not {expected}",
                a[ch]
            );
        }
    }
}

#[test]
fn m1_unused_envelope_and_velocity_settings_change_no_sample() {
    for voice in VOICES {
        let mut l = layer(voice);
        l.notes = vec![note(0., 0.6, 48), note(0.25, 0.5, 84)];
        let plain = render(&l, 40_000);
        let mut idle = with(&l, |p| {
            set_envelope(p, [70., 40., 0.7, 2000.]);
            p.vel_mod_amount = 1.;
            p.noise_attack_ms = 3.;
            p.noise_decay_ms = 4000.;
            p.mod_filter = 0.;
        });
        assert!(render(&idle, 40_000) == plain, "{voice}");
        idle.performance.as_mut().unwrap().legato = true;
        let joined = with(&l, |p| p.legato = true);
        assert!(
            render(&idle, 40_000) == render(&joined, 40_000),
            "{voice} legato"
        );
    }
}

#[test]
fn m1_level_follows_the_envelope_in_decibels_on_every_note_shape() {
    for voice in VOICES {
        for (key, (len, env), amount) in [
            (24, CASES[0], -24.),
            (60, CASES[0], 24.),
            (60, CASES[1], 12.),
            (96, CASES[2], -12.),
            (48, CASES[3], 18.),
            (108, CASES[4], -6.),
        ] {
            let mut l = still(voice, key, len);
            l.performance.as_mut().unwrap().scoop = 1.;
            let l = with(&l, |p| set_envelope(p, env));
            let gate = (len * BEAT as f64).round() as usize;
            let flat = render(&l, 48_000);
            let moved = render(&with(&l, |p| p.mod_level_db = amount), 48_000);
            raised(
                &moved,
                &flat,
                |i| amount * shape(i, gate, env),
                &format!("{voice} key {key} len {len} {env:?}"),
            );
        }
    }
}

#[test]
fn m1_level_moves_the_operator_and_the_gear_tone_too() {
    for voice in VOICES {
        for (name, l) in [
            ("ring", {
                let mut l = still(voice, 57, 1.);
                l.lanes = vec![lane(Param::RingMix, 1., 1.)];
                l
            }),
            ("half fm", {
                let mut l = still(voice, 57, 1.);
                l.lanes = vec![lane(Param::FmIndex, 0.5, 0.5)];
                l
            }),
            ("gear", with(&still(voice, 57, 1.), |p| p.gear_mix = 1.)),
        ] {
            let env = SWELL;
            let l = with(&l, |p| set_envelope(p, env));
            let flat = render(&l, 40_000);
            let moved = render(&with(&l, |p| p.mod_level_db = -18.), 40_000);
            raised(
                &moved,
                &flat,
                |i| -18. * shape(i, BEAT, env),
                &format!("{voice} {name}"),
            );
        }
    }
}

#[test]
fn m1_the_envelope_never_lengthens_the_note() {
    for voice in VOICES {
        let l = still(voice, 60, 0.5);
        let release = (l.synth.unwrap().release_ms * RATE as f64 / 1000.).round() as usize;
        let end = BEAT / 2 + release;
        let long = with(&l, |p| {
            set_envelope(p, HELD_OPEN);
            p.mod_level_db = 24.;
            p.mod_cutoff_octaves = 5.;
            p.mod_resonance = 1.;
            p.mod_pitch_semitones = 12.;
        });
        let audio = render(&long, end + 48_000);
        assert!(peak(&audio) > 0.001);
        assert!(audio[end..].iter().all(|f| *f == [0.; 2]), "{voice}");
    }
}

#[test]
fn m1_a_legato_join_does_not_restart_and_each_new_strike_does() {
    for voice in VOICES {
        let env = [40., 150., 0.3, 100.];
        let mut l = still(voice, 48, 1.);
        // Joined twice, then a fresh strike after a rest.
        l.notes = vec![
            note(0., 0.5, 48),
            note(0.5, 0.5, 55),
            note(0.9, 0.3, 60),
            note(1.5, 0.5, 52),
        ];
        let l = with(&l, |p| {
            p.legato = true;
            p.glide_ms = 30.;
            set_envelope(p, env);
        });
        let gate = BEAT * 6 / 5;
        let second = BEAT * 3 / 2;
        let flat = render(&l, 48_000);
        let moved = render(&with(&l, |p| p.mod_level_db = -24.), 48_000);
        // The second strike's few milliseconds of cross-fade are left out.
        let db = |i: usize| {
            if i < second {
                -24. * shape(i, gate, env)
            } else {
                -24. * shape(i - second, BEAT / 2, env)
            }
        };
        raised(
            &moved[..second],
            &flat[..second],
            db,
            &format!("{voice} join"),
        );
        let from = second + SLEW;
        raised(
            &moved[from..],
            &flat[from..],
            |i| db(i + from),
            &format!("{voice} restrike"),
        );
    }
}

#[test]
fn m1_overlapping_notes_each_have_their_own_envelope() {
    for voice in VOICES {
        let mut l = with(&still(voice, 48, 1.), |p| {
            set_envelope(p, [30., 90., 0.2, 60.]);
            p.mod_level_db = 12.;
            p.mod_pitch_semitones = 5.;
            p.mod_cutoff_octaves = -2.;
            p.mod_resonance = 0.4;
        });
        let mut second = note(0.4, 0.8, 67);
        second.vel = 40;
        l.notes = vec![note(0., 1., 48), second];
        let both = render(&l, 40_000);
        differs(&both, &render(&unrouted(&l), 40_000), voice);
        l.notes.pop();
        let a = render(&l, 40_000);
        l.notes = vec![second];
        let b = render(&l, 40_000);
        let sum: Vec<Stereo> = a
            .iter()
            .zip(&b)
            .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
            .collect();
        close(&both, &sum, 1e-6, voice);
    }
}

/// The gear tone at 1:1 is a pure sine, so its phase tells the pitch of every
/// frame. `semitones` is the whole movement expected at a frame.
fn sine_at(l: &Layer, gate: usize, semitones: impl Fn(usize) -> f64, what: &str) {
    let audio = render(l, 40_000);
    let key = f64::from(l.notes[0].key);
    let mut cycles = 0.;
    for (i, frame) in audio.iter().enumerate() {
        let hz = 440. * ((key - 69. + semitones(i)) / 12.).exp2();
        cycles += hz / RATE as f64;
        let g = gain(l, i, gate, 98. / 127.);
        let expected = g * (std::f64::consts::TAU * cycles).sin();
        // f32 pitch arithmetic drifts below this; a wrong contour does not.
        assert!(
            (f64::from(frame[0]) - expected).abs() < 3e-3,
            "{what}: frame {i} is {} not {expected}",
            frame[0]
        );
    }
}

#[test]
fn m1_pitch_moves_by_amount_times_envelope() {
    for voice in VOICES {
        for (key, (len, env), amount) in [
            (24, CASES[0], 12.),
            (60, CASES[1], -12.),
            (60, CASES[2], 7.),
            (108, CASES[0], -5.),
        ] {
            let l = with(&still(voice, key, len), |p| {
                set_envelope(p, env);
                p.mod_pitch_semitones = amount;
                p.gear_mix = 1.;
            });
            let gate = (len * BEAT as f64).round() as usize;
            sine_at(
                &l,
                gate,
                |i| amount * shape(i, gate, env),
                &format!("{voice} key {key} {env:?}"),
            );
        }
    }
}

#[test]
fn m1_pitch_adds_to_the_pitch_lane_and_the_pitch_lfo() {
    for voice in VOICES {
        let mut l = still(voice, 57, 1.);
        let synth = l.synth.as_mut().unwrap();
        synth.lfo_target = Target::Pitch;
        synth.lfo_wave = Wave::Sine;
        synth.lfo_depth = 1.;
        synth.lfo_hz = 5.;
        l.lanes = vec![lane(Param::PitchSemitones, 3., 3.)];
        let l = with(&l, |p| {
            set_envelope(p, SWELL);
            p.mod_pitch_semitones = 7.;
            p.gear_mix = 1.;
        });
        sine_at(
            &l,
            BEAT,
            |i| {
                let lfo = (std::f64::consts::TAU * 5. * i as f64 / RATE as f64).sin();
                // The pitch LFO reaches 45 cents at full depth.
                3. + 0.45 * lfo + 7. * shape(i, BEAT, SWELL)
            },
            voice,
        );
    }
}

#[test]
fn m1_pitch_moves_every_oscillator_sub_and_filter_as_a_pitch_lane_does() {
    for voice in VOICES {
        for (key, st) in [(36, 12.), (60, -7.), (72, 5.)] {
            let l = still(voice, key, 4.);
            let mut laned = l.clone();
            laned.lanes = vec![lane(Param::PitchSemitones, st, st)];
            let moved = with(&l, |p| {
                set_envelope(p, HELD_OPEN);
                p.mod_pitch_semitones = st;
            });
            let a = render(&moved, 48_000);
            let b = render(&laned, 48_000);
            let hz = 440. * ((f64::from(key) - 69. + st) / 12.).exp2();
            let window = 9_600..43_200;
            let top = partial(&b[window.clone()], hz);
            assert!(top > 0.01, "{voice} {key}: no fundamental");
            // Half steps take in the sub an octave below. Only the phase
            // differs (by the 1 ms attack), so levels match within 0.5 dB.
            for half in 1..=16 {
                let f = hz * f64::from(half) / 2.;
                let want = partial(&b[window.clone()], f);
                let got = partial(&a[window.clone()], f);
                if want > 0.02 * top {
                    let db = 20. * (got / want).log10();
                    assert!(db.abs() < 0.5, "{voice} {key} {st}: {f} Hz off {db} dB");
                }
            }
        }
    }
}

#[test]
fn m1_pitch_moves_the_operator_with_the_carrier() {
    for voice in VOICES {
        let mut l = still(voice, 57, 1.);
        l.lanes = vec![lane(Param::RingMix, 1., 1.)];
        let l = with(&l, |p| {
            set_envelope(p, SWELL);
            p.mod_pitch_semitones = 7.;
        });
        let audio = render(&l, 40_000);
        let mut cycles = 0.;
        for (i, frame) in audio.iter().enumerate() {
            let st = 7. * shape(i, BEAT, SWELL);
            cycles += 220. * (st / 12.).exp2() / RATE as f64;
            let phase = std::f64::consts::TAU * cycles;
            let expected = gain(&l, i, BEAT, 98. / 127.) * phase.sin() * (2. * phase).cos();
            assert!(
                (f64::from(frame[0]) - expected).abs() < 3e-3,
                "{voice}: frame {i}"
            );
        }
    }
}

/// Notes away from the middle that overlap, join and stop short.
fn phrase(voice: &str, legato: bool) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![
        note(0., 0.6, 36),
        note(0.3, 0.6, 72),
        note(1.2, 0.02, 60),
        note(1.5, 0.3, 96),
    ];
    l.performance = Some(Performance {
        legato,
        ..Performance::default()
    });
    l
}

#[test]
fn m1_cutoff_alone_sounds_as_the_filter_envelope_with_the_same_times() {
    for voice in VOICES {
        for legato in [false, true] {
            for (env, amount) in [(PLUCK, 3.), (SWELL, -5.), ([20., 300., 0.6, 500.], 5.)] {
                for set in [None, Some(600.)] {
                    let mut l = phrase(voice, legato);
                    l.synth.as_mut().unwrap().cutoff_hz = set;
                    let filter = with(&l, |p| {
                        set_filter_envelope(p, env);
                        p.filter_octaves = amount;
                    });
                    let own = with(&l, |p| {
                        set_envelope(p, env);
                        p.mod_cutoff_octaves = amount;
                    });
                    let what = format!("{voice} {legato} {env:?} {amount} {set:?}");
                    let expected = render(&filter, 40_000);
                    differs(&expected, &render(&l, 40_000), &what);
                    close(&render(&own, 40_000), &expected, 2e-4, &what);
                }
            }
        }
    }
}

#[test]
fn m1_cutoff_adds_to_the_filter_envelope_and_lfo_before_the_limits() {
    for voice in VOICES {
        for set in [None, Some(9000.)] {
            let mut l = phrase(voice, false);
            let synth = l.synth.as_mut().unwrap();
            synth.cutoff_hz = set;
            synth.lfo_depth = 1.;
            synth.lfo_hz = 6.;
            synth.lfo_target = Target::Filter;
            let run = |filter: f64, own: f64, a: [f64; 4], b: [f64; 4]| {
                render(
                    &with(&l, |p| {
                        set_filter_envelope(p, a);
                        set_envelope(p, b);
                        p.filter_octaves = filter;
                        p.mod_cutoff_octaves = own;
                    }),
                    40_000,
                )
            };
            let what = format!("{voice} {set:?}");
            close(
                &run(2., 1.5, SWELL, SWELL),
                &run(3.5, 0., SWELL, SWELL),
                2e-4,
                &what,
            );
            // Opposite amounts cancel however far each alone would go.
            close(
                &run(5., -5., SWELL, SWELL),
                &run(0., 0., SWELL, SWELL),
                2e-4,
                &what,
            );
            // Two different envelopes: the sum does not care which is which.
            close(
                &run(3., 3., PLUCK, SWELL),
                &run(3., 3., SWELL, PLUCK),
                2e-4,
                &what,
            );
            differs(
                &run(3., 3., PLUCK, SWELL),
                &run(3., 0., PLUCK, SWELL),
                &what,
            );
        }
    }
}

/// Past the first 100 ms an envelope with 1 ms stages sits at its sustain, and
/// the filters have forgotten the way there.
pub(super) const SETTLED: std::ops::Range<usize> = 4_800..BEAT;

#[test]
fn m1_cutoff_is_amount_times_envelope_octaves_on_a_set_or_laned_cutoff() {
    for voice in VOICES {
        for (key, amount, sustain) in [(36, 2., 1.), (60, -2., 0.5), (96, 1.5, 0.5)] {
            let l = still(voice, key, 1.);
            let moved = with(&l, |p| {
                set_envelope(p, [1., 1., sustain, 100.]);
                p.mod_cutoff_octaves = amount;
            });
            let hz = 800. * (amount * sustain).exp2();
            let mut expected = l.clone();
            expected.lanes = vec![lane(Param::CutoffHz, hz, hz)];
            let expected = render(&expected, FRAMES);
            let mut set = moved.clone();
            set.synth.as_mut().unwrap().cutoff_hz = Some(800.);
            let mut laned = moved.clone();
            laned.lanes = vec![lane(Param::CutoffHz, 800., 800.)];
            for (name, l) in [("set", set), ("lane", laned)] {
                close(
                    &render(&l, FRAMES)[SETTLED],
                    &expected[SETTLED],
                    1e-3,
                    &format!("{voice} {key} {name}"),
                );
            }
        }
    }
}

fn resonant(l: &Layer, value: f64) -> Layer {
    let mut l = l.clone();
    l.synth.as_mut().unwrap().resonance = Some(value);
    l
}

fn resonance_moved(l: &Layer, amount: f64, sustain: f64) -> Layer {
    with(l, |p| {
        set_envelope(p, [1., 1., sustain, 100.]);
        p.mod_resonance = amount;
    })
}

#[test]
fn m1_resonance_moves_from_a_set_or_laned_value_and_is_held_in_range() {
    for voice in VOICES {
        let mut l = still(voice, 48, 1.);
        l.synth.as_mut().unwrap().cutoff_hz = Some(700.);
        for (from, amount, sustain, to) in [
            (0.3, 0.5, 1., 0.8),
            (0.8, -0.5, 1., 0.3),
            (0.2, 0.5, 0.5, 0.45),
            (0.5, 1., 1., 1.),
            (0.5, -1., 1., 0.),
        ] {
            let what = format!("{voice} {from} {amount} {sustain}");
            let expected = render(&resonant(&l, to), FRAMES);
            differs(&expected, &render(&resonant(&l, from), FRAMES), &what);
            let set = resonance_moved(&resonant(&l, from), amount, sustain);
            let mut laned = resonance_moved(&l, amount, sustain);
            laned.lanes = vec![lane(Param::Resonance, from, from)];
            for l in [set, laned] {
                close(
                    &render(&l, FRAMES)[SETTLED],
                    &expected[SETTLED],
                    2e-3,
                    &what,
                );
            }
        }
    }
}

#[test]
fn m1_resonance_moves_from_the_voices_own_value() {
    for voice in VOICES {
        let mut l = still(voice, 48, 1.);
        l.synth.as_mut().unwrap().cutoff_hz = Some(700.);
        let color = 0.48 * l.tone + 0.45 * f64::from(CC) + 0.07 * 98. / 127.;
        let damping = match voice {
            "round" => 1.39 - 0.43 * color,
            "velvet" => 1.32 - 0.53 * color,
            _ => 1.39 - 0.61 * color,
        };
        // The resonance control maps to damping as 1.6 - 1.35 r.
        let own = (1.6 - damping) / 1.35;
        assert!(own > 0.05 && own < 0.7, "{voice}: {own}");
        for amount in [0.25, -0.05] {
            let expected = render(&resonant(&l, own + amount), FRAMES);
            close(
                &render(&resonance_moved(&l, amount, 1.), FRAMES)[SETTLED],
                &expected[SETTLED],
                2e-3,
                &format!("{voice} {amount}"),
            );
        }
    }
}

fn played(l: &Layer, vel: u8) -> Layer {
    let mut l = l.clone();
    l.notes.iter_mut().for_each(|n| n.vel = vel);
    l
}

#[test]
fn v1_cutoff_moves_by_amount_times_velocity_in_octaves() {
    for voice in VOICES {
        for (key, vel, amount) in [(36, 127, 2.), (60, 64, -3.), (96, 20, 4.), (60, 1, 5.)] {
            let l = played(&still(voice, key, 1.), vel);
            let v = f64::from(vel) / 127.;
            let what = format!("{voice} {key} {vel} {amount}");
            let mut expected = l.clone();
            expected.synth.as_mut().unwrap().cutoff_hz = Some(500. * (amount * v).exp2());
            let mut moved = with(&l, |p| p.vel_cutoff_octaves = amount);
            moved.synth.as_mut().unwrap().cutoff_hz = Some(500.);
            close(
                &render(&moved, FRAMES),
                &render(&expected, FRAMES),
                2e-4,
                &what,
            );
            // The voice's own cutoff moves as under a held filter envelope.
            let own = with(&l, |p| p.vel_cutoff_octaves = amount);
            let held = with(&l, |p| {
                set_filter_envelope(p, [1., 1., 1., 100.]);
                p.filter_octaves = amount * v;
            });
            close(
                &render(&own, FRAMES)[SETTLED],
                &render(&held, FRAMES)[SETTLED],
                1e-3,
                &what,
            );
        }
    }
}

#[test]
fn v1_cutoff_adds_to_the_envelopes_before_the_limits() {
    for voice in VOICES {
        let mut l = played(&still(voice, 60, 1.), 127);
        l.synth.as_mut().unwrap().cutoff_hz = Some(9000.);
        let both = with(&l, |p| {
            set_envelope(p, [1., 1., 1., 100.]);
            p.mod_cutoff_octaves = -5.;
            p.vel_cutoff_octaves = 5.;
        });
        let expected = render(&l, FRAMES);
        let half = with(&both, |p| p.vel_cutoff_octaves = 0.);
        differs(&render(&half, FRAMES), &expected, voice);
        close(
            &render(&both, FRAMES)[SETTLED],
            &expected[SETTLED],
            1e-3,
            voice,
        );
    }
}

#[test]
fn v1_overlapping_notes_each_answer_to_their_own_velocity() {
    for voice in VOICES {
        let mut l = with(&still(voice, 48, 1.), |p| {
            p.vel_cutoff_octaves = 3.;
            p.vel_mod_amount = 0.8;
            p.mod_level_db = 12.;
            p.mod_pitch_semitones = 3.;
            set_envelope(p, SWELL);
        });
        let (mut loud, mut soft) = (note(0., 1., 48), note(0.25, 1., 64));
        loud.vel = 127;
        soft.vel = 20;
        l.notes = vec![loud, soft];
        let both = render(&l, 40_000);
        differs(&both, &render(&unrouted(&l), 40_000), voice);
        l.notes = vec![loud];
        let a = render(&l, 40_000);
        l.notes = vec![soft];
        let b = render(&l, 40_000);
        let sum: Vec<Stereo> = a
            .iter()
            .zip(&b)
            .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
            .collect();
        close(&both, &sum, 1e-6, voice);
    }
}

#[test]
fn v1_mod_amount_scales_the_envelope_amounts_by_velocity() {
    for voice in VOICES {
        for (a, vel) in [(1., 1), (1., 64), (0.5, 20), (0.7, 127)] {
            let factor = 1. - a + a * f64::from(vel) / 127.;
            let mut l = played(&still(voice, 55, 0.5), vel);
            l.synth.as_mut().unwrap().cutoff_hz = Some(900.);
            l.synth.as_mut().unwrap().resonance = Some(0.4);
            let l = with(&l, |p| set_envelope(p, [20., 60., 0.5, 80.]));
            type Set = fn(&mut Performance, f64);
            let amounts: [(&str, f64, Set); 4] = [
                ("pitch", -12., |p, x| p.mod_pitch_semitones = x),
                ("cutoff", 4., |p, x| p.mod_cutoff_octaves = x),
                ("resonance", 0.5, |p, x| p.mod_resonance = x),
                ("level", -24., |p, x| p.mod_level_db = x),
            ];
            for (name, amount, set) in amounts {
                let what = format!("{voice} {name} a={a} vel={vel}");
                let scaled = with(&l, |p| {
                    set(p, amount);
                    p.vel_mod_amount = a;
                });
                let expected = render(&with(&l, |p| set(p, amount * factor)), 30_000);
                if factor < 0.5 {
                    differs(
                        &render(&with(&l, |p| set(p, amount)), 30_000),
                        &expected,
                        &what,
                    );
                }
                close(&render(&scaled, 30_000), &expected, 5e-4, &what);
            }
        }
    }
}

#[test]
fn v1_mod_amount_leaves_the_filter_envelope_and_velocity_cutoff_alone() {
    for voice in VOICES {
        let l = with(&played(&still(voice, 60, 1.), 30), |p| {
            p.filter_octaves = 3.;
            p.vel_cutoff_octaves = 2.;
        });
        let scaled = with(&l, |p| p.vel_mod_amount = 1.);
        assert!(render(&scaled, FRAMES) == render(&l, FRAMES), "{voice}");
        // And the velocity amount above does act, so this is no empty match.
        let without = with(&l, |p| p.vel_cutoff_octaves = 0.);
        differs(&render(&without, FRAMES), &render(&l, FRAMES), voice);
    }
}

#[test]
fn v1_velocity_slides_between_legato_notes() {
    for voice in VOICES {
        let mut l = still(voice, 60, 0.5);
        let (mut soft, mut loud) = (note(0., 0.5, 60), note(0.5, 0.5, 60));
        soft.vel = 30;
        loud.vel = 127;
        l.notes = vec![soft, loud];
        let l = with(&l, |p| {
            p.legato = true;
            set_envelope(p, [1., 1., 1., 100.]);
        });
        let at = BEAT / 2;
        let v = |i: usize| {
            let slide = (i.saturating_sub(at) as f64 / SLEW as f64).min(1.);
            30. / 127. + slide * (97. / 127.)
        };
        let flat = render(&l, FRAMES);
        let moved = render(
            &with(&l, |p| {
                p.mod_level_db = 24.;
                p.vel_mod_amount = 1.;
            }),
            FRAMES,
        );
        raised(
            &moved,
            &flat,
            |i| 24. * v(i) * shape(i, BEAT, [1., 1., 1., 100.]),
            voice,
        );
        // The cutoff ends up where the new velocity puts it.
        let mut cut = l.clone();
        cut.synth.as_mut().unwrap().cutoff_hz = Some(500.);
        let moved = render(&with(&cut, |p| p.vel_cutoff_octaves = 3.), FRAMES);
        for (vel, window) in [(30., 2_400..at), (127., at + 3_000..BEAT)] {
            let mut fixed = cut.clone();
            fixed.synth.as_mut().unwrap().cutoff_hz = Some(500. * (3. * vel / 127_f64).exp2());
            close(
                &moved[window.clone()],
                &render(&fixed, FRAMES)[window],
                1e-3,
                &format!("{voice} {vel}"),
            );
        }
    }
}

#[test]
fn v1_fm_index_moves_by_amount_times_velocity() {
    // A base of 1 with a rising index keeps the operator's share at 1.
    for voice in VOICES {
        for (key, vel, amount) in [(36, 127, 1.), (60, 64, 0.8), (84, 20, 0.6), (60, 1, 1.)] {
            let mut l = played(&still(voice, key, 1.), vel);
            l.lanes = vec![lane(Param::FmIndex, 1., 1.)];
            let moved = with(&l, |p| p.vel_fm_index = amount);
            let index = 1. + amount * f64::from(vel) / 127.;
            let mut expected = l.clone();
            expected.lanes = vec![lane(Param::FmIndex, index, index)];
            let expected = render(&expected, FRAMES);
            if vel > 20 {
                differs(&render(&l, FRAMES), &expected, voice);
            }
            close(
                &render(&moved, FRAMES),
                &expected,
                2e-4,
                &format!("{voice} {key} {vel}"),
            );
        }
    }
}

#[test]
fn v1_every_envelope_and_velocity_extreme_together_stays_bounded() {
    for voice in VOICES {
        for sign in [-1., 1.] {
            for legato in [false, true] {
                let mut l = layer(voice);
                l.notes = vec![
                    note(0., 1., 0),
                    note(0.1, 0.02, 127),
                    note(0.3, 0.5, 127),
                    note(0.5, 0.5, 60),
                ];
                l.notes[0].vel = 127;
                l.notes[1].vel = 1;
                let synth = l.synth.as_mut().unwrap();
                synth.cutoff_hz = Some(if sign > 0. { 16_000. } else { 35. });
                synth.resonance = Some(1.);
                synth.drive = 1.;
                synth.lfo_depth = 1.;
                synth.lfo_hz = 12.;
                l.lanes = vec![lane(Param::PitchSemitones, 12. * sign, -12. * sign)];
                let l = with(&l, |p| {
                    p.legato = legato;
                    set_envelope(p, [1., 1., 1., 3000.]);
                    set_filter_envelope(p, [1., 1., 1., 3000.]);
                    p.filter_octaves = 5. * sign;
                    p.mod_pitch_semitones = 12. * sign;
                    p.mod_cutoff_octaves = 5. * sign;
                    p.mod_resonance = sign;
                    p.mod_level_db = 24. * sign;
                    p.vel_cutoff_octaves = 5. * sign;
                    p.vel_mod_amount = 1.;
                });
                let audio = render(&l, 48_000);
                assert!(peak(&audio) > 1e-5, "{voice} {sign} silent");
                assert!(
                    audio != render(&unrouted(&l), 48_000),
                    "{voice} {sign}: unheard"
                );
            }
        }
    }
}
