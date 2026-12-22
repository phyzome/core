//! The FM bell (b1), the operator through the filter (o1) and note noise (h1),
//! judged on whole dry layer renders.
use super::envelope::{
    SETTLED, VOICES, close, differs, gain, partial, peak, render, set_envelope, shape, still,
    unrouted, with,
};
use super::*;
use crate::model::FilterMode;
use std::f64::consts::TAU;

/// Attack 1 ms, decay 300 ms to nothing: the bell's envelope.
const BELL: [f64; 4] = [1., 300., 0., 200.];
const OPEN: [f64; 4] = [1., 1., 1., 200.];

fn bell(voice: &str, key: u8, len: f64) -> Layer {
    with(&still(voice, key, len), |p| {
        set_envelope(p, BELL);
        p.mod_fm_index = 2.;
    })
}

fn held(l: &Layer, param: Param, value: f64) -> Layer {
    let mut l = l.clone();
    l.lanes.push(lane(param, value, value));
    l
}

fn hz(key: u8) -> f64 {
    440. * ((f64::from(key) - 69.) / 12.).exp2()
}

/// The layer with no operator and nothing routed to one.
fn without_operator(l: &Layer) -> Layer {
    let mut l = with(l, |p| {
        p.fm_index = 0.;
        p.mod_fm_index = 0.;
        p.vel_fm_index = 0.;
    });
    l.lanes
        .retain(|l| !matches!(l.param, Param::FmIndex | Param::AmDepth | Param::RingMix));
    l
}

/// One strike, perhaps with one legato join: the operator at `share` beside
/// what is left of the voice. `index` is told the frame and the velocity.
struct Expected {
    share: f64,
    ratio: f64,
    ring: f64,
    gate: usize,
}

impl Expected {
    fn check(&self, l: &Layer, index: impl Fn(usize, f64) -> f64, what: &str) {
        let frames = self.gate + 20_000;
        let actual = render(l, frames);
        let voice = render(&without_operator(l), frames);
        let first = &l.notes[0];
        let join = l.notes.get(1).map(|n| (n.beat * BEAT as f64) as usize);
        let (mut carrier, mut modulator) = (0., 0.);
        let total = (self.share + self.ring).max(1.);
        let keep = 1. - (self.share + self.ring).min(1.);
        for i in 0..frames {
            let (mut key, mut vel) = (first.key, f64::from(first.vel) / 127.);
            if let Some(at) = join
                && i >= at
            {
                key = l.notes[1].key;
                let to = f64::from(l.notes[1].vel) / 127.;
                vel += (to - vel) * ((i - at) as f64 / SLEW as f64).min(1.);
            }
            carrier += hz(key) / RATE as f64;
            modulator += hz(key) * self.ratio / RATE as f64;
            // The first 5 ms hold the whole 1 ms attack; an index updated a
            // block at a time may lag there.
            if i < 240 {
                continue;
            }
            let (c, m) = (TAU * carrier, TAU * modulator);
            let fm = (c + index(i, vel).clamp(0., 2.) * m.sin()).sin();
            let op = (self.share * fm + self.ring * c.sin() * m.cos()) / total;
            let g = gain(l, i, self.gate, vel);
            for ch in 0..2 {
                let expected = keep * f64::from(voice[i][ch]) + g * op;
                // 2% of the note's level: room for an index moved in blocks
                // of a millisecond or so, far less than any wrong share.
                let level = gain(l, BEAT.min(self.gate), self.gate, vel);
                assert!(
                    (f64::from(actual[i][ch]) - expected).abs() < 0.02 * level,
                    "{what}: frame {i} is {} not {expected}",
                    actual[i][ch]
                );
            }
        }
    }
}

const SOLE: Expected = Expected {
    share: 1.,
    ratio: 2.,
    ring: 0.,
    gate: BEAT * 2,
};

fn e(i: usize, gate: usize, env: [f64; 4]) -> f64 {
    shape(i, gate, env)
}

