//! Where the waveforms, the LFOs and the pulse width meet lanes, drift, each
//! other and `preview`.
use super::osc::{VOICES, close, held, patch, paths, perf, phrase, play};
use super::*;
use crate::model::OscWave;

const PULSED: [&str; 2] = ["poly", "velvet"];

fn hold(param: Param, points: &[(f64, f64)]) -> Lane {
    let mut l = lane(param, 0., 0.);
    let blank = l.points[0];
    l.points = points
        .iter()
        .map(|&(beat, value)| Point {
            beat,
            value,
            ..blank
        })
        .collect();
    l
}

#[test]
fn a_jump_in_the_rate_does_not_replay_a_jump_in_the_shape() {
    // 0.5 s into a cycle of 100 s the rate leaps to 12 Hz. 3 ms are then more
    // of a cycle than has passed, but the shape has long since settled.
    for voice in VOICES {
        for shape in [Wave::Square, Wave::SampleHold] {
            let mut l = layer(voice);
            l.notes = vec![note(0., 1000., 60)];
            let s = patch(&mut l);
            s.lfo_target = Target::Level;
            s.lfo_wave = shape;
            s.lfo_hz = 0.01;
            s.lfo_depth = 1.;
            let steady = play(&l, 29_000, 42);
            l.lanes = vec![hold(Param::LfoHz, &[(0., 0.01), (2., 12.)])];
            let leapt = play(&l, 29_000, 42);
            close(
                &leapt[1_000..25_500],
                &steady[1_000..25_500],
                1e-6,
                &format!("{voice} {shape:?}"),
            );
            assert!(leapt[26_100..] != steady[26_100..], "{voice}: no leap");
        }
    }
}

#[test]
fn drift_and_pwm_never_carry_the_edge_past_the_end() {
    // Past the end a narrow pulse falls silent and comes back inverted.
    let quietest = |l: &Layer| {
        play(l, 6 * RATE, 42)[4_800..]
            .chunks(2_400)
            .map(|x| x.iter().map(|x| x[0] * x[0]).sum::<f32>().sqrt())
            .fold(f32::INFINITY, f32::min)
    };
    for voice in PULSED {
        for width in [0.05, 0.95] {
            let mut l = layer(voice);
            l.notes = vec![note(0., 1000., 57)];
            let s = patch(&mut l);
            s.osc_wave = OscWave::Pulse;
            s.pulse_width = Some(width);
            s.lfo_depth = 0.;
            if s.pwm.is_some() {
                s.pwm = Some(0.);
            }
            l.lanes = vec![held(Param::CutoffHz, 16000.)];
            // The centre alone: detuned pairs beat by themselves.
            *perf(&mut l) = Performance {
                drift: 0.,
                scoop: 0.,
                stack: 0.,
                ..Performance::default()
            };
            let still = quietest(&l);
            perf(&mut l).drift = 1.;
            if voice == "velvet" {
                patch(&mut l).pwm = Some(1.);
            }
            let moving = quietest(&l);
            assert!(
                moving > 0.8 * still,
                "{voice} {width}: {moving} under {still}"
            );
        }
    }
}

#[test]
fn an_lfo_at_depth_0_is_no_lfo_whatever_its_shape_and_target() {
    for voice in VOICES {
        let mut l = phrase(voice);
        patch(&mut l).lfo_depth = 0.;
        let still = dry(&l);
        for target in [Target::Level, Target::Pan, Target::PulseWidth] {
            if voice == "round" && target == Target::PulseWidth {
                continue;
            }
            for shape in [Wave::Sine, Wave::Square, Wave::SmoothRandom] {
                patch(&mut l).lfo_target = target;
                patch(&mut l).lfo_wave = shape;
                for (path, l) in paths(&l) {
                    assert!(dry(&l) == still, "{voice} {target:?} {shape:?} {path}");
                }
            }
        }
    }
}

#[test]
fn a_width_lane_holds_its_first_value_before_its_first_point() {
    // So nothing switches, and nothing can click, where a lane starts.
    for voice in PULSED {
        let mut l = phrase(voice);
        l.lanes = vec![held(Param::PulseWidth, 0.2)];
        let constant = dry(&l);
        l.lanes = vec![hold(Param::PulseWidth, &[(0.75, 0.2), (1., 0.7)])];
        let late = dry(&l);
        assert!(late[..12_000] == constant[..12_000], "{voice}");
        assert!(late != constant, "{voice}: idle");
    }
}

#[test]
fn a_clone_taken_mid_song_goes_on_as_the_original() {
    for voice in VOICES {
        let mut l = phrase(voice);
        let s = patch(&mut l);
        s.osc_wave = OscWave::Pulse;
        s.lfo_target = Target::Level;
        s.lfo_wave = Wave::SampleHold;
        s.lfo_depth = 0.8;
        s.lfo2_target = Target::Pan;
        s.lfo2_wave = Wave::SmoothRandom;
        s.lfo2_hz = 9.;
        s.lfo2_depth = 1.;
        l.lanes = vec![lane(Param::LfoHz, 4., 12.)];
        let whole = play(&l, FRAMES, 42);
        for cut in [0, 1, 5_000, 11_111] {
            let mut cursor = Cursor::new(&l, BEAT as f64);
            let mut scheduler = Scheduler::new(&l, BEAT as f64, 42);
            for (i, wanted) in whole.iter().enumerate() {
                if i == cut {
                    scheduler = scheduler.clone();
                    scheduler.reserve(l.notes.len());
                }
                cursor.advance();
                let mut frame = [0.; 2];
                scheduler.tick(&mut frame, i, 0.5, &l, &cursor, 0.);
                assert!(frame == *wanted, "{voice}: frame {i}, cut at {cut}");
            }
        }
    }
}

#[test]
fn whatever_the_plain_path_leaves_out_calls_for_the_scheduler() {
    for voice in VOICES {
        let plain = layer(voice);
        assert!(!needs_scheduler(&plain), "{voice}");
        type Change = fn(&mut Synth);
        let changes: [(&str, Change); 6] = [
            ("osc_wave", |s| s.osc_wave = OscWave::Sine),
            ("pulse_width", |s| s.pulse_width = Some(0.3)),
            ("lfo_wave", |s| s.lfo_wave = Wave::SampleHold),
            ("lfo_target pan", |s| s.lfo_target = Target::Pan),
            ("lfo_target level", |s| s.lfo_target = Target::Level),
            ("lfo2_depth", |s| s.lfo2_depth = 0.1),
        ];
        for (what, change) in changes {
            let mut l = plain.clone();
            change(patch(&mut l));
            assert!(needs_scheduler(&l), "{voice} {what}");
        }
    }
}
