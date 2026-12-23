//! End-to-end measurements on the actual PCM words, including scheduling,
//! summing, DC filter, gain and the stem writer. No normalization between arms.
use phyzome::audio;
use phyzome::control::{Cursor, Curve, Gesture, Lane, Link, Param, Performance, Point};
use phyzome::model::{Layer, Note, Project, Synth, Target};
use std::f64::consts::TAU;

const BEAT: usize = 24_000;

fn note(beat: f64, len: f64, key: u8) -> Note {
    Note {
        beat,
        len,
        key,
        vel: 100,
    }
}

fn fixture(voice: &str, notes: Vec<Note>) -> Layer {
    let mut synth = Synth::for_voice(voice).unwrap();
    synth.lfo_depth = 0.;
    synth.attack_ms = 75.;
    synth.release_ms = 125.;
    synth.detune_cents = 0.;
    Layer {
        clips: vec![],
        duck: None,
        voice_processing: None,
        resonators: None,
        resonator_key: None,
        continuous: None,
        group: None,
        off: vec![],
        id: "solo".into(),
        voice: voice.into(),
        gain: 0.3,
        pan: 0.,
        width: 1.,
        bass_mono_hz: 0.,
        tone: 0.4,
        space: 0.,
        mute: false,
        synth: Some(synth),
        drum: None,
        performance: Some(Performance {
            stable: true,
            legato: true,
            drift: 0.,
            scoop: 0.,
            ..Performance::default()
        }),
        lanes: vec![],
        gestures: vec![],
        notes,
        automation: vec![],
    }
}

fn pcm(layer: &Layer, seed: u64) -> Vec<i32> {
    pcm_channel(layer, seed, 0)
}

fn pcm_channel(layer: &Layer, seed: u64, channel: usize) -> Vec<i32> {
    let project = Project {
        version: 1,
        saved_by: None,
        title: "Join".into(),
        bpm: 120.,
        tempo_map: vec![],
        video: None,
        beats: 2.,
        seed,
        memory: None,
        layers: vec![layer.clone()],
    };
    render_channel(&project, channel)
}

fn render_channel(project: &Project, channel: usize) -> Vec<i32> {
    let out = tempfile::tempdir().unwrap();
    audio::render(project, out.path()).unwrap();
    let stem = std::fs::read(out.path().join("stems/solo.wav")).unwrap();
    let (chunks, remainder) = stem[44..].as_chunks::<6>();
    assert!(remainder.is_empty());
    let frames: Vec<_> = chunks
        .iter()
        .map(|frame| {
            let b = &frame[channel * 3..];
            i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8
        })
        .collect();
    assert!(frames.iter().any(|x| x.abs() > 10_000));
    frames
}

#[test]
fn tempo_map_legato_at_ramp_endpoint_is_one_attack() {
    let mut project = Project {
        version: 1,
        saved_by: None,
        title: "Join".into(),
        bpm: 120.,
        video: None,
        tempo_map: serde_json::from_str(
            r#"[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":1,"bpm":240}]"#,
        )
        .unwrap(),
        beats: 2.,
        seed: 123,
        memory: None,
        layers: vec![fixture("velvet", vec![note(0., 2., 69)])],
    };
    let held = render_channel(&project, 0);
    project.layers[0].notes = vec![note(0., 1., 69), note(1., 1., 69)];
    assert!(held == render_channel(&project, 0));
    project.layers[0].performance.as_mut().unwrap().legato = false;
    let struck = render_channel(&project, 0);
    // 24000 ln(2) rounds to frame 16636.
    assert!(held[..16636] == struck[..16636]);
    assert!(held[16636..17000] != struck[16636..17000]);

    // Nonzero onset: the first duration is a difference of mapped positions.
    project.tempo_map[1].beat = 4.;
    project.beats = 5.;
    let layer = &mut project.layers[0];
    layer.performance.as_mut().unwrap().legato = true;
    layer.notes = vec![note(3., 2., 69)];
    let held = render_channel(&project, 0);
    project.layers[0].notes = vec![note(3., 1., 69), note(4., 1., 69)];
    assert!(held == render_channel(&project, 0));
    project.layers[0].performance.as_mut().unwrap().legato = false;
    let struck = render_channel(&project, 0);
    assert!(held[..66542] == struck[..66542]);
    assert!(held[66542..67000] != struck[66542..67000]);
}