#[test]
fn b1_the_field_sounds_exactly_like_a_constant_lane() {
    for voice in VOICES {
        for value in [0.25, 0.5, 1., 1.3, 2.] {
            for key in [36, 60, 96] {
                let mut l = layer(voice);
                l.notes = vec![note(0., 0.6, key), note(0.25, 0.5, key + 7)];
                l.performance = None;
                let lanes = held(&l, Param::FmIndex, value);
                let field = with(&l, |p| p.fm_index = value);
                let expected = render(&lanes, 40_000);
                differs(&expected, &render(&l, 40_000), voice);
                assert!(
                    render(&field, 40_000) == expected,
                    "{voice} {key} {value}: field is not the lane"
                );
            }
        }
        // A lane replaces the field, and a gesture does too.
        let l = with(&still(voice, 60, 1.), |p| p.fm_index = 2.);
        let lanes = held(&still(voice, 60, 1.), Param::FmIndex, 0.5);
        assert!(render(&held(&l, Param::FmIndex, 0.5), FRAMES) == render(&lanes, FRAMES));
        let mut gesture = l.clone();
        gesture.gestures = vec![Gesture {
            id: "g".into(),
            points: lane(Param::FmIndex, 0., 1.).points,
            links: vec![Link {
                param: Param::FmIndex,
                from: 0.5,
                to: 0.5,
            }],
        }];
        close(
            &render(&gesture, FRAMES),
            &render(&lanes, FRAMES),
            1e-6,
            voice,
        );
    }
}

#[test]
fn b1_with_nothing_routed_the_share_is_the_index_up_to_one() {
    for voice in VOICES {
        for value in [0.25, 0.75, 1., 2.] {
            let l = with(&still(voice, 60, 2.), |p| {
                p.fm_index = value;
                // Scaling nothing routes nothing.
                p.vel_mod_amount = 1.;
            });
            Expected {
                share: value.min(1.),
                ..SOLE
            }
            .check(&l, |_, _| value, &format!("{voice} {value}"));
        }
    }
}

#[test]
fn b1_a_bell_is_bright_then_a_pure_sine_with_no_voice_and_no_dropout() {
    for voice in VOICES {
        for key in [36, 60, 90] {
            let l = bell(voice, key, 2.);
            SOLE.check(
                &l,
                |i, _| 2. * e(i, SOLE.gate, BELL),
                &format!("{voice} {key}"),
            );
            let audio = render(&l, FRAMES + 12_000);
            let f = hz(key);
            let early = &audio[240..1_680];
            let late = &audio[15_600..24_000];
            let bright = partial(early, 3. * f) + partial(early, 5. * f);
            if key > 36 {
                assert!(
                    bright > 0.3 * partial(early, f),
                    "{voice} {key}: dull attack"
                );
            }
            let sine = partial(late, f);
            assert!(sine > 0.05, "{voice} {key}: the tail dropped out");
            for k in [0.5, 2., 3., 4., 5., 7.] {
                assert!(
                    partial(late, k * f) < 2e-3 * sine,
                    "{voice} {key}: {k}f in the tail"
                );
            }
        }
    }
}

#[test]
fn b1_the_attack_starts_from_the_operator_without_a_click() {
    for voice in VOICES {
        // A slow envelope shows every frame from the first, where index is 0.
        let slow = [200., 300., 1., 100.];
        let l = with(&bell(voice, 57, 1.), |p| set_envelope(p, slow));
        let audio = render(&l, FRAMES);
        for (i, frame) in audio.iter().enumerate().take(BEAT) {
            let c = TAU * 220. * (i + 1) as f64 / RATE as f64;
            let index = 2. * e(i, BEAT, slow);
            let expected = gain(&l, i, BEAT, 98. / 127.) * (c + index * (2. * c).sin()).sin();
            assert!(
                (f64::from(frame[0]) - expected).abs() < 0.008,
                "{voice}: frame {i} is {} not {expected}",
                frame[0]
            );
        }
        // And the 1 ms bell has no step larger than its own brightest wave.
        let audio = render(&bell(voice, 57, 1.), FRAMES);
        let step = audio
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).abs())
            .fold(0., f32::max);
        assert!(step < 0.1, "{voice}: a step of {step}");
    }
}

#[test]
fn b1_a_ratio_between_integers_rings_inharmonically_and_settles() {
    for voice in VOICES {
        let l = held(&bell(voice, 60, 2.), Param::ModRatio, 3.5);
        Expected { ratio: 3.5, ..SOLE }.check(&l, |i, _| 2. * e(i, SOLE.gate, BELL), voice);
        let audio = render(&l, 24_000);
        let f = hz(60);
        let early = &audio[240..1_680];
        assert!(partial(early, 4.5 * f) > 0.3 * partial(early, f), "{voice}");
        let late = &audio[15_600..24_000];
        assert!(partial(late, 4.5 * f) < 2e-3 * partial(late, f), "{voice}");
    }
}

