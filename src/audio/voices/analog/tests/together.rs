//! What moves a note, with more than one source at work, and the operator and
//! noise beside controls their own tests hold still.
use super::envelope::{SETTLED, VOICES, close, gain, partial, peak, set_envelope, still, with};
use super::*;
use crate::model::{FilterMode, Target, Wave};

const HELD_OPEN: [f64; 4] = [1., 1., 1., 200.];

fn render_at(l: &Layer, frames: usize, cc: f32) -> Vec<Stereo> {
    let mut audio = vec![[0.; 2]; frames];
    voices::perform(&mut audio, &vec![cc; frames], l, BEAT as f64, 42);
    audio
}

fn render(l: &Layer, frames: usize) -> Vec<Stereo> {
    render_at(l, frames, 0.5)
}

fn rms(audio: &[Stereo]) -> f64 {
    let sum: f64 = audio.iter().flatten().map(|&x| f64::from(x).powi(2)).sum();
    (sum / (2 * audio.len()) as f64).sqrt()
}

/// Every source at once, on overlapping notes.
fn busy(voice: &str) -> Layer {
    let mut l = with(&layer(voice), |p| {
        set_envelope(p, [30., 200., 0.3, 150.]);
        p.filter_octaves = 1.;
        p.mod_pitch_semitones = 3.;
        p.mod_cutoff_octaves = 1.;
        p.mod_resonance = 0.3;
        p.mod_level_db = -9.;
        p.fm_index = 0.2;
        p.mod_fm_index = 0.4;
        p.vel_fm_index = 0.1;
        p.vel_cutoff_octaves = -1.;
        p.vel_mod_amount = 0.5;
        p.mod_filter = 0.6;
        p.noise_level = 0.5;
        p.gear_mix = 0.2;
    });
    l.notes = vec![note(0., 0.6, 48), note(0.25, 0.9, 60), note(1.1, 0.3, 55)];
    let synth = l.synth.as_mut().unwrap();
    synth.lfo2_target = Target::Pan;
    synth.lfo2_wave = Wave::SampleHold;
    synth.lfo2_depth = 0.5;
    synth.lfo2_hz = 9.;
    l
}

#[test]
fn a_copy_taken_mid_note_goes_on_as_the_original_does() {
    for voice in VOICES {
        for legato in [false, true] {
            let l = with(&busy(voice), |p| p.legato = legato);
            let expected = render(&l, FRAMES);
            let mut cursor = Cursor::new(&l, BEAT as f64);
            let mut original = Scheduler::new(&l, BEAT as f64, 42);
            let mut copy = None;
            for (now, expected) in expected.iter().enumerate() {
                if now == 4_321 {
                    copy = Some(original.clone());
                }
                cursor.advance();
                for player in [Some(&mut original), copy.as_mut()].into_iter().flatten() {
                    let mut frame = [0.; 2];
                    player.tick(&mut frame, now, 0.5, &l, &cursor, 0.);
                    assert_eq!(frame, *expected, "{voice} {legato} frame {now}");
                }
            }
        }
    }
}

#[test]
fn an_open_filter_keeps_the_level_at_any_share_drive_and_cc() {
    let mut worst = 0_f64;
    for voice in VOICES {
        for key in [36, 60] {
            for cc in [0., 1.] {
                for index in [0.1, 0.4, 1.] {
                    for drive in [0., 0.5, 1.] {
                        let mut l = still(voice, key, 1.);
                        l.lanes = vec![
                            lane(Param::RingMix, index, index),
                            lane(Param::ModRatio, 4.5, 4.5),
                        ];
                        let synth = l.synth.as_mut().unwrap();
                        synth.drive = drive;
                        synth.cutoff_hz = Some(16_000.);
                        synth.resonance = Some(0.);
                        let around = rms(&render_at(&l, BEAT, cc)[SETTLED]);
                        let l = with(&l, |p| p.mod_filter = 1.);
                        let through = rms(&render_at(&l, BEAT, cc)[SETTLED]);
                        let db = 20. * (through / around).log10();
                        worst = worst.max(db.abs());
                        assert!(
                            db.abs() < 3.,
                            "{voice} {key} cc {cc} index {index} drive {drive}: {db} dB"
                        );
                    }
                }
            }
        }
    }
    println!("furthest {worst:.2} dB");
}

