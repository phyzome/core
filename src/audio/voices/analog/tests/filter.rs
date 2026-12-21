//! The filter controls: a set cutoff and resonance, cutoff tracking, and the
//! band and high modes. Everything is judged on whole dry layer renders.
use super::*;
use crate::model::FilterMode;

const VOICES: [&str; 3] = ["poly", "round", "velvet"];
const MODES: [FilterMode; 3] = [FilterMode::Low, FilterMode::Band, FilterMode::High];

fn patch(l: &mut Layer) -> &mut Synth {
    l.synth.as_mut().unwrap()
}

/// A layer with the default performance sounds as the plain one does, but
/// goes through the scheduler, which `preview` uses too.
fn paths(l: &Layer) -> [(&'static str, Layer); 2] {
    let mut scheduled = l.clone();
    scheduled.performance.get_or_insert_default();
    [("as written", l.clone()), ("scheduled", scheduled)]
}

fn held(param: Param, value: f64) -> Lane {
    lane(param, value, value)
}

fn gesture(param: Param, value: f64) -> Gesture {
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

fn peak(audio: &[Stereo]) -> f32 {
    audio.iter().flatten().fold(0., |a, x| a.max(x.abs()))
}

/// Equal up to the rounding of a cutoff computed another way, or up to
/// `tolerance` of the expected peak.
fn close(actual: &[Stereo], expected: &[Stereo], tolerance: f32, what: &str) {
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

/// Overlapping and separate notes away from key 60, with a filter envelope,
/// so a voice-derived cutoff is never a constant.
fn phrase(voice: &str) -> Layer {
    let mut l = layer(voice);
    l.notes = vec![note(0., 0.6, 48), note(0.25, 0.5, 72), note(1., 0.25, 55)];
    l.performance = None;
    l
}

mod f1 {
    use super::*;

    const SETTINGS: [(Option<f64>, Option<f64>); 7] = [
        (Some(1234.567), None),
        (None, Some(0.873)),
        (Some(777.7), Some(0.37)),
        (Some(35.), Some(1.)),
        (Some(16000.), Some(0.)),
        (Some(35.), None),
        (None, Some(0.)),
    ];

    fn set(l: &Layer, cutoff: Option<f64>, resonance: Option<f64>) -> Layer {
        let mut l = l.clone();
        patch(&mut l).cutoff_hz = cutoff;
        patch(&mut l).resonance = resonance;
        l
    }

    fn laned(l: &Layer, cutoff: Option<f64>, resonance: Option<f64>) -> Layer {
        let mut l = l.clone();
        l.lanes.extend(cutoff.map(|v| held(Param::CutoffHz, v)));
        l.lanes.extend(resonance.map(|v| held(Param::Resonance, v)));
        l
    }

    #[test]
    fn a_set_value_is_a_lane_held_for_the_whole_song() {
        for voice in VOICES {
            for mode in MODES {
                let mut base = phrase(voice);
                patch(&mut base).filter_mode = mode;
                for (cutoff, resonance) in SETTINGS {
                    let expected = dry(&laned(&base, cutoff, resonance));
                    assert!(peak(&expected) > 0., "{voice} {cutoff:?} {resonance:?}");
                    for (path, l) in paths(&set(&base, cutoff, resonance)) {
                        assert!(
                            dry(&l) == expected,
                            "{voice} {mode:?} {path}: cutoff {cutoff:?} resonance {resonance:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn each_set_value_works_beside_a_lane_on_the_other() {
        for voice in VOICES {
            let base = phrase(voice);
            let expected = dry(&laned(&base, Some(900.), Some(0.8)));
            let cutoff = set(&laned(&base, None, Some(0.8)), Some(900.), None);
            let resonance = set(&laned(&base, Some(900.), None), None, Some(0.8));
            for (name, l) in [("set cutoff", cutoff), ("set resonance", resonance)] {
                for (path, l) in paths(&l) {
                    assert!(dry(&l) == expected, "{voice} {name} {path}");
                }
            }
        }
    }

    #[test]
    fn a_lane_or_gesture_wins_over_the_set_value() {
        for voice in VOICES {
            for (param, fixed, moving) in [
                (Param::CutoffHz, 300., (6000., 500.)),
                (Param::Resonance, 0.9, (0.1, 0.4)),
            ] {
                let base = phrase(voice);
                let with_set = |mut l: Layer| {
                    match param {
                        Param::CutoffHz => patch(&mut l).cutoff_hz = Some(fixed),
                        _ => patch(&mut l).resonance = Some(fixed),
                    }
                    l
                };
                let mut lanes = base.clone();
                lanes.lanes = vec![lane(param, moving.0, moving.1)];
                let mut gestures = base.clone();
                gestures.gestures = vec![gesture(param, moving.0)];
                for (by, controlled) in [("lane", lanes), ("gesture", gestures)] {
                    let expected = dry(&controlled);
                    for (path, l) in paths(&with_set(controlled)) {
                        assert!(dry(&l) == expected, "{voice} {param:?} {by} {path}");
                    }
                    // The set value alone is not what was just heard.
                    assert!(
                        dry(&with_set(base.clone())) != expected,
                        "{voice} {param:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_lane_that_starts_late_wins_from_the_first_frame() {
        for voice in VOICES {
            for (param, fixed, from, to) in [
                (Param::CutoffHz, 300., 6000., 500.),
                (Param::Resonance, 0.9, 0.1, 0.4),
            ] {
                let mut l = phrase(voice);
                let mut late = lane(param, from, to);
                late.points[0].beat = 0.5;
                late.points[1].beat = 1.;
                l.lanes = vec![late];
                let expected = dry(&l);
                match param {
                    Param::CutoffHz => patch(&mut l).cutoff_hz = Some(fixed),
                    _ => patch(&mut l).resonance = Some(fixed),
                }
                assert!(dry(&l) == expected, "{voice} {param:?}");
            }
        }
    }

    #[test]
    fn auto_gives_back_the_voices_own_sound() {
        for voice in VOICES {
            let mut project = crate::testing::ensemble();
            project.layers = vec![phrase(voice)];
            let id = project.layers[0].id.clone();
            let own = dry(&project.layers[0]);
            for (param, value) in [("cutoff_hz", 700.), ("resonance", 0.9)] {
                let edit = |p: &_, value: serde_json::Value| {
                    let op = serde_json::json!({"op":"set","layer":id,"param":param,"value":value});
                    crate::edit::apply(p, &op.to_string()).unwrap()
                };
                let set = edit(&project, value.into());
                assert!(dry(&set.layers[0]) != own, "{voice} {param}: not heard");
                let auto = edit(&set, "auto".into());
                for (path, l) in paths(&auto.layers[0]) {
                    assert!(dry(&l) == own, "{voice} {param} {path}");
                }
            }
        }
    }
}

mod f2 {
    use super::*;

    fn tracked(l: &Layer, amount: f64) -> Layer {
        let mut l = l.clone();
        l.performance.get_or_insert_default().cutoff_tracking = amount;
        l
    }

    fn factor(amount: f64, key: f64) -> f64 {
        (amount * (key - 60.) / 12.).exp2()
    }

    /// One held note, with the voice's own LFO and a filter envelope, both of
    /// which have to multiply on top of the tracked cutoff.
    fn single(voice: &str, key: u8) -> Layer {
        let mut l = layer(voice);
        l.notes = vec![note(0., 1., key)];
        patch(&mut l).lfo_depth = 0.6;
        patch(&mut l).lfo_hz = 5.;
        l.performance = Some(Performance {
            filter_octaves: 1.5,
            filter_sustain: 0.3,
            ..Performance::default()
        });
        l
    }

    fn with_cutoff(l: &Layer, hz: f64) -> Layer {
        let mut l = l.clone();
        l.lanes.retain(|x| x.param != Param::CutoffHz);
        l.lanes.push(held(Param::CutoffHz, hz));
        l
    }

    #[test]
    fn the_cutoff_moves_amount_octaves_per_octave_of_key() {
        for voice in VOICES {
            for mode in MODES {
                for (key, amount) in [(72, 1.), (48, 1.), (84, 0.5), (67, 0.7), (54, 2.)] {
                    let mut l = single(voice, key);
                    patch(&mut l).filter_mode = mode;
                    let what = format!("{voice} {mode:?} key {key} amount {amount}");
                    let moved = dry(&tracked(&with_cutoff(&l, 800.), amount));
                    let by_hand = 800. * factor(amount, f64::from(key));
                    // Only f32 rounding separates the two ways to the same Hz.
                    close(&moved, &dry(&with_cutoff(&l, by_hand)), 1e-4, &what);
                    assert!(moved != dry(&with_cutoff(&l, 800.)), "{what}: idle");
                }
            }
        }
    }

    #[test]
    fn a_set_cutoff_and_a_gesture_are_tracked_as_a_lane_is() {
        for voice in VOICES {
            let l = single(voice, 72);
            let expected = dry(&with_cutoff(&l, 1600.));
            let mut set = l.clone();
            patch(&mut set).cutoff_hz = Some(800.);
            let mut linked = l.clone();
            linked.gestures = vec![gesture(Param::CutoffHz, 800.)];
            for (name, l) in [("set", set), ("gesture", linked)] {
                close(
                    &dry(&tracked(&l, 1.)),
                    &expected,
                    1e-4,
                    &format!("{voice} {name}"),
                );
            }
            // The same with no other performance setting, against the plain path.
            let mut plain = layer(voice);
            plain.notes = vec![note(0., 1., 72)];
            patch(&mut plain).cutoff_hz = Some(800.);
            let moved = dry(&tracked(&plain, 1.));
            patch(&mut plain).cutoff_hz = Some(1600.);
            plain.performance = None;
            close(&moved, &dry(&plain), 1e-4, &format!("{voice} plain"));
        }
    }

    #[test]
    fn a_moving_lane_is_tracked_along_its_whole_length() {
        for voice in VOICES {
            let mut l = single(voice, 72);
            l.lanes = vec![lane(Param::CutoffHz, 200., 2000.)];
            let moved = dry(&tracked(&l, 1.));
            l.lanes = vec![lane(Param::CutoffHz, 400., 4000.)];
            close(&moved, &dry(&l), 1e-4, voice);
        }
    }

    #[test]
    fn every_note_of_a_chord_tracks_its_own_key() {
        for voice in VOICES {
            let mut chord = with_cutoff(&layer(voice), 800.);
            chord.notes = vec![note(0., 1., 48), note(0., 1., 79)];
            let actual = dry(&tracked(&chord, 1.));
            let alone = |key: u8| {
                let mut l = with_cutoff(&chord, 800. * factor(1., f64::from(key)));
                // Keep the note's place so it keeps its seed.
                l.notes = vec![note(0., 1., key)];
                dry(&l)
            };
            let sum: Vec<Stereo> = alone(48)
                .iter()
                .zip(alone(79))
                .map(|(a, b)| [a[0] + b[0], a[1] + b[1]])
                .collect();
            close(&actual, &sum, 1e-4, voice);
        }
    }

    #[test]
    fn nothing_changes_at_key_60_at_amount_0_or_without_a_cutoff() {
        for voice in VOICES {
            for mode in MODES {
                let mut middle = single(voice, 60);
                patch(&mut middle).filter_mode = mode;
                let middle = with_cutoff(&middle, 800.);
                for amount in [0.3, 1., 2.] {
                    assert!(
                        dry(&tracked(&middle, amount)) == dry(&middle),
                        "{voice} {mode:?}: key 60, amount {amount}"
                    );
                }

                let mut own = phrase(voice);
                patch(&mut own).filter_mode = mode;
                for resonance in [None, Some(0.7)] {
                    patch(&mut own).resonance = resonance;
                    let mut bent = own.clone();
                    bent.lanes = vec![held(Param::PitchSemitones, 7.)];
                    for l in [own.clone(), bent] {
                        let expected = dry(&l);
                        for (path, l) in paths(&l) {
                            assert!(
                                dry(&tracked(&l, 2.)) == expected,
                                "{voice} {mode:?} {path}: no cutoff set"
                            );
                        }
                    }
                }

                let mut far = single(voice, 91);
                patch(&mut far).filter_mode = mode;
                let far = with_cutoff(&far, 800.);
                assert!(dry(&tracked(&far, 0.)) == dry(&far), "{voice}: amount 0");
            }
        }
    }

    #[test]
    fn pitch_modulation_is_tracked_as_pitch_is() {
        // Amount 1 only: there the tracked cutoff is the set one times the
        // ratio of the sounding pitch to middle C.
        for voice in VOICES {
            let mut l = single(voice, 48);
            l.lanes = vec![held(Param::PitchSemitones, 7.)];
            let moved = dry(&tracked(&with_cutoff(&l, 800.), 1.));
            let expected = dry(&with_cutoff(&l, 800. * factor(1., 55.)));
            close(&moved, &expected, 1e-4, &format!("{voice}: bend"));

            // A pitch LFO swings 45 cents at full depth. The lane boxcar lags
            // by 95.5 frames, so write it that far ahead.
            let mut l = layer(voice);
            l.notes = vec![note(0., 1., 72)];
            patch(&mut l).lfo_target = Target::Pitch;
            patch(&mut l).lfo_depth = 1.;
            patch(&mut l).lfo_hz = 6.;
            let mut steady = with_cutoff(&l, 800.);
            patch(&mut steady).resonance = None;
            steady.lanes.push(held(Param::Resonance, 1.));
            let moved = dry(&tracked(&steady, 1.));
            let mut by_hand = steady.clone();
            by_hand.lanes[0] = per_frame(|i| {
                let wave = (std::f64::consts::TAU * 6. * i / RATE as f64).sin();
                1600. * (wave * 45. / 1200.).exp2()
            });
            let expected = dry(&by_hand);
            close(&moved, &expected, 2e-3, &format!("{voice}: pitch LFO"));
            // Tracking the written key alone would be this far off.
            let still = dry(&with_cutoff(&steady, 1600.));
            let gap = moved
                .iter()
                .zip(&still)
                .fold(0_f32, |a, (x, y)| a.max((x[0] - y[0]).abs()));
            assert!(gap > 0.01 * peak(&still), "{voice}: {gap}");
        }
    }

    #[test]
    fn a_legato_glide_carries_the_tracked_cutoff_with_it() {
        for voice in VOICES {
            let mut l = with_cutoff(&layer(voice), 600.);
            l.lanes.push(held(Param::Resonance, 0.8));
            l.notes = vec![note(0., 1., 48), note(0.5, 0.5, 72)];
            l.performance = Some(Performance {
                legato: true,
                glide_ms: 200.,
                ..Performance::default()
            });
            let moved = dry(&tracked(&l, 1.));
            let join = (BEAT / 2) as f64;
            l.lanes[0] = per_frame(|i| {
                let key = 48. + 24. * ((i - join) / 9600.).clamp(0., 1.);
                600. * factor(1., key)
            });
            // 1% allows for the boxcar rounding off the two corners of the
            // glide. Jumping to the new key at the join is over 50% off.
            close(&moved, &dry(&l), 0.01, voice);
        }
    }

    #[test]
    fn a_bend_moves_the_cutoff_by_the_power_of_the_amount() {
        for voice in VOICES {
            for amount in [0.5, 2.] {
                let mut l = single(voice, 48);
                l.lanes = vec![held(Param::PitchSemitones, 7.)];
                let moved = dry(&tracked(&with_cutoff(&l, 800.), amount));
                let expected = dry(&with_cutoff(&l, 800. * factor(amount, 55.)));
                close(&moved, &expected, 1e-4, &format!("{voice} {amount}"));
            }
        }
    }

    /// With no glide the pitch jumps, but the cutoff slews as the voice's own
    /// does. A lane is too smooth to write that, so run the voice by hand.
    #[test]
    fn legato_without_glide_slews_the_tracked_cutoff() {
        const JOIN: usize = 6000;
        for voice in VOICES {
            let l = tracked(&with_cutoff(&layer(voice), 600.), 1.);
            let run = |hz: Option<&dyn Fn(usize) -> f32>| {
                let mut c = Controls::new(&l);
                c.set_filter(Some(600.), Some(0.8));
                if hz.is_some() {
                    c.p.cutoff_tracking = 0.;
                }
                let mut v = Voice::new(&note(0., 1., 48), BEAT, 42, &c);
                let mut audio = vec![[0.; 2]; BEAT];
                for (i, frame) in audio.iter_mut().enumerate() {
                    if i == JOIN {
                        v.join(i, &note(0., 1., 72), 0);
                    }
                    if let Some(hz) = hz {
                        c.cutoff = Some(hz(i));
                    }
                    v.tick(frame, i, 0.5, &c);
                }
                audio
            };
            let moved = run(None);
            let slewed = run(Some(&|i| {
                let way = (i.saturating_sub(JOIN) as f64 / SLEW as f64).min(1.);
                (600. * factor(1., 48. + 24. * way)) as f32
            }));
            close(&moved, &slewed, 1e-4, voice);
            let jumped = run(Some(&|i| if i < JOIN { 300. } else { 1200. }));
            let gap = moved
                .iter()
                .zip(&jumped)
                .fold(0_f32, |a, (x, y)| a.max((x[0] - y[0]).abs()));
            assert!(gap > 0.01 * peak(&moved), "{voice}: {gap}");
        }
    }

    #[test]
    fn the_tracked_cutoff_keeps_the_limits_and_clamps_last() {
        for voice in VOICES {
            for (key, hz) in [(127, 16000.), (0, 35.)] {
                let l = with_cutoff(&single(voice, key), hz);
                let mut still = l.clone();
                // The envelope and LFO would move a cutoff clamped too early.
                still.performance = None;
                patch(&mut still).lfo_depth = 0.;
                let moved = dry(&tracked(&still, 2.));
                assert!(moved == dry(&still), "{voice} key {key} at {hz}");
            }
            // 16000 tracked up an octave and swept down two is 8000, not 4000.
            let mut l = layer(voice);
            l.notes = vec![note(0., 1., 72)];
            patch(&mut l).lfo_depth = 0.;
            l.performance = Some(Performance {
                filter_octaves: -2.,
                filter_attack_ms: 1.,
                filter_sustain: 1.,
                ..Performance::default()
            });
            let swept = dry(&tracked(&with_cutoff(&l, 16000.), 1.));
            l.performance.as_mut().unwrap().filter_octaves = 0.;
            let flat = dry(&with_cutoff(&l, 8000.));
            // From 50 ms on, both filters have forgotten the attack.
            close(&swept[2400..BEAT], &flat[2400..BEAT], 1e-4, voice);
        }
    }
}

/// A cutoff lane with a point on every frame, written ahead of time by the
/// half window the lane smoothing lags by.
fn per_frame(hz: impl Fn(f64) -> f64) -> Lane {
    Lane {
        param: Param::CutoffHz,
        points: (0..FRAMES)
            .map(|i| Point {
                beat: i as f64 / BEAT as f64,
                value: hz(i as f64 + 95.5),
                curve: Curve::Hold,
                c1: None,
                c2: None,
            })
            .collect(),
    }
}

mod f3 {
    use super::*;

    const F0: f64 = 110.;
    const START: usize = 12_000;

    /// A steady A2 with everything that moves or bends the sound switched off.
    fn steady(voice: &str, mode: FilterMode) -> Layer {
        let mut l = layer(voice);
        l.notes = vec![note(0., 6., 45)];
        let synth = patch(&mut l);
        synth.filter_mode = mode;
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
        l
    }

    /// Levels in dB of the given harmonics over one second, Hann windowed.
    fn levels<const N: usize>(l: &Layer, harmonics: [usize; N]) -> [f64; N] {
        let mut audio = vec![[0.; 2]; START + RATE];
        voices::perform(&mut audio, &vec![0.5; START + RATE], l, BEAT as f64, 42);
        harmonics.map(|h| {
            let (mut a, mut b) = (0., 0.);
            for (i, frame) in audio[START..].iter().enumerate() {
                let turn = std::f64::consts::TAU * i as f64 / RATE as f64;
                let x = f64::from(frame[0]) * (1. - turn.cos());
                let (sin, cos) = (turn * F0 * h as f64).sin_cos();
                a += x * sin;
                b += x * cos;
            }
            20. * (2. * a.hypot(b) / RATE as f64).max(1e-15).log10()
        })
    }

    /// What the mode does to each harmonic, against the open low-pass.
    fn response<const N: usize>(
        voice: &str,
        mode: FilterMode,
        cutoff: f64,
        resonance: f64,
        harmonics: [usize; N],
    ) -> [f64; N] {
        let at = |mode, hz, q| {
            let mut l = steady(voice, mode);
            l.lanes = vec![held(Param::CutoffHz, hz), held(Param::Resonance, q)];
            levels(&l, harmonics)
        };
        let open = at(FilterMode::Low, 16000., 0.);
        let heard = at(mode, cutoff, resonance);
        std::array::from_fn(|i| heard[i] - open[i])
    }

    #[test]
    fn low_is_the_sound_with_no_mode_set() {
        for voice in VOICES {
            let mut l = phrase(voice);
            let plain = dry(&l);
            patch(&mut l).filter_mode = FilterMode::Low;
            for (path, l) in paths(&l) {
                assert!(dry(&l) == plain, "{voice} {path}");
            }
        }
    }

    #[test]
    fn band_and_high_are_heard_alike_on_both_paths() {
        for voice in VOICES {
            for cutoff in [None, Some(1500.)] {
                let mut l = phrase(voice);
                l.lanes.extend(cutoff.map(|hz| held(Param::CutoffHz, hz)));
                let low = dry(&l);
                let [band, high] = [FilterMode::Band, FilterMode::High].map(|mode| {
                    patch(&mut l).filter_mode = mode;
                    let [(_, plain), (_, scheduled)] = paths(&l);
                    let audio = dry(&plain);
                    assert!(peak(&audio) > 0.001, "{voice} {mode:?}: silent");
                    assert!(audio == dry(&scheduled), "{voice} {mode:?}: paths differ");
                    assert!(audio != low, "{voice} {mode:?} {cutoff:?}: still low");
                    audio
                });
                assert!(band != high, "{voice}: band is high");
            }
        }
    }

    #[test]
    fn the_voices_own_cutoff_drives_the_new_modes() {
        for voice in VOICES {
            let mut l = steady(voice, FilterMode::Low);
            let [low] = levels(&l, [1]);
            // The lowest own cutoff is round's, about two octaves above 110 Hz.
            // There two poles of high-pass take 24 dB and one takes 12; a
            // band-pass takes about 10.
            for (mode, least) in [(FilterMode::High, 18.), (FilterMode::Band, 6.)] {
                patch(&mut l).filter_mode = mode;
                let [x] = levels(&l, [1]);
                assert!(low - x > least, "{voice} {mode:?}: only {} dB", low - x);
            }
        }
    }

    #[test]
    fn band_peaks_at_the_cutoff_and_falls_away_on_both_sides() {
        for voice in VOICES {
            for resonance in [0., 0.5, 1.] {
                // 110 Hz to 7040 Hz in octaves, around a cutoff of 880.
                let r = response(
                    voice,
                    FilterMode::Band,
                    880.,
                    resonance,
                    [1, 2, 4, 8, 16, 32, 64],
                );
                let what = format!("{voice} resonance {resonance}: {r:.1?}");
                assert!(r[..4].windows(2).all(|x| x[0] < x[1]), "{what}");
                assert!(r[3..].windows(2).all(|x| x[0] > x[1]), "{what}");
                // A two-pole band-pass is 14 dB down three octaves out at its
                // widest; 9 leaves room for a gentler shape.
                assert!(r[3] - r[0] > 9. && r[3] - r[6] > 9., "{what}");
            }
        }
    }

    #[test]
    fn band_resonance_narrows_without_raising_the_peak() {
        for voice in VOICES {
            let [wide, mid, narrow] =
                [0., 0.5, 1.].map(|q| response(voice, FilterMode::Band, 880., q, [4, 8, 16]));
            let what = format!("{voice}: {wide:.1?} {mid:.1?} {narrow:.1?}");
            // Exactly level for a unity-peak band-pass. An unscaled one moves
            // by 16 dB over this range.
            for peak in [mid[1], narrow[1]] {
                assert!((peak - wide[1]).abs() < 1.5, "{what}");
            }
            // One octave out: two poles lose about 13 dB more when narrow.
            for side in [0, 2] {
                let skirt = |r: [f64; 3]| r[side] - r[1];
                assert!(skirt(wide) - skirt(narrow) > 6., "{what}");
                assert!(
                    skirt(wide) > skirt(mid) && skirt(mid) > skirt(narrow),
                    "{what}"
                );
            }
        }
    }

    #[test]
    fn high_passes_the_top_and_falls_12_db_an_octave_below() {
        for voice in VOICES {
            // 220, 440, 7040 and 8800 Hz around a cutoff of 1760.
            let r = response(voice, FilterMode::High, 1760., 0., [2, 4, 64, 80]);
            let what = format!("{voice}: {r:.1?}");
            // Two poles give -0.2 dB at 4 times the cutoff, and the open
            // reference is itself 0.2 to 0.8 dB down up here. A low-pass left
            // at 1.65 times the cutoff would take over 15 dB.
            assert!(r[2].abs() < 1.5 && r[3].abs() < 1.5, "{what}");
            // Ideal: 11.9 dB from C/8 to C/4. One pole gives 6, four give 24.
            assert!((9. ..15.).contains(&(r[1] - r[0])), "{what}");
            assert!(r[0] < -28., "{what}");
        }
    }

    /// Velvet's second low-pass opens in the new modes; it is not taken out.
    /// Without it the last octave, where the aliases are, comes out 3 dB up.
    #[test]
    fn velvet_is_no_brighter_at_the_top_than_poly() {
        for (mode, cutoff) in [(FilterMode::High, 880.), (FilterMode::Band, 7040.)] {
            let [poly, velvet] =
                ["poly", "velvet"].map(|voice| response(voice, mode, cutoff, 0., [128, 136]));
            for (p, v) in poly.iter().zip(velvet) {
                assert!((p - v).abs() < 0.5, "{mode:?}: {poly:.1?} {velvet:.1?}");
            }
        }
    }

    #[test]
    fn high_resonance_lifts_the_cutoff() {
        for voice in VOICES {
            let [below, soft] = response(voice, FilterMode::High, 880., 0., [1, 8]);
            let [_, hard] = response(voice, FilterMode::High, 880., 1., [1, 8]);
            assert!(below < -24., "{voice}: not a high-pass, {below}");
            // The gain at the cutoff is 1/damping: 16 dB between the ends.
            assert!(hard - soft > 9., "{voice}: {soft} {hard}");
        }
    }

    #[test]
    fn the_filter_envelope_moves_the_new_modes() {
        for voice in VOICES {
            for mode in [FilterMode::Band, FilterMode::High] {
                let mut l = layer(voice);
                patch(&mut l).filter_mode = mode;
                patch(&mut l).lfo_depth = 0.;
                l.performance = Some(Performance {
                    filter_octaves: 2.,
                    filter_attack_ms: 1.,
                    filter_sustain: 1.,
                    ..Performance::default()
                });
                l.lanes = vec![held(Param::CutoffHz, 500.)];
                let swept = dry(&l);
                patch(&mut l).filter_mode = FilterMode::Low;
                assert!(swept != dry(&l), "{voice} {mode:?}: still low");
                patch(&mut l).filter_mode = mode;
                l.performance.as_mut().unwrap().filter_octaves = 0.;
                assert!(swept != dry(&l), "{voice} {mode:?}: idle");
                l.lanes = vec![held(Param::CutoffHz, 2000.)];
                // From 50 ms on, both filters have forgotten the attack.
                let what = format!("{voice} {mode:?}");
                close(&swept[2400..BEAT], &dry(&l)[2400..BEAT], 1e-4, &what);
            }
        }
    }

    #[test]
    fn the_lfo_moves_the_new_modes() {
        for voice in VOICES {
            for mode in [FilterMode::Band, FilterMode::High] {
                let mut l = layer(voice);
                patch(&mut l).filter_mode = mode;
                patch(&mut l).lfo_depth = 0.6;
                patch(&mut l).lfo_hz = 3.;
                l.lanes = vec![held(Param::CutoffHz, 900.)];
                let swept = dry(&l);
                patch(&mut l).filter_mode = FilterMode::Low;
                assert!(swept != dry(&l), "{voice} {mode:?}: still low");
                patch(&mut l).filter_mode = mode;
                patch(&mut l).lfo_depth = 0.;
                assert!(swept != dry(&l), "{voice} {mode:?}: idle");
                // Full depth is 1.65 octaves each way.
                l.lanes = vec![per_frame(|i| {
                    let wave = (std::f64::consts::TAU * 3. * i / RATE as f64).sin();
                    900. * (wave * 0.6 * 1.65).exp2()
                })];
                let what = format!("{voice} {mode:?}");
                close(&swept, &dry(&l), 2e-3, &what);
            }
        }
    }

    #[test]
    fn a_fast_cutoff_lane_at_full_resonance_neither_clicks_nor_blows_up() {
        // The whole range up and down, 100 times a second.
        let sweep = Lane {
            param: Param::CutoffHz,
            points: (0..150)
                .map(|i| Point {
                    beat: f64::from(i) / 50.,
                    value: if i % 2 == 0 { 35. } else { 16000. },
                    curve: Curve::Linear,
                    c1: None,
                    c2: None,
                })
                .collect(),
        };
        let step = |audio: &[Stereo]| {
            audio
                .windows(2)
                .fold(0_f32, |a, x| a.max((x[1][0] - x[0][0]).abs()))
        };
        for voice in VOICES {
            for key in [33, 60, 96] {
                let mut l = layer(voice);
                l.notes = vec![note(0., 1., key)];
                l.lanes = vec![sweep.clone(), held(Param::Resonance, 1.)];
                let low = dry(&l);
                // The same note with the filter open: its own edges are the
                // measure of what is not a click.
                l.lanes[0] = held(Param::CutoffHz, 16000.);
                l.lanes[1] = held(Param::Resonance, 0.);
                let open = dry(&l);
                l.lanes = vec![sweep.clone(), held(Param::Resonance, 1.)];
                for mode in [FilterMode::Band, FilterMode::High] {
                    patch(&mut l).filter_mode = mode;
                    let audio = dry(&l);
                    let what = format!(
                        "{voice} key {key} {mode:?}: peak {} step {}; low {} {}, open {} {}",
                        peak(&audio),
                        step(&audio),
                        peak(&low),
                        step(&low),
                        peak(&open),
                        step(&open)
                    );
                    assert!(audio != low, "{what}: still low");
                    assert!(peak(&audio) > 0.001, "{what}");
                    let loud = peak(&low).max(peak(&open));
                    assert!(peak(&audio) < 3. * loud, "{what}");
                    assert!(step(&audio) < 3. * step(&low).max(step(&open)), "{what}");
                }
            }
        }
    }

    #[test]
    fn every_mode_stays_bounded_at_the_extremes() {
        for voice in VOICES {
            for mode in MODES {
                for hz in [35., 16000.] {
                    for resonance in [0., 1.] {
                        for octaves in [-5., 5.] {
                            let mut l = layer(voice);
                            l.notes = vec![note(0., 0.5, 0), note(0.5, 0.5, 127)];
                            patch(&mut l).filter_mode = mode;
                            patch(&mut l).cutoff_hz = Some(hz);
                            patch(&mut l).resonance = Some(resonance);
                            patch(&mut l).drive = 1.;
                            patch(&mut l).lfo_depth = 1.;
                            patch(&mut l).lfo_hz = 12.;
                            l.performance = Some(Performance {
                                filter_octaves: octaves,
                                filter_attack_ms: 1.,
                                cutoff_tracking: 2.,
                                ..Performance::default()
                            });
                            // `dry` refuses anything not finite or over 32.
                            let audio = dry(&l);
                            assert!(peak(&audio) > 0., "{voice} {mode:?} {hz}");
                            assert!(peak(&audio) < 8., "{voice} {mode:?} {hz}");
                        }
                    }
                }
            }
        }
    }
}