#[test]
fn b1_the_share_stays_fixed_while_the_index_moves() {
    // base, envelope amount, share: positive amounts only, capped at one.
    for voice in VOICES {
        for (base, amount, share) in [
            (0., 0.5, 0.5),
            (0.25, 0.5, 0.75),
            (1., 1., 1.),
            (1.5, 2., 1.),
            (2., -2., 1.),
            (0.5, -0.5, 0.5),
            (0.5, -2., 0.5),
        ] {
            let env = [20., 100., 0., 100.];
            let l = with(&still(voice, 55, 2.), |p| {
                set_envelope(p, env);
                p.fm_index = base;
                p.mod_fm_index = amount;
            });
            let expected = Expected { share, ..SOLE };
            let index = |i, _| base + amount * e(i, SOLE.gate, env);
            let what = format!("{voice} base {base} amount {amount}");
            expected.check(&l, index, &what);
            // A lane as the base is the same as the field.
            let lanes = held(&with(&l, |p| p.fm_index = 0.), Param::FmIndex, base);
            close(&render(&lanes, 40_000), &render(&l, 40_000), 1e-4, &what);
        }
        // Only downward from nothing: no share, so the voice as it was.
        let l = with(&bell(voice, 60, 1.), |p| p.mod_fm_index = -2.);
        close(
            &render(&l, FRAMES),
            &render(&without_operator(&l), FRAMES),
            1e-6,
            voice,
        );
    }
}

#[test]
fn b1_an_index_with_a_sustain_holds_it() {
    for voice in VOICES {
        let env = [5., 100., 0.5, 100.];
        let l = with(&still(voice, 60, 2.), |p| {
            set_envelope(p, env);
            p.fm_index = 1.;
            p.mod_fm_index = 1.;
        });
        SOLE.check(&l, |i, _| 1. + e(i, SOLE.gate, env), voice);
    }
}

#[test]
fn b1_velocity_sets_brightness_and_the_full_amounts_set_the_share() {
    for voice in VOICES {
        for vel in [1, 40, 127] {
            for (base, env_amount, vel_amount, share) in [
                (0., 0., 0.8, 0.8),
                (0., 1., 1., 1.),
                (0.2, 0.3, 0.4, 0.9),
                (1., 0., -1., 1.),
                (0.5, 0.4, -2., 0.9),
                (0.3, -1., 0.5, 0.8),
            ] {
                let mut l = with(&still(voice, 55, 2.), |p| {
                    set_envelope(p, BELL);
                    p.fm_index = base;
                    p.mod_fm_index = env_amount;
                    p.vel_fm_index = vel_amount;
                });
                l.notes[0].vel = vel;
                Expected { share, ..SOLE }.check(
                    &l,
                    |i, v| base + env_amount * e(i, SOLE.gate, BELL) + vel_amount * v,
                    &format!("{voice} vel {vel}: {base} {env_amount} {vel_amount}"),
                );
            }
        }
    }
}

#[test]
fn b1_mod_amount_dims_a_soft_bell_without_changing_its_share() {
    for voice in VOICES {
        for (a, vel) in [(1., 1), (0.5, 40), (1., 64)] {
            let mut l = with(&bell(voice, 60, 2.), |p| p.vel_mod_amount = a);
            l.notes[0].vel = vel;
            let scale = 1. - a + a * f64::from(vel) / 127.;
            SOLE.check(
                &l,
                |i, _| 2. * scale * e(i, SOLE.gate, BELL),
                &format!("{voice} {a} {vel}"),
            );
        }
    }
}

#[test]
fn b1_a_moving_index_lane_is_the_base() {
    for voice in VOICES {
        // The full envelope amount is 1, so the share is 1 however the base is
        // read.
        let env = [5., 100., 0., 100.];
        let mut l = with(&still(voice, 55, 2.), |p| {
            set_envelope(p, env);
            p.mod_fm_index = 1.;
        });
        l.lanes = vec![lane(Param::FmIndex, 1., 0.2)];
        let cursor = |l: &Layer| {
            let mut c = Cursor::new(l, BEAT as f64);
            (0..SOLE.gate + 20_000)
                .map(|_| {
                    c.advance();
                    f64::from(c.get(Param::FmIndex).unwrap())
                })
                .collect::<Vec<_>>()
        };
        let base = cursor(&l);
        SOLE.check(&l, |i, _| base[i] + e(i, SOLE.gate, env), voice);
    }
}

#[test]
fn b1_short_notes_release_the_index_from_where_it_was() {
    for voice in VOICES {
        for (len, env) in [
            (0.02, [20., 300., 0., 100.]),
            (0.25, [1., 300., 0., 40.]),
            (0.25, [1., 300., 0.5, 3000.]),
        ] {
            let l = with(&bell(voice, 60, len), |p| set_envelope(p, env));
            let gate = (len * BEAT as f64).round() as usize;
            Expected { gate, ..SOLE }.check(
                &l,
                |i, _| 2. * e(i, gate, env),
                &format!("{voice} {len} {env:?}"),
            );
        }
    }
}