#[test]
fn touching_keys_carry_the_whole_voice_but_retrigger_is_another_attack() {
    let mut layer = fixture("velvet", vec![note(0., 2., 69)]);
    let p = layer.performance.as_mut().unwrap();
    p.sustain = 0.57;
    p.filter_octaves = -2.;
    p.filter_decay_ms = 800.;
    let held = pcm(&layer, 123);
    layer.notes = vec![note(0., 1., 69), note(1., 1., 69)];
    assert!(held == pcm(&layer, 123));
    layer.performance.as_mut().unwrap().legato = false;
    let struck = pcm(&layer, 123);
    assert!(held[..BEAT] == struck[..BEAT]);
    assert!(
        held[BEAT..]
            .iter()
            .zip(&struck[BEAT..])
            .any(|(a, b)| (a - b).abs() > 10_000)
    );
}

#[test]
fn latest_key_returns_to_held_key_even_for_unsorted_notes_and_ties() {
    let mut layer = fixture(
        "poly",
        vec![note(0.5, 0.5, 72), note(0., 2., 60), note(0.5, 0.25, 67)],
    );
    let nested = pcm(&layer, 1);
    layer.notes = vec![
        note(0., 0.5, 60),
        note(0.5, 0.25, 67),
        note(0.75, 0.25, 72),
        note(1., 1., 60),
    ];
    assert!(nested == pcm(&layer, 1));
    layer.notes = vec![note(0., 2., 60)];
    assert!(nested[BEAT / 2..BEAT] != pcm(&layer, 1)[BEAT / 2..BEAT]);
}

// Hann-weighted projection spanning 20 ms, well inside a 200 ms slide.
fn strength(samples: &[i32], center: usize, hz: f64) -> f64 {
    let (mut re, mut im) = (0., 0.);
    for (i, &x) in samples[center - 480..center + 480].iter().enumerate() {
        let w = 0.5 - 0.5 * (TAU * i as f64 / 960.).cos();
        let (sin, cos) = (TAU * hz * i as f64 / 48_000.).sin_cos();
        re += cos * w * f64::from(x);
        im += sin * w * f64::from(x);
    }
    re.hypot(im)
}

fn pitch_lane(points: &[(f64, f64)]) -> Lane {
    Lane {
        param: Param::PitchSemitones,
        points: points
            .iter()
            .map(|&(beat, value)| Point {
                beat,
                value,
                curve: Curve::Linear,
                c1: None,
                c2: None,
            })
            .collect(),
    }
}

// Bracket the fundamental closely enough to distinguish a fractional
// semitone from the nearest key, even within the short glide window.
fn assert_pitch(samples: &[i32], center: usize, semitones_from_a4: f64) {
    let hz = 440. * (semitones_from_a4 / 12.).exp2();
    let peak = strength(samples, center, hz);
    for ratio in [0.976, 1.024, 0.9, 1.1] {
        let other = strength(samples, center, hz * ratio);
        assert!(
            peak > other,
            "frame {center}: {hz} Hz strength {peak} vs {other} at ratio {ratio}"
        );
    }
}