#[test]
fn a_level_envelope_multiplies_the_level_lfo_and_leaves_the_pan_alone() {
    for voice in VOICES {
        let mut l = still(voice, 60, 1.);
        let synth = l.synth.as_mut().unwrap();
        (synth.lfo_target, synth.lfo_depth, synth.lfo_hz) = (Target::Level, 0.7, 5.);
        (synth.lfo2_target, synth.lfo2_depth, synth.lfo2_hz) = (Target::Pan, 0.8, 3.);
        for db in [-24., 24.] {
            let moved = with(&l, |p| {
                set_envelope(p, HELD_OPEN);
                p.mod_level_db = db;
            });
            let factor = 10_f32.powf(db as f32 / 20.);
            let expected: Vec<_> = render(&l, BEAT)[48..]
                .iter()
                .map(|x| x.map(|x| x * factor))
                .collect();
            close(&render(&moved, BEAT)[48..], &expected, 1e-5, voice);
        }
    }
}

#[test]
fn opposite_cutoff_sources_cancel_even_where_each_alone_meets_a_limit() {
    for voice in VOICES {
        let mut l = layer(voice);
        l.synth.as_mut().unwrap().cutoff_hz = Some(9_000.);
        l.notes[0].vel = 127;
        let moved = with(&l, |p| {
            p.filter_octaves = 5.;
            p.mod_cutoff_octaves = -5.;
            // The filter envelope's own times.
            let times = [
                p.filter_attack_ms,
                p.filter_decay_ms,
                p.filter_sustain,
                p.filter_release_ms,
            ];
            set_envelope(p, times);
        });
        close(&render(&moved, BEAT), &render(&l, BEAT), 1e-4, voice);
        let lifted = with(&l, |p| {
            set_envelope(p, HELD_OPEN);
            p.mod_cutoff_octaves = -4.;
            p.vel_cutoff_octaves = 4.;
        });
        close(
            &render(&lifted, BEAT)[2_000..],
            &render(&l, BEAT)[2_000..],
            1e-3,
            voice,
        );
    }
}

#[test]
fn the_highest_key_bent_up_stops_at_the_pitch_ceiling() {
    for voice in VOICES {
        let mut top = still(voice, 127, 1.);
        top.synth.as_mut().unwrap().attack_ms = 1.;
        // The operator at index 0 and the gear tone are both plain sines.
        let sine = with(&top, |p| {
            set_envelope(p, HELD_OPEN);
            p.mod_pitch_semitones = 12.;
            p.vel_fm_index = 1.;
            p.mod_fm_index = -2.;
        });
        let geared = with(&top, |p| {
            set_envelope(p, HELD_OPEN);
            p.mod_pitch_semitones = 12.;
            p.gear_mix = 1.;
        });
        for (what, l) in [("operator", sine), ("gear", geared)] {
            let audio = render(&l, BEAT);
            let g = gain(&l, SETTLED.start, BEAT, f64::from(l.notes[0].vel) / 127.);
            let at = partial(&audio[SETTLED], 16_000.);
            assert!((at - g).abs() < 0.02 * g, "{voice} {what}: {at} not {g}");
            let whole = rms(&audio[SETTLED]) * std::f64::consts::SQRT_2;
            assert!((whole - g).abs() < 0.02 * g, "{voice} {what}: {whole}");
        }
    }
}

#[test]
fn the_gear_tone_replaces_the_noise_and_the_filtered_operator() {
    for voice in VOICES {
        let geared = with(&still(voice, 60, 1.), |p| p.gear_mix = 1.);
        let all = with(&geared, |p| {
            p.noise_level = 1.;
            p.fm_index = 1.;
            p.mod_filter = 0.5;
        });
        close(&render(&all, BEAT), &render(&geared, BEAT), 1e-6, voice);
    }
}

#[test]
fn noise_passes_the_filter_mode_and_follows_the_moves() {
    for voice in VOICES {
        // At a whole share only the noise and the operator are left; the
        // operator goes around, and is the same in both.
        let noisy = |octaves: f64, level: f64| {
            let mut l = with(&still(voice, 60, 1.), |p| {
                set_envelope(p, HELD_OPEN);
                p.fm_index = 1.;
                p.noise_level = level;
                p.noise_decay_ms = 5000.;
                p.mod_cutoff_octaves = octaves;
            });
            let synth = l.synth.as_mut().unwrap();
            synth.drive = 0.;
            synth.cutoff_hz = Some(1_000.);
            synth.resonance = Some(0.);
            synth.filter_mode = FilterMode::Low;
            render(&l, BEAT)
        };
        let noise = |octaves| {
            let (with, without) = (noisy(octaves, 1.), noisy(octaves, 0.));
            let only: Vec<Stereo> = with
                .iter()
                .zip(&without)
                .map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
                .collect();
            assert!(peak(&only) > 1e-3, "{voice}: no noise");
            rms(&only[SETTLED])
        };
        // White noise through a low-pass grows by the root of its width.
        let ratio = noise(2.) / noise(0.);
        assert!((ratio - 2.).abs() < 0.4, "{voice}: {ratio}");
    }
}