#[test]
fn b1_a_legato_bell_is_not_struck_again() {
    for voice in VOICES {
        let mut l = with(&bell(voice, 48, 0.5), |p| {
            p.legato = true;
            p.vel_fm_index = 0.5;
        });
        let mut next = note(0.5, 1., 60);
        next.vel = 30;
        l.notes.push(next);
        let gate = BEAT * 3 / 2;
        Expected { gate, ..SOLE }.check(&l, |i, v| 2. * e(i, gate, BELL) + 0.5 * v, voice);
    }
}

#[test]
fn b1_notes_of_different_age_and_velocity_each_keep_their_brightness() {
    for voice in VOICES {
        let base = with(&bell(voice, 48, 2.), |p| {
            p.vel_fm_index = 0.5;
            p.fm_index = 0.1;
        });
        let mut notes = [note(0., 2., 48), note(0.6, 1.5, 64), note(1.2, 0.8, 55)];
        notes[1].vel = 30;
        notes[2].vel = 127;
        let mut l = base.clone();
        l.notes = notes.to_vec();
        let chord = render(&l, 48_000);
        let mut sum = vec![[0.; 2]; 48_000];
        for n in notes {
            l.notes = vec![n];
            for (s, x) in sum.iter_mut().zip(render(&l, 48_000)) {
                s[0] += x[0];
                s[1] += x[1];
            }
        }
        close(&chord, &sum, 1e-5, voice);
        l.notes = notes.to_vec();
        differs(&chord, &render(&without_operator(&l), 48_000), voice);
    }
}

#[test]
fn b1_ring_keeps_its_meaning_beside_the_bell() {
    for voice in VOICES {
        let l = held(&bell(voice, 57, 2.), Param::RingMix, 0.5);
        Expected { ring: 0.5, ..SOLE }.check(&l, |i, _| 2. * e(i, SOLE.gate, BELL), voice);
        let am = held(&bell(voice, 57, 2.), Param::AmDepth, 0.5);
        differs(
            &render(&am, FRAMES),
            &render(&bell(voice, 57, 2.), FRAMES),
            voice,
        );
    }
}

/// A sine operator alone: share 1, index back at 0 after 2 ms.
fn sine(voice: &str, key: u8) -> Layer {
    with(&bell(voice, key, 2.), |p| {
        set_envelope(p, [1., 1., 0., 100.])
    })
}

fn filtered(l: &Layer, mix: f64) -> Layer {
    with(l, |p| p.mod_filter = mix)
}

fn cut(l: &Layer, mode: FilterMode, hz: f64) -> Layer {
    let mut l = l.clone();
    let synth = l.synth.as_mut().unwrap();
    synth.filter_mode = mode;
    synth.cutoff_hz = Some(hz);
    synth.resonance = Some(0.);
    l
}

fn drive(l: &Layer, amount: f64) -> Layer {
    let mut l = l.clone();
    l.synth.as_mut().unwrap().drive = amount;
    l
}

fn rms(audio: &[Stereo]) -> f64 {
    let sum: f64 = audio.iter().flatten().map(|&x| f64::from(x).powi(2)).sum();
    (sum / (2 * audio.len()) as f64).sqrt()
}

#[test]
fn o1_with_no_operator_it_changes_nothing() {
    for voice in VOICES {
        let mut l = layer(voice);
        l.notes = vec![note(0., 0.6, 48), note(0.25, 0.5, 84)];
        l.performance = Some(Performance::default());
        let zero = held(&l, Param::FmIndex, 0.);
        let down = with(&l, |p| p.mod_fm_index = -2.);
        for (name, l) in [("none", l), ("zero lane", zero), ("no share", down)] {
            assert!(
                render(&filtered(&l, 1.), 40_000) == render(&l, 40_000),
                "{voice} {name}"
            );
        }
    }
}

#[test]
fn o1_a_closed_filter_darkens_the_bell_only_as_far_as_it_is_sent_through() {
    for voice in VOICES {
        let l = with(&bell(voice, 60, 2.), |p| set_envelope(p, OPEN));
        let closed = cut(&l, FilterMode::Low, 150.);
        // Around the filter, it does not care what the cutoff is.
        close(
            &render(&closed, BEAT),
            &render(&cut(&l, FilterMode::Low, 16_000.), BEAT),
            1e-6,
            voice,
        );
        let through = render(&filtered(&closed, 1.), BEAT);
        let around = render(&closed, BEAT);
        let f = hz(60);
        for k in [3., 5.] {
            assert!(
                partial(&through[SETTLED], k * f) < 0.05 * partial(&around[SETTLED], k * f),
                "{voice}: {k}f is still there"
            );
        }
        assert!(partial(&through[SETTLED], f) > 1e-3, "{voice}: gone");
    }
}