#[test]
fn held_pitch_bends_linearly_in_semitones_on_each_analog_voice() {
    for voice in ["round", "poly", "velvet"] {
        let mut layer = fixture(voice, vec![note(0., 2., 69)]);
        let plain = pcm(&layer, 32);
        layer.lanes.push(pitch_lane(&[(0., 0.), (1., 0.)]));
        assert!(plain == pcm(&layer, 32), "{voice}: zero pitch lane");

        layer.lanes[0] = pitch_lane(&[(0., -12.), (0.5, -12.), (1.5, 12.)]);
        let bent = pcm(&layer, 32);
        assert!(bent == pcm(&layer, 32), "{voice}: repeat render");
        assert_pitch(&bent, BEAT / 4, -12.);
        assert_pitch(&bent, 11 * BEAT / 16, -7.5);
        assert_pitch(&bent, BEAT, 0.);
        assert_pitch(&bent, 21 * BEAT / 16, 7.5);
        assert_pitch(&bent, 7 * BEAT / 4, 12.);
    }
}

#[test]
fn gesture_bends_do_not_accumulate_under_a_filter_lfo() {
    let mut layer = fixture("round", vec![note(0., 2., 69)]);
    layer.gestures.push(Gesture {
        id: "lift".into(),
        points: pitch_lane(&[(0., 0.), (0.5, 0.), (1., 1.)]).points,
        links: vec![Link {
            param: Param::PitchSemitones,
            from: -3.,
            to: 5.,
        }],
    });
    for depth in [0., 0.8] {
        let synth = layer.synth.as_mut().unwrap();
        synth.lfo_target = Target::Filter;
        synth.lfo_depth = depth;
        let bent = pcm(&layer, 32);
        assert_pitch(&bent, BEAT / 4, -3.);
        assert_pitch(&bent, 3 * BEAT / 4, 1.);
        assert_pitch(&bent, 7 * BEAT / 4, 5.);
    }
}

#[test]
fn every_voice_in_a_held_chord_moves() {
    // Separated fundamentals, none an overtone of another.
    let offsets = [12, 17, 21];
    let notes = offsets.iter().map(|&n| note(0., 2., 69 + n)).collect();
    let mut layer = fixture("poly", notes);
    layer.performance.as_mut().unwrap().legato = false;
    layer
        .lanes
        .push(pitch_lane(&[(0., 0.), (0.5, 0.), (1., 2.)]));
    let bent = pcm(&layer, 32);
    for n in offsets.map(f64::from) {
        assert_pitch(&bent, BEAT / 4, n);
        assert_pitch(&bent, 3 * BEAT / 2, n + 2.);
        let hz = 440. * (n / 12.).exp2();
        let after = 3 * BEAT / 2;
        assert!(
            strength(&bent, after, hz * (2_f64 / 12.).exp2()) > 2. * strength(&bent, after, hz)
        );
    }
}