#[test]
fn o1_band_and_high_act_on_it() {
    for voice in VOICES {
        let l = sine(voice, 60);
        let f = hz(60);
        for (mode, cutoff, left) in [
            (FilterMode::Low, 40., 0.05),
            (FilterMode::Band, 4000., 0.3),
            (FilterMode::High, 4000., 0.05),
        ] {
            let l = cut(&l, mode, cutoff);
            let around = partial(&render(&l, BEAT)[SETTLED], f);
            let through = partial(&render(&filtered(&l, 1.), BEAT)[SETTLED], f);
            assert!(
                through < left * around,
                "{voice} {mode:?}: {through} {around}"
            );
        }
        // AM and ring are the operator too.
        let mut ring = cut(&still(voice, 60, 1.), FilterMode::Low, 40.);
        ring.lanes = vec![lane(Param::RingMix, 1., 1.)];
        assert!(
            rms(&render(&filtered(&ring, 1.), BEAT)[SETTLED])
                < 0.1 * rms(&render(&ring, BEAT)[SETTLED]),
            "{voice} ring"
        );
    }
}

#[test]
fn o1_the_saturator_is_on_the_way() {
    for voice in VOICES {
        let l = cut(&sine(voice, 48), FilterMode::Low, 16_000.);
        let f = hz(48);
        let third = |l: &Layer| {
            let audio = render(l, BEAT);
            partial(&audio[SETTLED], 3. * f) / partial(&audio[SETTLED], f)
        };
        assert!(third(&drive(&l, 1.)) < 1e-3, "{voice}: around");
        assert!(
            third(&filtered(&drive(&l, 1.), 1.)) > 0.02,
            "{voice}: no saturation"
        );
        assert!(
            third(&filtered(&drive(&l, 0.), 1.)) < 5e-3,
            "{voice}: distorts without drive"
        );
    }
}

#[test]
fn o1_with_the_filter_open_the_level_holds_within_three_db() {
    for voice in VOICES {
        for key in [36, 60, 84] {
            for d in [0., 0.5, 1.] {
                for l in [
                    sine(voice, key),
                    with(&bell(voice, key, 2.), |p| set_envelope(p, OPEN)),
                ] {
                    let l = drive(&cut(&l, FilterMode::Low, 16_000.), d);
                    let around = rms(&render(&l, BEAT)[SETTLED]);
                    let sent = render(&filtered(&l, 1.), BEAT);
                    assert!(sent != render(&l, BEAT), "{voice} {key}: not sent");
                    let through = rms(&sent[SETTLED]);
                    let db = 20. * (through / around).log10();
                    assert!(around > 0.01 && db.abs() < 3., "{voice} {key} {d}: {db} dB");
                }
            }
        }
    }
}

#[test]
fn o1_part_way_is_part_through_and_part_around() {
    // Without drive the path is linear, so halfway is the mean of the ends.
    for voice in VOICES {
        for amount in [0.5, 2.] {
            let l = with(&still(voice, 48, 1.), |p| {
                set_envelope(p, BELL);
                p.mod_fm_index = amount;
            });
            let l = drive(&cut(&l, FilterMode::Low, 700.), 0.);
            let around = render(&l, FRAMES);
            let through = render(&filtered(&l, 1.), FRAMES);
            differs(&around, &through, voice);
            let mean: Vec<Stereo> = around
                .iter()
                .zip(&through)
                .map(|(a, b)| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])])
                .collect();
            close(&render(&filtered(&l, 0.5), FRAMES), &mean, 2e-4, voice);
        }
    }
}

#[test]
fn o1_the_voice_is_lowered_by_the_share_before_the_filter() {
    for voice in VOICES {
        let base = drive(&cut(&still(voice, 48, 1.), FilterMode::Low, 700.), 0.);
        // Half a share: half the voice, filtered, plus the filtered operator,
        // whatever the voice's own oscillators are.
        let rest = |stack: f64, tone: f64| {
            let mut l = with(&base, |p| {
                p.stack = if voice == "round" { 1. } else { stack };
                set_envelope(p, OPEN);
                p.mod_fm_index = 0.5;
            });
            l.tone = tone;
            let whole = render(&filtered(&l, 1.), FRAMES);
            let voice = render(&without_operator(&l), FRAMES);
            whole
                .iter()
                .zip(&voice)
                .map(|(w, v)| [w[0] - 0.5 * v[0], w[1] - 0.5 * v[1]])
                .collect::<Vec<_>>()
        };
        let a = rest(1., base.tone);
        let b = if voice == "round" {
            let mut l = with(&base, |p| {
                set_envelope(p, OPEN);
                p.mod_fm_index = 0.5;
            });
            l.synth.as_mut().unwrap().detune_cents = 25.;
            let whole = render(&filtered(&l, 1.), FRAMES);
            let v = render(&without_operator(&l), FRAMES);
            whole
                .iter()
                .zip(&v)
                .map(|(w, v)| [w[0] - 0.5 * v[0], w[1] - 0.5 * v[1]])
                .collect()
        } else {
            rest(0., base.tone)
        };
        close(&a, &b, 1e-3, voice);
        // At a whole share nothing of the oscillators is left.
        let full = |detune: f64| {
            let mut l = with(&base, |p| {
                set_envelope(p, BELL);
                p.mod_fm_index = 2.;
            });
            l.synth.as_mut().unwrap().detune_cents = detune;
            render(&filtered(&l, 1.), FRAMES)
        };
        close(&full(0.), &full(25.), 1e-6, voice);
    }
}

/// What switching the noise on adds. Without drive the voice is linear, so
/// this is the noise as the filter lets it out.
fn hiss(l: &Layer, frames: usize) -> Vec<Stereo> {
    let on = render(l, frames);
    let off = render(&with(l, |p| p.noise_level = 0.), frames);
    on.iter()
        .zip(&off)
        .map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
        .collect()
}

fn noisy(voice: &str, key: u8, len: f64) -> Layer {
    let l = with(&still(voice, key, len), |p| {
        p.noise_level = 1.;
        p.noise_attack_ms = 1.;
        p.noise_decay_ms = 5000.;
    });
    drive(&cut(&l, FilterMode::Low, 16_000.), 0.)
}

fn alike(a: &[Stereo], b: &[Stereo]) -> f64 {
    let dot: f64 = a
        .iter()
        .zip(b)
        .map(|(a, b)| f64::from(a[0]) * f64::from(b[0]))
        .sum();
    dot / (a.len() as f64 * rms(a) * rms(b))
}

#[test]
fn h1_at_one_it_is_about_as_loud_as_the_oscillators_and_alike_in_both_ears() {
    for voice in VOICES {
        for key in [36, 60, 84] {
            let l = noisy(voice, key, 1.);
            let noise = hiss(&l, FRAMES);
            let tone = render(&with(&l, |p| p.noise_level = 0.), FRAMES);
            let db = 20. * (rms(&noise[SETTLED]) / rms(&tone[SETTLED])).log10();
            assert!(db.abs() < 6., "{voice} {key}: {db} dB");
            let apart = noise.iter().map(|f| (f[0] - f[1]).abs()).fold(0., f32::max);
            assert!(apart < 1e-4, "{voice} {key}: channels differ by {apart}");
            // The level is a fraction: half is clearly less, not nothing.
            let half = hiss(&with(&l, |p| p.noise_level = 0.5), FRAMES);
            let db = 20. * (rms(&half[SETTLED]) / rms(&noise[SETTLED])).log10();
            assert!(db < -3. && db > -13., "{voice} {key}: half is {db} dB");
        }
    }
}

#[test]
fn h1_it_is_white_before_the_filter() {
    // Power per hertz, averaged over many frequencies of one band.
    let density = |audio: &[Stereo], low: f64| {
        (0..200)
            .map(|i| partial(audio, low * (1. + f64::from(i) / 200.) + 0.37).powi(2))
            .sum::<f64>()
            / 200.
    };
    for voice in VOICES {
        let l = noisy(voice, 60, 2.);
        let noise = &hiss(&l, 24_000)[4_800..24_000];
        let middle = density(noise, 800.);
        for low in [150., 3000.] {
            let db = 10. * (density(noise, low) / middle).log10();
            // Pink noise would be 6 dB out here; chance is under 1 dB.
            assert!(db.abs() < 2.5, "{voice}: {low} Hz band {db} dB");
        }
        let closed = cut(&l, FilterMode::Low, 500.);
        let dark = &hiss(&closed, 24_000)[4_800..24_000];
        let db = 10. * (density(dark, 6000.) / density(noise, 6000.)).log10();
        assert!(db < -30., "{voice}: not filtered, {db} dB");
    }
}