#[test]
fn hold_step_during_release_slews_over_four_ms() {
    let mut layer = fixture("round", vec![note(0., 1., 69)]);
    let plain = pcm(&layer, 32);
    let mut lane = pitch_lane(&[(0., 0.), (1.0625, 12.)]);
    lane.points[0].curve = Curve::Hold;
    layer.lanes.push(lane);
    let step = BEAT + BEAT / 16;
    let mut cursor = Cursor::new(&layer, BEAT as f64);
    for frame in 0..=step + 192 {
        cursor.advance();
        let count = (frame + 1).saturating_sub(step).min(192);
        assert_eq!(cursor.get(Param::PitchSemitones), Some(count as f32 / 16.));
    }
    let bent = pcm(&layer, 32);
    assert!(bent[..step] == plain[..step]);
    assert_pitch(&plain, step + 1200, 0.);
    assert_pitch(&bent, step + 1200, 12.);
    // Bound discontinuities across the entire slew by nearby waveform slopes.
    let slope = |x: &[i32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap();
    assert!(slope(&bent[step - 1..step + 193]) < 2 * slope(&bent[step + 193..step + 673]));
}

#[test]
fn high_poly_bends_plateau_at_16khz_before_detune() {
    let mut layer = fixture("poly", vec![note(0., 2., 127)]);
    layer.synth.as_mut().unwrap().detune_cents = 30.;
    layer.performance.as_mut().unwrap().scoop = 1.;
    layer.lanes.push(pitch_lane(&[(0., 12.)]));
    let capped = pcm_channel(&layer, 32, 1);
    layer.lanes[0] = pitch_lane(&[(0., 8.)]);
    assert!(capped == pcm_channel(&layer, 32, 1));
    // After attack scoop, resolve the center and sharp right oscillator separately.
    for hz in [16_000., 16_000. * (30_f64 / 1200.).exp2()] {
        let peak = strength(&capped, BEAT, hz);
        for delta in [-40., 40.] {
            assert!(peak > 1.2 * strength(&capped, BEAT, hz + delta));
        }
    }
}

#[test]
fn pitch_lane_transposes_the_glide_and_preserves_pitch_lfo_excursions() {
    let mut layer = fixture("round", vec![note(0., 1., 69), note(1., 1., 81)]);
    layer.lanes.push(pitch_lane(&[(0., 5.)]));
    layer.performance.as_mut().unwrap().glide_ms = 200.;
    let glide = pcm(&layer, 32);
    assert_pitch(&glide, BEAT / 2, 5.);
    assert_pitch(&glide, BEAT + 4800, 11.);
    assert_pitch(&glide, 3 * BEAT / 2, 17.);

    // The 1 Hz sine reaches +45 and -45 cents before and after the glide.
    let synth = layer.synth.as_mut().unwrap();
    synth.lfo_target = Target::Pitch;
    synth.lfo_hz = 1.;
    synth.lfo_depth = 1.;
    let modulated = pcm(&layer, 32);
    assert_pitch(&modulated, BEAT / 2, 5.45);
    assert_pitch(&modulated, 3 * BEAT / 2, 16.55);
}

#[test]
fn zero_glide_joins_immediately_and_timed_glide_crosses_the_pitch_midpoint() {
    let mut layer = fixture("round", vec![note(0., 1., 69), note(1., 1., 81)]);
    layer.lanes.push(Lane {
        param: Param::CutoffHz,
        points: vec![Point {
            beat: 0.,
            value: 1100.,
            curve: Curve::Linear,
            c1: None,
            c2: None,
        }],
    });
    let instant = pcm(&layer, 32);
    layer.performance.as_mut().unwrap().glide_ms = 200.;
    let glide = pcm(&layer, 32);
    assert!(instant[..BEAT] == glide[..BEAT]);
    let mid = BEAT + 4800;
    let tritone = 440. * 2_f64.sqrt();
    assert!(strength(&instant, BEAT + 720, 880.) > 4. * strength(&instant, BEAT + 720, 440.));
    assert!(strength(&instant, mid, 880.) > 4. * strength(&instant, mid, tritone));
    for hz in [440., 880.] {
        assert!(strength(&glide, mid, tritone) > 4. * strength(&glide, mid, hz));
    }
    assert!(strength(&glide, BEAT + 11000, 880.) > 4. * strength(&glide, BEAT + 11000, tritone));
    // A connected voice shouldn't disappear through a long second attack.
    assert!(strength(&instant, BEAT + 720, 880.) > 0.5 * strength(&instant, mid, 880.));
    let edge = (instant[BEAT] - instant[BEAT - 1]).abs();
    let nearby = instant[BEAT + 144..BEAT + 960]
        .windows(2)
        .map(|x| (x[1] - x[0]).abs())
        .max()
        .unwrap();
    assert!(edge < 2 * nearby, "edge={edge}, nearby={nearby}");
}

#[test]
fn stable_identity_survives_a_one_sample_shift_but_not_a_seed_edit() {
    let mut layer = fixture("velvet", vec![note(0., 1., 76)]);
    let origin = pcm(&layer, 7);
    layer.notes[0].beat = 1. / BEAT as f64;
    let shifted = pcm(&layer, 7);
    assert!(origin[..origin.len() - 1] == shifted[1..]);
    assert!(shifted != pcm(&layer, 8));
    layer.performance.as_mut().unwrap().stable = false;
    assert!(shifted != pcm(&layer, 7));
}