#[test]
fn h1_it_goes_into_the_saturator_with_the_oscillators() {
    for voice in ["poly", "velvet"] {
        let added = |d: f64, stack: f64| {
            let l = drive(&noisy(voice, 48, 1.), d);
            hiss(&with(&l, |p| p.stack = stack), FRAMES)
        };
        // Clean, what it adds ignores the oscillators; driven, it cannot.
        close(&added(0., 1.), &added(0., 0.), 1e-3, voice);
        differs(&added(1., 1.), &added(1., 0.), voice);
    }
}

#[test]
fn h1_it_rises_over_its_attack_and_is_gone_after_its_decay() {
    for voice in VOICES {
        let l = with(&noisy(voice, 60, 4.), |p| {
            p.noise_attack_ms = 200.;
            p.noise_decay_ms = 400.;
        });
        let noise = hiss(&l, 48_000);
        let at = |ms: usize| rms(&noise[ms * 48..(ms + 20) * 48]);
        let top = at(190);
        assert!(top > 0.01, "{voice}: silent");
        // Any smooth or straight ramp passes; a step or another time does not.
        assert!(at(0) < 0.2 * top, "{voice}: no attack");
        assert!(
            at(90) > 0.15 * top && at(90) < 0.85 * top,
            "{voice}: attack"
        );
        assert!(at(390) > 0.1 * top && at(390) < 0.9 * top, "{voice}: decay");
        assert!(at(620) < 1e-3 * top, "{voice}: still there");
        assert!(rms(&noise[610 * 48..]) < 1e-3 * top, "{voice}: came back");
    }
}

#[test]
fn h1_it_sits_on_the_note_s_level_and_velocity_and_ends_with_it() {
    for voice in VOICES {
        let l = noisy(voice, 60, 1.);
        // From 150 ms: the slowest voice's own attack is over.
        let level = |l: &Layer| rms(&hiss(l, FRAMES)[7_200..BEAT]);
        let full = level(&l);
        let mut soft = l.clone();
        soft.notes[0].vel = 49;
        let ratio = level(&soft) / full;
        assert!((ratio - 0.5).abs() < 0.05, "{voice} velocity: {ratio}");
        let ratio = level(&with(&l, |p| {
            p.sustain = 0.25;
            p.decay_ms = 1.;
        })) / full;
        assert!((ratio - 0.25).abs() < 0.03, "{voice} amp sustain: {ratio}");
        let ratio = level(&with(&l, |p| {
            set_envelope(p, OPEN);
            p.mod_level_db = -12.;
        })) / full;
        assert!((ratio - 0.251).abs() < 0.03, "{voice} mod level: {ratio}");
        // Cut off with the note, however long its own decay is.
        let short = noisy(voice, 60, 0.02);
        let release = (short.synth.unwrap().release_ms * RATE as f64 / 1000.).round() as usize;
        let end = 240 + release;
        let audio = render(&short, end + 24_000);
        assert!(rms(&hiss(&short, end)[..end]) > 1e-4, "{voice}");
        assert!(audio[end..].iter().all(|f| *f == [0.; 2]), "{voice}");
    }
}

#[test]
fn h1_switching_it_on_leaves_the_oscillators_where_they_were() {
    for voice in VOICES {
        for key in [36, 60] {
            let mut l = layer(voice);
            l.notes = vec![note(0., 1., key), note(0.5, 1., key + 9)];
            let l = with(&l, |p| {
                p.noise_level = 1.;
                p.noise_attack_ms = 1.;
                p.noise_decay_ms = 50.;
            });
            let on = render(&l, 40_000);
            let off = render(&with(&l, |p| p.noise_level = 0.), 40_000);
            differs(&on[..BEAT / 2], &off[..BEAT / 2], voice);
            // Long after each burst the filters have forgotten it.
            for window in [4_800..BEAT / 2, BEAT / 2 + 4_800..40_000] {
                close(&on[window.clone()], &off[window], 1e-4, voice);
            }
        }
    }
}

#[test]
fn h1_every_note_has_its_own_and_every_render_repeats_it() {
    for voice in VOICES {
        let l = noisy(voice, 60, 1.);
        let first = hiss(&l, FRAMES);
        assert!(first == hiss(&l, FRAMES), "{voice}: not repeatable");
        let other = |key: u8, beat: f64, stable: bool| {
            let mut l = with(&l, |p| p.stable = stable);
            l.notes = vec![note(beat, 1., key)];
            let at = (beat * BEAT as f64) as usize;
            hiss(&l, at + FRAMES)[at..].to_vec()
        };
        for (name, noise) in [
            ("another key", other(61, 0., false)),
            ("a later strike", other(60, 1., false)),
        ] {
            let same = alike(&first[SETTLED], &noise[SETTLED]);
            assert!(same.abs() < 0.1, "{voice} {name}: {same}");
        }
        let stable = other(60, 0., true);
        close(&other(60, 1., true), &stable, 1e-4, voice);
        let same = alike(&stable[SETTLED], &other(61, 0., true)[SETTLED]);
        assert!(same.abs() < 0.1, "{voice} stable keys: {same}");
    }
}

#[test]
fn h1_it_is_heard_whatever_the_operator_s_share() {
    for voice in VOICES {
        let l = noisy(voice, 60, 1.);
        let plain = hiss(&l, FRAMES);
        let bell = with(&l, |p| {
            set_envelope(p, OPEN);
            p.mod_fm_index = 2.;
        });
        let fm = held(&l, Param::FmIndex, 1.);
        for (name, other) in [
            ("bell", bell.clone()),
            ("fm lane", fm),
            ("through the filter", filtered(&bell, 1.)),
            ("half through", filtered(&bell, 0.5)),
        ] {
            close(
                &hiss(&other, FRAMES),
                &plain,
                1e-3,
                &format!("{voice} {name}"),
            );
        }
        // The gear tone replaces it like the rest of the voice.
        let gear = with(&l, |p| p.gear_mix = 1.);
        assert!(
            render(&gear, FRAMES) == render(&with(&gear, |p| p.noise_level = 0.), FRAMES),
            "{voice} gear"
        );
        let half = hiss(&with(&l, |p| p.gear_mix = 0.5), FRAMES);
        let ratio = rms(&half[SETTLED]) / rms(&plain[SETTLED]);
        assert!((ratio - 0.5).abs() < 0.02, "{voice} half gear: {ratio}");
    }
}

#[test]
fn h1_a_legato_join_does_not_strike_the_noise_again() {
    for voice in VOICES {
        let mut l = with(&noisy(voice, 48, 0.5), |p| p.noise_decay_ms = 50.);
        l.notes.push(note(0.5, 0.5, 60));
        let struck = hiss(&l, FRAMES);
        let joined = hiss(&with(&l, |p| p.legato = true), FRAMES);
        let after = BEAT / 2..BEAT / 2 + 1_200;
        let fresh = rms(&struck[after.clone()]);
        assert!(fresh > 1e-3, "{voice}: silent");
        assert!(rms(&joined[after]) < 0.02 * fresh, "{voice}: struck again");
    }
}

#[test]
fn h1_every_extreme_at_once_stays_finite_and_bounded() {
    for voice in VOICES {
        for (sign, mode) in [
            (-1., FilterMode::Low),
            (1., FilterMode::Band),
            (1., FilterMode::High),
            (1., FilterMode::Low),
        ] {
            for legato in [false, true] {
                let mut l = layer(voice);
                l.notes = vec![
                    note(0., 1., 0),
                    note(0., 1., 127),
                    note(0.3, 0.02, 127),
                    note(0.5, 1., 60),
                ];
                l.notes[0].vel = 127;
                l.notes[1].vel = 1;
                let synth = l.synth.as_mut().unwrap();
                synth.filter_mode = mode;
                synth.cutoff_hz = Some(if sign > 0. { 16_000. } else { 35. });
                synth.resonance = Some(1.);
                synth.drive = 1.;
                synth.lfo_depth = 1.;
                synth.lfo_hz = 12.;
                l.lanes = vec![
                    lane(Param::FmIndex, 2., 0.),
                    lane(Param::ModRatio, 16., 0.25),
                    lane(Param::AmDepth, 0., 1.),
                    lane(Param::RingMix, 0., 1.),
                    lane(Param::PitchSemitones, 12. * sign, -12. * sign),
                ];
                let l = with(&l, |p| {
                    p.legato = legato;
                    set_envelope(p, [1., 1., 1., 3000.]);
                    p.filter_octaves = 5. * sign;
                    p.mod_pitch_semitones = 12. * sign;
                    p.mod_cutoff_octaves = 5. * sign;
                    p.mod_resonance = sign;
                    p.mod_fm_index = 2. * sign;
                    p.mod_level_db = 24. * sign;
                    p.fm_index = 2.;
                    p.mod_filter = 1.;
                    p.cutoff_tracking = 2.;
                    p.vel_cutoff_octaves = 5. * sign;
                    p.vel_fm_index = 2. * sign;
                    p.vel_mod_amount = 1.;
                    p.noise_level = 1.;
                    p.noise_attack_ms = 1.;
                    p.noise_decay_ms = 5000.;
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
