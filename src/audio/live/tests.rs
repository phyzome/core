//! What these prove: a layer produced in blocks is the same layer the offline
//! renderer produces in one piece, sample for sample.
//!
//! The oracle is [`crate::audio::layer_audio`], the renderer's own per-layer
//! stage: the f32 buffer after this layer's effects and before anything that
//! depends on the rest of the mix. It is the right stage to compare with
//! because it is exactly what `LayerVoice::process` claims to produce, and
//! because everything after it — the common trim and the rounding to PCM words
//! in `print_words` — is a decision about the *whole project*, which no block
//! driver can see. For a project that stays under the trim threshold the
//! renderer's stem file is `round(x * 8_388_608.)` of each sample compared here,
//! and one test checks that threshold is not reached for this fixture.

use super::{Field, LayerVoice, Setting, layer};
use crate::audio::{grid, layer_audio};
use crate::control::Param;
use crate::model::Project;
use serde_json::json;

mod band;
mod turned;

/// A dry `round` layer with a performance block, held and overlapping notes,
/// rests and a tail. Velocities are modest so the layer stays far below the
/// trim threshold.
fn score() -> Project {
    let json = r#"{
      "version": 1,
      "title": "live block playing",
      "bpm": 96.0,
      "beats": 25.0,
      "seed": 0,
      "layers": [
        {
          "id": "lead",
          "voice": "round",
          "gain": 0.37,
          "pan": 0.0,
          "tone": 0.38,
          "space": 0.0,
          "mute": false,
          "performance": {},
          "notes": [
            {"beat": 0.0,  "len": 1.0,  "key": 60, "vel": 42},
            {"beat": 0.5,  "len": 1.5,  "key": 64, "vel": 36},
            {"beat": 2.5,  "len": 0.5,  "key": 67, "vel": 39},
            {"beat": 3.0,  "len": 0.25, "key": 72, "vel": 33},
            {"beat": 4.0,  "len": 2.0,  "key": 59, "vel": 45},
            {"beat": 4.5,  "len": 0.5,  "key": 63, "vel": 30},
            {"beat": 7.0,  "len": 1.0,  "key": 65, "vel": 48},
            {"beat": 8.5,  "len": 0.5,  "key": 68, "vel": 36},
            {"beat": 9.0,  "len": 1.0,  "key": 61, "vel": 42},
            {"beat": 9.5,  "len": 1.5,  "key": 64, "vel": 39},
            {"beat": 12.0, "len": 1.0,  "key": 57, "vel": 51},
            {"beat": 13.5, "len": 0.25, "key": 71, "vel": 30},
            {"beat": 14.0, "len": 3.0,  "key": 55, "vel": 54},
            {"beat": 15.0, "len": 1.0,  "key": 62, "vel": 36},
            {"beat": 17.5, "len": 0.5,  "key": 66, "vel": 33},
            {"beat": 20.0, "len": 1.0,  "key": 64, "vel": 45},
            {"beat": 20.5, "len": 0.5,  "key": 68, "vel": 39},
            {"beat": 21.0, "len": 4.0,  "key": 60, "vel": 42}
          ],
          "automation": []
        }
      ]
    }"#;
    serde_json::from_str(json).expect("the fixture score parses")
}

/// The renderer's own buffer for one layer: the stage these tests compare with.
fn oracle(project: &Project, id: &str) -> Vec<[f32; 2]> {
    let (beat, frames) = grid(project);
    let scheduled = project.scheduled();
    let layer = scheduled
        .layers
        .iter()
        .find(|l| l.id == id)
        .expect("the fixture has this layer");
    layer_audio(layer, frames, beat, scheduled.seed).0
}

/// Produces the whole layer through `process`, in the given block sizes, used
/// in turn and repeated.
fn in_blocks(project: &Project, id: &str, sizes: &[usize]) -> Vec<[f32; 2]> {
    let mut voice = LayerVoice::prepare(project, id).expect("the fixture layer prepares");
    let mut out = Vec::with_capacity(voice.frames());
    let mut block = vec![[0f32; 2]; sizes.iter().copied().max().unwrap_or(1)];
    let mut i = 0;
    while voice.remaining() > 0 {
        let want = sizes[i % sizes.len()];
        let n = voice.process(&mut block[..want]);
        assert!(n > 0, "process made no progress with {n} frames left");
        out.extend_from_slice(&block[..n]);
        i += 1;
    }
    assert_eq!(
        voice.process(&mut block),
        0,
        "a finished layer keeps giving 0"
    );
    out
}

fn same(expected: &[[f32; 2]], got: &[[f32; 2]], what: &str) {
    assert_eq!(expected.len(), got.len(), "{what}: different lengths");
    for (frame, (a, b)) in expected.iter().zip(got).enumerate() {
        for ch in 0..2 {
            assert!(
                a[ch].to_bits() == b[ch].to_bits(),
                "{what}: frame {frame} channel {ch}: renderer {} (0x{:08x}) but blocks {} (0x{:08x})",
                a[ch],
                a[ch].to_bits(),
                b[ch],
                b[ch].to_bits()
            );
        }
    }
}

/// A reproducible spread of odd block lengths, including very short ones, with
/// no dependency on a random number generator.
fn irregular(seed: u64) -> Vec<usize> {
    let mut x = seed;
    let mut sizes = Vec::new();
    for _ in 0..512 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        sizes.push(1 + (x.wrapping_mul(0x2545_F491_4F6C_DD1D) % 300) as usize);
    }
    sizes
}

#[test]
fn blocks_of_any_size_match_the_renderer_sample_for_sample() {
    let project = score();
    let expected = oracle(&project, "lead");
    assert!(!expected.is_empty(), "the oracle produced nothing");

    for sizes in [vec![1], vec![64], vec![128], vec![256]] {
        let got = in_blocks(&project, "lead", &sizes);
        same(&expected, &got, &format!("blocks of {}", sizes[0]));
    }
    for seed in [0x5EED_0001u64, 0x5EED_0002] {
        let sizes = irregular(seed);
        let got = in_blocks(&project, "lead", &sizes);
        same(
            &expected,
            &got,
            &format!("irregular blocks, seed {seed:#x}"),
        );
    }
}

#[test]
fn the_whole_layer_is_produced_tail_and_all() {
    let project = score();
    let expected = oracle(&project, "lead");
    let voice = LayerVoice::prepare(&project, "lead").expect("prepares");
    assert_eq!(voice.frames(), expected.len());
    assert_eq!(voice.remaining(), expected.len());
    // The score is 25 beats at 96 BPM, and the renderer adds a four second
    // tail, so the layer runs well past the last note.
    assert_eq!(
        voice.frames(),
        (25. * 60. * 48000. / 96.) as usize + 4 * 48000
    );
}

#[test]
fn this_fixture_stays_under_the_trim_threshold() {
    // So the renderer's stem words are round(x * 8_388_608.) of these samples.
    let project = score();
    let peak = oracle(&project, "lead")
        .iter()
        .flatten()
        .fold(0f32, |m, x| m.max(x.abs()));
    assert!(
        peak < 0.94,
        "fixture peak {peak} reaches the trim threshold"
    );
}

#[test]
fn prepare_refuses_what_it_says_it_refuses() {
    let project = score();
    let refusal = |p: &Project, id: &str| match LayerVoice::prepare(p, id) {
        Err(why) => why,
        Ok(_) => panic!("{id} was accepted when it should have been refused"),
    };

    assert!(refusal(&project, "nope").contains("no layer with id nope"));

    let mut muted = score();
    muted.layers[0].mute = true;
    assert!(refusal(&muted, "lead").contains("makes no sound"));
}

/// A lane on a parameter the renderer holds across a note sends the renderer
/// down the scheduler, the same path this module always takes.
#[test]
fn a_lane_the_renderer_schedules_matches() {
    let mut project = score();
    project.layers[0].performance = None;
    project.layers[0].lanes = vec![
        serde_json::from_str(
            r#"{"param": "cutoff_hz",
                "points": [{"beat": 0.0, "value": 600.0}, {"beat": 20.0, "value": 4000.0}]}"#,
        )
        .expect("a lane parses"),
    ];
    let expected = oracle(&project, "lead");
    for sizes in [vec![1], vec![128], irregular(0x5EED_0005)] {
        let got = in_blocks(&project, "lead", &sizes);
        same(&expected, &got, "held lane");
    }
}

/// And a lane on a *mixing* parameter does not: `voices::perform` only reaches
/// the scheduler for a performance block or one of its held parameters, so with
/// a `gain` lane alone the renderer still renders note by note while this module
/// schedules. Nothing in either path is written to make these agree, so this
/// test is the only thing that says they do.
#[test]
fn a_lane_the_renderer_does_not_schedule_matches_too() {
    let mut project = score();
    project.layers[0].performance = None;
    project.layers[0].lanes = vec![
        serde_json::from_str(
            r#"{"param": "gain",
                "points": [{"beat": 0.0, "value": 0.2}, {"beat": 24.0, "value": 0.5}]}"#,
        )
        .expect("a lane parses"),
    ];
    let expected = oracle(&project, "lead");
    assert!(
        expected.iter().flatten().any(|x| *x != 0.),
        "the fixture produced silence, so this proves nothing"
    );
    for sizes in [vec![1], vec![128], irregular(0x5EED_0006)] {
        let got = in_blocks(&project, "lead", &sizes);
        same(&expected, &got, "mix lane");
    }
}

#[test]
fn a_velvet_layer_also_matches_the_renderer() {
    let mut project = score();
    project.layers[0].voice = "velvet".into();
    let expected = oracle(&project, "lead");
    let got = in_blocks(&project, "lead", &[128]);
    same(&expected, &got, "velvet in blocks of 128");
}

/// The fixture above has no performance block (an all-default one deserializes
/// to `None`), so the renderer renders it note by note while this module drives
/// the scheduler. This test is what licenses that: the two paths agree exactly.
#[test]
fn a_layer_of_plain_notes_takes_the_renderers_note_by_note_path() {
    let project = score();
    assert!(
        project.layers[0].performance.is_none(),
        "this test is about the path taken when there is no performance block"
    );
    let expected = oracle(&project, "lead");
    for sizes in [vec![1], vec![128], irregular(0x5EED_0003)] {
        let got = in_blocks(&project, "lead", &sizes);
        same(&expected, &got, "plain notes");
    }
}

/// And with a performance block that is *not* the default, so the renderer
/// takes the scheduler path too.
#[test]
fn a_performed_layer_matches_the_renderer() {
    let mut project = score();
    project.layers[0].performance = Some(
        serde_json::from_str(r#"{"legato": true, "glide_ms": 25.0}"#).expect("performance parses"),
    );
    assert!(
        project.layers[0].performance.is_some(),
        "a non-default performance block must survive parsing"
    );
    let expected = oracle(&project, "lead");
    for sizes in [
        vec![1],
        vec![64],
        vec![128],
        vec![256],
        irregular(0x5EED_0004),
    ] {
        let got = in_blocks(&project, "lead", &sizes);
        same(&expected, &got, "performed layer");
    }
}

/// The score's layer with this setting in the file itself, as an edit puts it.
fn with(project: &Project, setting: Setting, value: f64) -> Project {
    with_in(project, 0, setting, value)
}

/// The same for another layer than the first.
fn with_in(project: &Project, at: usize, setting: Setting, value: f64) -> Project {
    let mut json = serde_json::to_value(project).unwrap();
    let layer = &mut json["layers"][at];
    let voice = layer["voice"].as_str().unwrap().to_string();
    let id = setting.id();
    let synth = serde_json::to_value(crate::model::Synth::for_voice(&voice)).unwrap();
    let drum = serde_json::to_value(crate::model::Drum::for_voice(&voice)).unwrap();
    let is = |names: &[&str]| names.contains(&id);
    if let Some(played) = id.strip_prefix("performance.") {
        layer["performance"][played] = if played == "gear_num" || played == "gear_den" {
            (value.round() as u8).into()
        } else {
            value.into()
        };
    } else if let Some(ducked) = id.strip_prefix("duck.") {
        layer["duck"][ducked] = value.into();
    } else if is(&["tone", "space", "width", "gain", "pan", "bass_mono_hz"]) {
        layer[id] = value.into();
    } else if matches!(setting, Setting::Lane(p) if p.fixed().is_some()) {
        let lanes = layer.get("lanes").cloned().unwrap_or_else(|| json!([]));
        let mut lanes = lanes.as_array().unwrap().clone();
        lanes.retain(|l| l["param"] != id);
        lanes.push(json!({"param": id, "points": [{"beat": 0, "value": value}]}));
        layer["lanes"] = lanes.into();
    } else {
        let (key, patch) = if drum.is_null() {
            ("synth", synth)
        } else {
            ("drum", drum)
        };
        if layer.get(key).is_none_or(|s| s.is_null()) {
            layer[key] = patch;
        }
        layer[key][id] = value.into();
    }
    let mut edited: Project = serde_json::from_value(json).unwrap();
    // Text has no recordings.
    let clips = |p: &mut Project| -> Vec<_> {
        let all = p.layers.iter().flat_map(|l| &l.clips);
        all.map(|c| c.samples.clone()).collect()
    };
    let samples = clips(&mut project.clone());
    let all = edited.layers.iter_mut().flat_map(|l| &mut l.clips);
    all.zip(samples).for_each(|(c, s)| c.samples = s);
    edited
}

const TURNS: [(Setting, f64); 10] = [
    (Setting::Lane(Param::Tone), 0.9),
    (Setting::Lane(Param::DetuneCents), 21.),
    (Setting::Lane(Param::Drive), 0.85),
    (Setting::Lane(Param::LfoDepth), 0.7),
    (Setting::Lane(Param::LfoHz), 3.5),
    (Setting::Field(Field::AttackMs), 180.),
    (Setting::Field(Field::ReleaseMs), 900.),
    (Setting::Field(Field::Space), 0.6),
    (Setting::Lane(Param::CutoffHz), 2400.),
    (Setting::Lane(Param::Resonance), 0.8),
];

fn velvet() -> Project {
    let mut p = score();
    p.layers[0].voice = "velvet".into();
    p
}

fn poly() -> Project {
    let mut p = score();
    p.layers[0].voice = "poly".into();
    p
}

#[test]
fn a_setting_changed_before_the_first_frame_is_the_edited_score() {
    for project in [score(), velvet(), poly()] {
        // An LFO that is there, so that its rate says something.
        let project = with(&project, Setting::Lane(Param::LfoDepth), 0.4);
        for (setting, value) in TURNS {
            let edited = with(&project, setting, value);
            let expected = oracle(&edited, "lead");
            let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
            voice.set(setting, value as f32);
            let mut got = vec![[0.; 2]; voice.frames()];
            voice.process(&mut got);
            let worst = expected
                .iter()
                .flatten()
                .zip(got.iter().flatten())
                .fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            let changed = oracle(&project, "lead")
                .iter()
                .flatten()
                .zip(expected.iter().flatten())
                .fold(0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(changed > 1e-3, "{setting:?} changes nothing here");
            // The rate's phase is summed up instead of multiplied out.
            assert!(
                worst < 2e-5,
                "{setting:?} on {}: {worst}",
                project.layers[0].voice
            );
        }
    }
}

#[test]
fn every_setting_can_be_swept_while_notes_sound() {
    for project in [score(), velvet(), poly()] {
        let step = |x: &[[f32; 2]]| {
            x.windows(2)
                .fold(0f32, |m, w| m.max((w[1][0] - w[0][0]).abs()))
        };
        let quiet = step(&oracle(
            &with(&project, Setting::Lane(Param::Drive), 1.),
            "lead",
        ));
        for (setting, value) in TURNS {
            let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
            let mut out = vec![[0.; 2]; voice.frames()];
            // Up and down in 200 ms, in steps of 32 frames.
            for (n, block) in out.chunks_mut(32).enumerate() {
                let up = 1. - ((n % 300) as f32 / 150. - 1.).abs();
                voice.set(setting, value as f32 * up);
                voice.process(block);
            }
            assert!(
                out.iter().flatten().all(|x| x.is_finite() && x.abs() < 1.),
                "{setting:?}"
            );
            assert!(
                step(&out) < 3. * quiet,
                "{setting:?} clicks: {} {quiet}",
                step(&out)
            );
        }
    }
}

/// Echoes let in under a sounding note do not begin with an edge.
#[test]
fn space_raised_in_the_middle_of_a_note_has_no_edge() {
    let mut project = score();
    project.layers[0].space = 0.;
    project.layers[0].notes.truncate(1);
    project.layers[0].notes[0].key = 36;
    project.layers[0].notes[0].len = project.beats - project.layers[0].notes[0].beat;
    let bend = |x: &[[f32; 2]]| {
        x.windows(3)
            .fold(0f32, |m, w| m.max((w[2][0] - 2. * w[1][0] + w[0][0]).abs()))
    };
    let from = 24_000;
    let run = |space: Option<f32>| {
        let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
        let mut out = vec![[0.; 2]; voice.frames()];
        let (before, after) = out.split_at_mut(from);
        voice.process(before);
        if let Some(space) = space {
            voice.set(Setting::Field(Field::Space), space);
        }
        voice.process(after);
        out
    };
    let (dry, wet) = (run(None), run(Some(0.05)));
    // The echoes alone: what the change of level at once does is not the point.
    let echo = |out: &[[f32; 2]]| bend(&out[from + 200..]);
    assert!(wet != dry);
    assert!(
        echo(&wet) < 2. * echo(&dry),
        "{} against {}",
        echo(&wet),
        echo(&dry)
    );
}

#[test]
fn a_lane_keeps_its_control_and_nonsense_is_ignored() {
    let mut project = score();
    project.layers[0].lanes = serde_json::from_value(serde_json::json!([
        {"param":"tone","points":[{"beat":0,"value":0.3}]}
    ]))
    .unwrap();
    let expected = oracle(&project, "lead");
    let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
    voice.set(Setting::Lane(Param::Tone), 0.9);
    voice.set(Setting::Lane(Param::Drive), f32::NAN);
    let mut got = vec![[0.; 2]; voice.frames()];
    voice.process(&mut got);
    same(&expected, &got, "a written control");
}

#[test]
fn a_whole_layer_is_the_renderers_ducking_included() {
    let mut project = score();
    let mut key = project.layers[0].clone();
    key.id = "key".into();
    project.layers.push(key);
    same(
        &oracle(&project, "lead"),
        &layer(&project, "lead").unwrap(),
        "one layer",
    );
    project.layers[0].duck = Some(
        serde_json::from_value(
            serde_json::json!({"layer":"key","drop_db":12.0,"attack_ms":5.0,"release_ms":120.0}),
        )
        .unwrap(),
    );
    project.validate().unwrap();
    let (beat, frames) = grid(&project);
    let mut ducked = layer_audio(&project.layers[0], frames, beat, project.seed).0;
    let side = layer_audio(&project.layers[1], frames, beat, project.seed).0;
    crate::audio::duck(&mut ducked, &side, project.layers[0].duck.as_ref().unwrap());
    same(&ducked, &layer(&project, "lead").unwrap(), "a ducked layer");
    let quiet = layer(&project, "lead").unwrap();
    let mut other = project.layers[1].clone();
    other.id = "other".into();
    other.notes.iter_mut().for_each(|n| n.beat += 0.25);
    other.notes.retain(|n| n.beat + n.len <= project.beats);
    project.layers.push(other);
    for length_ms in [None, Some(70.)] {
        let duck = project.layers[0].duck.as_mut().unwrap();
        duck.also = vec!["other".into()];
        duck.length_ms = length_ms;
        project.validate().unwrap();
        let got = layer(&project, "lead").unwrap();
        assert!(got != quiet, "{length_ms:?}");
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("print");
        std::fs::create_dir(&out).unwrap();
        crate::audio::render(&project, &out).unwrap();
        let wav = std::fs::read(out.join("stems/lead.wav")).unwrap();
        let printed = wav[44..].as_chunks::<3>().0.iter();
        let printed = printed.map(|w| i32::from_le_bytes([0, w[0], w[1], w[2]]) >> 8);
        let words = got
            .iter()
            .flatten()
            .map(|x| (x * 8_388_608.).round() as i32);
        assert!(words.eq(printed), "{length_ms:?} differs from the print");
    }
    assert!(layer(&project, "nobody").is_err());
}

/// The score on this voice, with these fields in the layer's own objects.
fn sounding(voice: &str, extra: serde_json::Value) -> Project {
    let mut json = serde_json::to_value(score()).unwrap();
    let layer = &mut json["layers"][0];
    layer["voice"] = voice.into();
    layer["synth"] = serde_json::to_value(crate::model::Synth::for_voice(voice)).unwrap();
    for (key, value) in extra.as_object().unwrap() {
        match value.as_object() {
            Some(fields) if layer[key].is_object() => {
                for (field, value) in fields {
                    layer[key][field] = value.clone();
                }
            }
            _ => layer[key] = value.clone(),
        }
    }
    let project: Project = serde_json::from_value(json).unwrap();
    project.validate().unwrap();
    project
}

fn every_shape_matches(voice: &str) {
    let lane = |param: &str, from: f64, to: f64| {
        serde_json::json!({"lanes":[{"param":param,"points":[
            {"beat":0,"value":from,"curve":"smooth"},{"beat":5,"value":to}]}]})
    };
    let mut shapes = vec![
        serde_json::json!({"space":0.4}),
        serde_json::json!({"continuous":{"color":"pink","seed":7}}),
        serde_json::json!({"continuous":{"color":"brown","seed":7},"space":0.3,"notes":[]}),
        serde_json::json!({"synth":{"cutoff_hz":900,"resonance":0.9,"filter_mode":"band"}}),
        serde_json::json!({"synth":{"filter_mode":"high"},
            "performance":{"cutoff_tracking":0.5}}),
        serde_json::json!({"synth":{"lfo2_depth":0.8,"lfo2_hz":3.3,"lfo2_wave":"smooth_random",
            "lfo2_target":"pan"}}),
        serde_json::json!({"performance":{"mod_filter":0.6,"fm_index":1.2,"noise_level":0.4}}),
        serde_json::json!({"performance":{"mod_pitch_semitones":7,"mod_cutoff_octaves":2,
            "mod_resonance":0.5,"mod_level_db":-9,"mod_fm_index":1.1,"vel_cutoff_octaves":1,
            "vel_fm_index":0.5,"vel_mod_amount":0.5,"filter_octaves":1.5}}),
        serde_json::json!({"performance":{"legato":true,"glide_ms":60,"mod_cutoff_octaves":3},
            "synth":{"osc_wave":"pulse","lfo_wave":"sample_hold","lfo_depth":0.7}}),
        serde_json::json!({"performance":{"lfo_restart":true,"lfo_start":0.75},
            "synth":{"lfo_depth":0.8,"lfo_wave":"square"},
            "lanes":[{"param":"lfo_sync_beats","points":[
                {"beat":0,"value":0.5,"curve":"hold"},{"beat":2,"value":0.3333}]}]}),
        serde_json::json!({"synth":{"lfo_depth":0.8,"lfo_target":"filter"},
            "lanes":[{"param":"vowel_mix","points":[{"beat":0,"value":0.8}]},
                {"param":"vowel_sound","points":[{"beat":0,"value":0},{"beat":5,"value":1}]}]}),
        lane("crush", 0., 1.),
        lane("fold", 0., 1.),
        lane("hard_clip", 0., 1.),
        lane("color", 0., 1.),
        lane("pitch_semitones", -5., 7.),
        lane("noise_resonance", 0., 1.),
        serde_json::json!({"lanes":[
            {"param":"delay_send","points":[{"beat":0,"value":0.7}]},
            {"param":"delay_sync_beats","points":[{"beat":0,"value":0.75}]},
            {"param":"ping_pong","points":[{"beat":0,"value":1}]}]}),
    ];
    shapes[14]["continuous"] = serde_json::json!({"color":"white","seed":3});
    for wave in ["sine", "triangle", "square", "sample_hold", "smooth_random"] {
        for target in ["filter", "pitch", "level", "pan"] {
            shapes.push(
                serde_json::json!({"synth":{"lfo_wave":wave,"lfo_target":target,
                "lfo_depth":0.6,"lfo_hz":2.7}}),
            );
        }
    }
    for wave in ["saw", "pulse", "triangle", "sine"] {
        shapes.push(serde_json::json!({"synth":{"osc_wave":wave}}));
    }
    if voice != "round" {
        shapes.push(lane("pulse_width", 0.1, 0.9));
        shapes.push(serde_json::json!({"synth":{"pulse_width":0.2,
            "lfo_target":"pulse_width","lfo_depth":0.5}}));
    }
    for shape in shapes {
        let mut project = sounding(voice, shape.clone());
        project.bpm = 200.;
        project.beats = 6.;
        project.layers[0].notes.retain(|n| n.beat + n.len <= 6.);
        project.validate().unwrap();
        let expected = oracle(&project, "lead");
        assert!(
            expected.iter().flatten().any(|x| *x != 0.),
            "{voice} {shape} is silent"
        );
        let got = in_blocks(&project, "lead", &[128]);
        same(&expected, &got, &format!("{voice} {shape}"));
    }
}

// One test a voice, so that they run side by side.
#[test]
fn every_way_to_shape_round_matches_the_renderer() {
    every_shape_matches("round");
}

#[test]
fn every_way_to_shape_poly_matches_the_renderer() {
    every_shape_matches("poly");
}

#[test]
fn every_way_to_shape_velvet_matches_the_renderer() {
    every_shape_matches("velvet");
}

/// How far two buffers are apart at most.
fn apart(a: &[[f32; 2]], b: &[[f32; 2]]) -> f32 {
    assert_eq!(a.len(), b.len());
    let pairs = a.iter().flatten().zip(b.iter().flatten());
    pairs.fold(0f32, |m, (a, b)| m.max((a - b).abs()))
}

fn turned(project: &Project, setting: Setting, value: f32) -> Vec<[f32; 2]> {
    let mut voice = LayerVoice::prepare(project, "lead").unwrap();
    voice.set(setting, value);
    let mut out = vec![[0.; 2]; voice.frames()];
    voice.process(&mut out);
    out
}

/// An LFO that is at rest in the score can sway a pulse as soon as it is given
/// a depth, with the edge rounded by the speed it then has.
#[test]
fn a_resting_lfo_on_the_pulse_width_wakes_up_as_the_edited_score() {
    for voice in ["poly", "velvet"] {
        let of = |depth: f64| {
            sounding(
                voice,
                serde_json::json!({"synth":{"lfo_target":"pulse_width","lfo_hz":5,"lfo_depth":depth}}),
            )
        };
        let (rest, moving) = (of(0.), oracle(&of(0.9), "lead"));
        assert!(apart(&oracle(&rest, "lead"), &moving) > 1e-3);
        let got = turned(&rest, Setting::Lane(Param::LfoDepth), 0.9);
        assert!(
            apart(&moving, &got) < 2e-5,
            "{voice}: {}",
            apart(&moving, &got)
        );
    }
}

/// The score has no field for the pitch: a lane with one point is what sets it.
#[test]
fn pitch_is_a_setting_that_a_lane_with_one_point_keeps() {
    let bent = |voice: &str, st: f64| {
        sounding(
            voice,
            serde_json::json!({"lanes":[{"param":"pitch_semitones","points":[{"beat":0,"value":st}]}]}),
        )
    };
    for voice in ["round", "poly", "velvet"] {
        let plain = sounding(voice, serde_json::json!({}));
        let expected = oracle(&bent(voice, 7.), "lead");
        assert!(apart(&oracle(&plain, "lead"), &expected) > 1e-3);
        same(
            &expected,
            &turned(&plain, Setting::Lane(Param::PitchSemitones), 7.),
            "from no lane",
        );
        same(
            &expected,
            &turned(&bent(voice, -3.), Setting::Lane(Param::PitchSemitones), 7.),
            "from a lane",
        );
        let home = turned(&bent(voice, 7.), Setting::Lane(Param::PitchSemitones), 0.);
        same(
            &oracle(&bent(voice, 0.), "lead"),
            &home,
            "back at the written pitch",
        );
        // An LFO on the pitch goes around it.
        let with_lfo = |p: Project| {
            let mut p = p;
            let synth = p.layers[0].synth.as_mut().unwrap();
            synth.lfo_target = crate::model::Target::Pitch;
            synth.lfo_depth = 0.8;
            p
        };
        same(
            &oracle(&with_lfo(bent(voice, 7.)), "lead"),
            &turned(&with_lfo(plain), Setting::Lane(Param::PitchSemitones), 7.),
            "under an LFO",
        );
    }
    let moving = sounding(
        "round",
        serde_json::json!({"lanes":[{"param":"pitch_semitones","points":[
            {"beat":0,"value":0},{"beat":8,"value":5}]}]}),
    );
    same(
        &oracle(&moving, "lead"),
        &turned(&moving, Setting::Lane(Param::PitchSemitones), 7.),
        "a pitch the score moves",
    );
}

#[test]
fn the_filter_says_where_it_stands() {
    let read = |project: &Project, frames: usize| {
        let mut voice = LayerVoice::prepare(project, "lead").unwrap();
        assert!(voice.filter().is_none(), "before the first note");
        voice.process(&mut vec![[0.; 2]; frames]);
        voice.filter()
    };
    for voice in ["round", "poly", "velvet"] {
        // A set cutoff stands where it was set.
        let set = |synth: serde_json::Value| sounding(voice, serde_json::json!({"synth":synth}));
        let at = |project: &Project| read(project, 9_000).unwrap();
        let still = at(&set(serde_json::json!({"cutoff_hz":1000,"lfo_depth":0})));
        assert!(
            (still.hz - 1000.).abs() < 0.5 && still.lfo_octaves == 0.,
            "{voice} {still:?}"
        );
        // A triangle LFO is at its top a half cycle in: 1.65 octaves up. Beside
        // a second one that is as far down, they cancel.
        let hz = 0.5 * 48_000. / 8_999.;
        let up =
            serde_json::json!({"cutoff_hz":1000,"lfo_wave":"triangle","lfo_hz":hz,"lfo_depth":1});
        let top = at(&set(up.clone()));
        assert!((top.lfo_octaves - 1.65).abs() < 1e-3, "{voice} {top:?}");
        assert!(
            (top.hz - 1000. * 1.65f32.exp2()).abs() < 5.,
            "{voice} {top:?}"
        );
        let mut both = up;
        for (key, value) in [
            ("lfo2_wave", "triangle".into()),
            ("lfo2_hz", hz.into()),
            ("lfo2_depth", 1.0.into()),
            ("lfo2_target", "pitch".into()),
        ] {
            let value: serde_json::Value = value;
            both[key] = value;
        }
        let beside = at(&set(both));
        assert!(
            (beside.lfo_octaves - 1.65).abs() < 1e-3,
            "{voice} {beside:?}"
        );
        // The voice's own cutoff follows the tone.
        let toned = |tone: f64| at(&sounding(voice, serde_json::json!({"tone":tone}))).hz;
        assert!(toned(0.9) > 1.3 * toned(0.1), "{voice}");
        // The limits of the filter are the limits of what is said.
        let wide = at(&set(
            serde_json::json!({"cutoff_hz":16000,"lfo_wave":"triangle",
            "lfo_hz":hz,"lfo_depth":1}),
        ));
        assert_eq!(wide.hz, 16_000.);
    }
    // Nothing sounds in the tail.
    let project = score();
    let frames = LayerVoice::prepare(&project, "lead").unwrap().frames();
    assert!(read(&project, frames).is_none());
}

/// Asking changes nothing.
#[test]
fn a_filter_that_is_read_sounds_the_same() {
    let project = velvet();
    let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
    let mut out = vec![[0.; 2]; voice.frames()];
    for block in out.chunks_mut(100) {
        voice.process(block);
        voice.filter();
    }
    same(&oracle(&project, "lead"), &out, "read");
}

/// The score on a voice that has no synth, with these fields in the layer.
fn struck(voice: &str, extra: serde_json::Value) -> Project {
    let mut json = serde_json::to_value(score()).unwrap();
    let layer = &mut json["layers"][0];
    layer["voice"] = voice.into();
    // Written out of order: the renderer still sums them as written.
    layer["notes"].as_array_mut().unwrap().rotate_left(5);
    layer["automation"] = serde_json::json!([{"beat":0,"value":0.1},{"beat":20,"value":0.9}]);
    for (key, value) in extra.as_object().unwrap() {
        layer[key] = value.clone();
    }
    let project: Project = serde_json::from_value(json).unwrap();
    project.validate().unwrap();
    project
}

fn drum(sweep: f64) -> serde_json::Value {
    serde_json::json!({"noise":0.6,"strike":0.7,"damping":0.3,"decay_ms":350,
        "tune_semitones":-5,"body":0.8,"sweep_semitones":sweep,"sweep_ms":40})
}

const CLASSIC: [&str; 7] = ["kick", "snare", "hat", "bass", "pad", "lead", "pluck"];
const KIT: [&str; 3] = ["thump", "rim", "tick"];

#[test]
fn drums_and_classic_voices_match_the_renderer() {
    let bank = serde_json::json!([{"frequency_hz":180,"amplitude":0.8,"decay_ms":900},
        {"frequency_hz":4100,"amplitude":0.4,"decay_ms":3000}]);
    let mut cases = vec![];
    for voice in CLASSIC.into_iter().chain(KIT) {
        cases.push((voice, serde_json::json!({})));
        cases.push((voice, serde_json::json!({"space":0.5,"tone":0.9})));
        cases.push((
            voice,
            serde_json::json!({"lanes":[{"param":"gain","points":[
            {"beat":0,"value":0.2},{"beat":20,"value":0.7}]}]}),
        ));
    }
    for voice in KIT {
        cases.push((voice, serde_json::json!({"drum":drum(24.)})));
        cases.push((
            voice,
            serde_json::json!({"drum":drum(0.),"resonators":bank}),
        ));
        cases.push((
            voice,
            serde_json::json!({"drum":drum(-12.),"resonators":bank,"resonator_key":60}),
        ));
        let mut dry = drum(12.);
        dry["noise"] = 0.into();
        cases.push((voice, serde_json::json!({"drum":dry,"resonators":bank})));
        let lane = |param: &str, from: f64, to: f64| serde_json::json!({"param":param,"points":[{"beat":0,"value":from},{"beat":20,"value":to}]});
        cases.push((
            voice,
            serde_json::json!({"drum":drum(7.),"lanes":[
            lane("strike", 0., 1.), lane("damping", 1., 0.), lane("noise", 0., 1.),
            lane("body", 0.2, 1.), lane("decay_ms", 60., 500.), lane("tune_semitones", -7., 7.)]}),
        ));
    }
    for (voice, extra) in cases {
        let project = struck(voice, extra.clone());
        let expected = oracle(&project, "lead");
        assert!(
            expected.iter().flatten().any(|x| *x != 0.),
            "{voice} {extra} is silent"
        );
        for sizes in [vec![128], irregular(0x5EED_0007)] {
            let got = in_blocks(&project, "lead", &sizes);
            same(&expected, &got, &format!("{voice} {extra}"));
        }
    }
}

#[test]
fn a_struck_voice_has_the_tone_and_the_space_to_turn() {
    for voice in CLASSIC.into_iter().chain(KIT) {
        let project = struck(voice, serde_json::json!({}));
        for (setting, value) in TURNS {
            let got = turned(&project, setting, value as f32);
            let expected = match setting {
                Setting::Lane(Param::Tone) | Setting::Field(Field::Space) => {
                    oracle(&with(&project, setting, value), "lead")
                }
                _ => oracle(&project, "lead"),
            };
            let far = apart(&expected, &got);
            assert!(far < 1e-6, "{voice} {setting:?}: {far}");
        }
        assert!(
            LayerVoice::prepare(&project, "lead")
                .unwrap()
                .filter()
                .is_none()
        );
    }
}

/// Three and more notes at once, written out of order: the sum is the
/// renderer's, which adds them as they are written.
#[test]
fn overlapping_notes_out_of_order_are_summed_as_written() {
    for voice in ["round", "poly", "velvet"] {
        let mut project = sounding(voice, serde_json::json!({"synth":{"release_ms":3000}}));
        let in_order = oracle(&project, "lead");
        project.layers[0].notes.rotate_left(5);
        let expected = oracle(&project, "lead");
        assert!(expected != in_order, "{voice}: the order says nothing here");
        let got = in_blocks(&project, "lead", &[128]);
        same(&expected, &got, voice);
    }
}

/// `stable` strikes a key alike wherever it stands.
#[test]
fn stable_strikes_match_the_renderer() {
    for voice in ["snare", "hat", "thump", "rim", "tick"] {
        let free = struck(voice, serde_json::json!({}));
        let project = struck(voice, serde_json::json!({"performance":{"stable":true}}));
        let expected = oracle(&project, "lead");
        assert!(expected != oracle(&free, "lead"), "{voice} is always alike");
        same(&expected, &in_blocks(&project, "lead", &[128]), voice);
    }
}

/// One point, because a gesture that moves writes its control in every frame.
#[test]
fn a_gesture_keeps_the_controls_it_writes() {
    let project = sounding(
        "round",
        serde_json::json!({"gestures":[{"id":"swell",
            "points":[{"beat":0,"value":0.5}],
            "links":[{"param":"tone","from":0.2,"to":0.6},
                {"param":"cutoff_hz","from":500,"to":3000}]}]}),
    );
    let expected = oracle(&project, "lead");
    for (setting, value) in [
        (Setting::Lane(Param::Tone), 0.9),
        (Setting::Lane(Param::CutoffHz), 9000.),
    ] {
        let got = turned(&project, setting, value);
        same(&expected, &got, &format!("{setting:?}"));
    }
    assert!(turned(&project, Setting::Lane(Param::Drive), 0.9) != expected);
}

/// The score with one note on this voice, held for its first two beats.
fn one_note(voice: &str, key: u8) -> Project {
    let mut project = sounding(voice, serde_json::json!({"space":0}));
    let layer = &mut project.layers[0];
    layer.notes.truncate(1);
    layer.notes[0].key = key;
    layer.notes[0].len = 2.;
    project
}

/// The whole layer, with a setting changed after `from` frames.
fn turned_at(project: &Project, from: usize, setting: Setting, value: f32) -> Vec<[f32; 2]> {
    let mut voice = LayerVoice::prepare(project, "lead").unwrap();
    let mut out = vec![[0.; 2]; voice.frames()];
    let (before, after) = out.split_at_mut(from);
    voice.process(before);
    voice.set(setting, value);
    voice.process(after);
    out
}

/// A held note has not used its release yet, so it rings as the edited score.
#[test]
fn a_release_changed_under_a_note_changes_how_long_it_rings() {
    for voice in ["round", "poly", "velvet"] {
        let project = with(&one_note(voice, 60), Setting::Field(Field::ReleaseMs), 300.);
        for release in [50., 2000.] {
            let expected = oracle(
                &with(&project, Setting::Field(Field::ReleaseMs), release),
                "lead",
            );
            assert!(apart(&oracle(&project, "lead"), &expected) > 1e-3);
            let got = turned_at(
                &project,
                24_000,
                Setting::Field(Field::ReleaseMs),
                release as f32,
            );
            let far = apart(&expected, &got);
            assert!(far < 2e-5, "{voice} {release}: {far}");
        }
    }
}

/// The chorus has listened to the note all along: it is heard before the
/// shortest of its delays, 552 frames, has passed.
#[test]
fn a_chorus_raised_under_a_note_already_knows_it() {
    let project = one_note("poly", 60);
    let from = 24_000;
    let (dry, wet) = (
        oracle(&project, "lead"),
        turned_at(&project, from, Setting::Field(Field::Space), 0.6),
    );
    same(&dry[..from], &wet[..from], "until then");
    let soon = from..from + 540;
    assert!(apart(&dry[soon.clone()], &wet[soon]) > 1e-3);
}

/// And it comes in gently, each time it is raised from nothing.
#[test]
fn a_chorus_raised_under_a_note_has_no_edge() {
    let project = one_note("poly", 36);
    let bend = |x: &[[f32; 2]]| {
        x.windows(3)
            .flat_map(|w| [0, 1].map(|ch| (w[2][ch] - 2. * w[1][ch] + w[0][ch]).abs()))
            .fold(0f32, f32::max)
    };
    let dry = oracle(&project, "lead");
    let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
    let mut out = vec![[0.; 2]; voice.frames()];
    voice.process(&mut out[..20_000]);
    // The echoes of the first time begin after 1301 frames, so all is over by then.
    for (from, to) in [(20_000, 20_600), (20_700, 21_300)] {
        voice.set(Setting::Field(Field::Space), 1.);
        voice.process(&mut out[from..to]);
        let near = from - 50..to;
        let (dry, wet) = (bend(&dry[near.clone()]), bend(&out[near]));
        assert!(wet < 2. * dry, "at {from}: {wet} against {dry}");
        voice.set(Setting::Field(Field::Space), 0.);
        voice.process(&mut out[to..to + 100]);
    }
}

/// The newest is the one that began last, wherever it is written.
#[test]
fn the_filter_is_that_of_the_newest_note() {
    let of = |notes: serde_json::Value| {
        let project = sounding(
            "round",
            serde_json::json!({"notes":notes,"synth":{"cutoff_hz":1000,"lfo_depth":0},
                "performance":{"cutoff_tracking":1}}),
        );
        let mut voice = LayerVoice::prepare(&project, "lead").unwrap();
        voice.process(&mut vec![[0.; 2]; 40_000]);
        voice.filter().unwrap().hz
    };
    let low = serde_json::json!({"beat":0,"len":8,"key":48,"vel":60});
    let high = serde_json::json!({"beat":1,"len":7,"key":72,"vel":60});
    for notes in [[&low, &high], [&high, &low]] {
        let hz = of(serde_json::json!(notes));
        assert!((hz - 2000.).abs() < 1., "{hz}");
    }
}

/// What a player that starts in the middle of a song relies on.
#[test]
fn a_copy_goes_on_exactly_like_the_original() {
    let mut projects = vec![score(), velvet(), poly()];
    for voice in ["round", "velvet", "poly"] {
        projects.push(sounding(voice, serde_json::json!({"space": 0.4})));
    }
    for voice in ["thump", "rim", "tick", "pluck"] {
        projects.push(struck(voice, serde_json::json!({"space": 0.4})));
    }
    for project in projects {
        let id = project.layers[0].id.clone();
        let mut voice = LayerVoice::prepare(&project, &id).expect("it prepares");
        let whole = in_blocks(&project, &id, &[256]);
        // While notes sound, and away from the edges of blocks.
        let from = whole.len() / 3 + 77;
        let mut before = vec![[0f32; 2]; from];
        assert_eq!(voice.process(&mut before), from);
        let mut copy = voice.clone();
        let rest = |v: &mut LayerVoice| {
            let mut out = vec![[0f32; 2]; whole.len() - from];
            assert_eq!(v.process(&mut out), out.len());
            out
        };
        // The original first: a copy that shared anything would notice.
        let (first, second) = (rest(&mut voice), rest(&mut copy));
        same(&whole[from..], &first, "the original after it was copied");
        same(&whole[from..], &second, "the copy");
    }
}

const VOICES: [&str; 13] = [
    "round", "poly", "velvet", "thump", "rim", "tick", "kick", "snare", "hat", "bass", "pad",
    "lead", "pluck",
];

/// Three notes in half a second: overlapping, joined and apart.
fn brief(voice: &str, extra: serde_json::Value) -> Project {
    let mut json = serde_json::to_value(struck(voice, extra)).unwrap();
    json["bpm"] = 240.into();
    json["beats"] = 4.into();
    let layer = &mut json["layers"][0];
    layer["automation"] = json!([{"beat": 0, "value": 0.1}, {"beat": 3, "value": 0.7}]);
    layer["notes"] = json!([
        {"beat": 0.7, "len": 0.8, "key": 64, "vel": 60},
        {"beat": 0, "len": 1, "key": 52, "vel": 50},
        {"beat": 1.9, "len": 0.2, "key": 57, "vel": 40},
    ]);
    serde_json::from_value(json).unwrap()
}

/// A part with everything in use that a hand can only turn when it is there.
fn full(voice: &str) -> Project {
    // Two are much quieter than the rest.
    let gain = if ["lead", "pad"].contains(&voice) {
        1.
    } else {
        0.2
    };
    let mut extra = json!({"space": 0.2, "gain": gain});
    if ["round", "poly", "velvet"].contains(&voice) {
        extra["performance"] = json!({"legato": true, "lfo_restart": true});
        extra["continuous"] = json!({"color": "white", "seed": 1});
    }
    let mut project = brief(voice, extra);
    let lane = |p| Setting::Lane(p);
    let field = |f| Setting::Field(f);
    for (setting, value) in [
        (lane(Param::DelaySend), 0.4),
        (lane(Param::DelayMs), 130.),
        (lane(Param::RoomSend), 0.4),
        (lane(Param::ChorusSend), 0.4),
        (lane(Param::EqDb), 6.),
        (lane(Param::HighPassHz), 60.),
        (lane(Param::VowelMix), 0.3),
        (lane(Param::CompMix), 0.7),
        (lane(Param::ThresholdDb), -40.),
        (lane(Param::LfoDepth), 0.3),
        (lane(Param::AmDepth), 0.3),
        (lane(Param::CutoffHz), 900.),
        (field(Field::Lfo2Depth), 0.3),
        (field(Field::Sustain), 0.6),
        (field(Field::FilterOctaves), 1.),
        (field(Field::ModCutoffOctaves), 1.),
        (field(Field::NoiseLevel), 0.3),
        (field(Field::SweepSemitones), 5.),
        (field(Field::GlideMs), 40.),
        (field(Field::GearNum), 3.),
        (field(Field::GearDen), 2.),
        (field(Field::GearMix), 0.3),
        (lane(Param::Noise), 0.4),
        (lane(Param::NoiseLowpassHz), 5000.),
    ] {
        if setting.fits(&project.layers[0]) {
            project = with(&project, setting, value);
        }
    }
    project.validate().unwrap();
    project
}

/// The first three quarters of a second, with a setting held from the start.
/// That a score played like this is the score rendered is shown above.
fn opening(project: &Project, held: Option<(Setting, f64)>) -> Vec<[f32; 2]> {
    let mut part = LayerVoice::prepare(project, "lead").unwrap();
    if let Some((setting, value)) = held {
        part.set(setting, value as f32);
    }
    let mut out = vec![[0.; 2]; 36_000];
    part.process(&mut out);
    out
}

/// Somewhere else than where it is.
fn elsewhere(setting: Setting) -> f64 {
    let (min, max) = setting.limits();
    match setting {
        // As far as it goes it is as loud as a siren, or ten seconds long.
        Setting::Lane(Param::DelayMs) => 210.,
        Setting::Lane(Param::DelaySyncBeats) => 0.25,
        Setting::Lane(Param::PassResonance) => 0.4,
        // The rule below lands next to where these start.
        Setting::Lane(Param::RoomDecay) => 0.4,
        Setting::Lane(Param::DelayHz) => 800.,
        Setting::Lane(Param::CompMix) => 0.2,
        _ if min > 0. && max / min > 20. => min * (max / min).powf(0.6),
        _ => min + (max - min) * 0.7,
    }
}

/// Echo, room and chorus can be turned, but not put in.
fn needs_a_line(setting: Setting) -> bool {
    use crate::switches::Effect::{Chorus, Delay, Room};
    matches!(setting.effect(), Some(Delay | Room | Chorus))
}

/// What is heard while a knob is turned is what the score renders with it.
#[test]
fn every_setting_of_every_voice_held_from_the_start_is_the_edited_score() {
    std::thread::scope(|s| {
        for voice in VOICES {
            s.spawn(move || {
                let mut off = full(voice);
                off.layers[0].off = crate::switches::Effect::ALL.to_vec();
                let projects = [brief(voice, json!({})), full(voice), off];
                let still = [0, 1, 2].map(|i| opening(&projects[i], None));
                for setting in Setting::all().filter(|s| s.fits(&projects[1].layers[0])) {
                    let (id, value) = (setting.id(), elsewhere(setting));
                    let mut heard = false;
                    for (i, project) in projects.iter().enumerate() {
                        let there = setting.fits(&project.layers[0]);
                        if !there || needs_a_line(setting) && i == 0 {
                            continue;
                        }
                        let edited = with(project, setting, value);
                        edited.validate().unwrap();
                        let expected = opening(&edited, None);
                        let far = apart(&expected, &opening(project, Some((setting, value))));
                        assert!(far < 3e-5, "{id} on {voice}, score {i}: {far}");
                        heard |= apart(&expected, &still[i]) > 1e-4;
                    }
                    assert!(heard, "{id} on {voice} says nothing");
                }
            });
        }
    });
}

/// Every 5 ms, the sharpest corner in them: what a click is made of.
fn corners(x: &[[f32; 2]]) -> Vec<f32> {
    let corner = |w: &[[f32; 2]]| {
        let bend = |c: usize| (w[2][c] - 2. * w[1][c] + w[0][c]).abs();
        bend(0).max(bend(1))
    };
    let all: Vec<f32> = x.windows(3).map(corner).collect();
    let top = |w: &[f32]| w.iter().copied().fold(0., f32::max);
    all.chunks(240).map(top).collect()
}

/// How much sharper `got` is anywhere than the sharpest of the others within
/// 30 ms; far below all of their corners nothing counts.
fn sharper(got: &[[f32; 2]], others: &[Vec<[f32; 2]>]) -> f32 {
    let others: Vec<Vec<f32>> = others.iter().map(|x| corners(x)).collect();
    let floor = others.iter().flatten().copied().fold(0., f32::max) * 0.05;
    let got = corners(got).into_iter().enumerate();
    got.map(|(i, x)| {
        let near = |o: &Vec<f32>| {
            let near = &o[i.saturating_sub(6)..(i + 7).min(o.len())];
            near.iter().copied().fold(floor, f32::max)
        };
        x / others.iter().map(near).fold(0., f32::max)
    })
    .fold(0., f32::max)
}

/// Turned up and down in 200 ms while it sounds: it is nowhere much sharper than
/// the scores it goes between.
#[test]
fn every_setting_of_every_voice_can_be_swept_without_a_click() {
    std::thread::scope(|s| {
        for (voice, plain) in [
            ("round", false),
            ("poly", false),
            ("velvet", false),
            ("thump", false),
            ("snare", false),
            // What wakes under a note when it is turned.
            ("round", true),
            ("poly", true),
            ("velvet", true),
        ] {
            s.spawn(move || {
                let project = if plain {
                    brief(voice, json!({}))
                } else {
                    full(voice)
                };
                for setting in Setting::all().filter(|s| !(plain && needs_a_line(*s))) {
                    // Its number is given by the field of the same name.
                    let line = setting == Setting::Lane(Param::FmIndex);
                    let read = setting.read(&project.layers[0]);
                    let fits = setting.fits(&project.layers[0]);
                    let Some(from) = read.or((line && fits).then_some(0.)) else {
                        continue;
                    };
                    let to = elsewhere(setting);
                    let there = |share: f64| with(&project, setting, from + (to - from) * share);
                    let mut others = vec![opening(&project, None)];
                    others.extend([0.25, 0.5, 0.75, 1.].map(|x| opening(&there(x), None)));
                    let mut part = LayerVoice::prepare(&project, "lead").unwrap();
                    let mut out = vec![[0.; 2]; 36_000];
                    // A plain tone shows the steps of the turning itself: none there.
                    let turn = if plain { 1 } else { 32 };
                    for (n, block) in out.chunks_mut(turn).enumerate() {
                        let n = n * turn;
                        let mut up = f64::from(1. - ((n % 9600) as f32 / 4800. - 1.).abs());
                        if setting.jumps() {
                            up = up.round();
                        }
                        part.set(setting, (from + (to - from) * up) as f32);
                        part.process(block);
                    }
                    assert!(out.iter().flatten().all(|x| x.is_finite()));
                    let got = sharper(&out, &others);
                    let id = setting.id();
                    assert!(got < 1.3, "{id} on {voice}, plain {plain}: {got} times");
                }
            });
        }
    });
}

/// A line shifted by a hand is the score with all its points shifted.
#[test]
fn a_shifted_line_is_the_edited_score() {
    let line = |param: &str, points: [f64; 3]| {
        let at = |beat: f64, value: f64| json!({"beat": beat, "value": value});
        json!([{"param": param, "points": [at(0., points[0]), at(6., points[1]), at(14., points[2])]}])
    };
    for (voice, param, points, by, times) in [
        ("round", Param::CutoffHz, [400., 2000., 800.], 1.5, true),
        ("poly", Param::Tone, [0.2, 0.6, 0.4], 0.2, false),
        ("velvet", Param::PulseWidth, [0.3, 0.5, 0.4], 0.1, false),
        ("thump", Param::TuneSemitones, [-4., 3., 0.], 2., false),
        ("kick", Param::EqDb, [-6., 3., 0.], 4., false),
        ("snare", Param::DelaySend, [0.2, 0.5, 0.1], 0.3, false),
        ("hat", Param::Gain, [0.2, 0.4, 0.3], 1.5, true),
    ] {
        // As a score file is read: with its synth.
        let of = |points| {
            let mut extra = json!({"lanes": line(param.id(), points)});
            if let Some(synth) = crate::model::Synth::for_voice(voice) {
                extra["synth"] = serde_json::to_value(synth).unwrap();
            }
            struck(voice, extra)
        };
        let project = of(points);
        let there = points.map(|v| if times { v * by } else { v + by });
        let edited = of(there);
        let expected = oracle(&edited, "lead");
        let mut part = LayerVoice::prepare(&project, "lead").unwrap();
        let mut out = vec![[0.; 2]; part.frames()];
        part.set(Setting::Lane(param), there[0] as f32);
        part.shift(param, by as f32, times);
        part.process(&mut out);
        let far = apart(&expected, &out);
        assert!(far < 3e-5, "{param:?} on {voice}: {far}");
        let heard = apart(&expected, &oracle(&project, "lead"));
        assert!(heard > 1e-3, "{param:?} on {voice} says nothing: {heard}");
        // Let go, it is the score again, to the bit.
        let mut part = LayerVoice::prepare(&project, "lead").unwrap();
        part.shift(param, by as f32, times);
        part.shift(param, if times { 1. } else { 0. }, times);
        part.process(&mut out);
        same(&oracle(&project, "lead"), &out, "let go");
    }
}

/// Of two names for one thing, the one that is heard has the number.
#[test]
fn one_of_two_names_is_read() {
    let project = full("poly");
    let read = |p: &Project, s: Setting| s.read(&p.layers[0]);
    let fm = [
        Setting::Lane(Param::FmIndex),
        Setting::Field(Field::FmIndex),
    ];
    assert_eq!(fm.map(|s| read(&project, s)), [None, Some(0.)]);
    let line = with(&project, fm[0], 0.7);
    assert_eq!(fm.map(|s| read(&line, s)), [Some(0.7), None]);
    for (beats, other) in [
        (Param::LfoSyncBeats, Param::LfoHz),
        (Param::DelaySyncBeats, Param::DelayMs),
    ] {
        let (beats, other) = (Setting::Lane(beats), Setting::Lane(other));
        assert_eq!(read(&project, beats), Some(0.));
        assert!(read(&project, other).is_some());
        let synced = with(&project, beats, 0.5);
        assert_eq!([beats, other].map(|s| read(&synced, s)), [Some(0.5), None]);
    }
}

/// Written into a layer it is what an edit makes of the file.
#[test]
fn a_setting_written_into_a_layer_is_the_edited_score() {
    let text = |p: &Project| serde_json::to_value(p).unwrap();
    for voice in VOICES {
        for project in [brief(voice, json!({})), full(voice)] {
            for setting in Setting::all().filter(|s| s.fits(&project.layers[0])) {
                let value = elsewhere(setting);
                let mut written = project.clone();
                setting.write(&mut written.layers[0], value);
                written.validate().unwrap();
                let edited = with(&project, setting, value);
                assert_eq!(text(&written), text(&edited), "{setting:?} on {voice}");
            }
        }
    }
}

#[test]
fn what_cannot_be_written_into_a_layer_is_left_alone() {
    let send = Setting::Lane(Param::DelaySend);
    let point = |beat: f64, value: f64| json!({"beat": beat, "value": value});
    let moved = json!([{"param": "delay_send", "points": [point(0., 0.1), point(2., 0.5)]}]);
    let moved = brief("poly", json!({"lanes": moved}));
    for (project, setting, value) in [
        (&moved, send, 0.9),
        (&moved, Setting::Lane(Param::CutoffHz), f64::NAN),
        (&moved, Setting::Lane(Param::Strike), 0.5),
        (&moved, Setting::Field(Field::DuckDropDb), 6.),
    ] {
        let mut written = project.clone();
        setting.write(&mut written.layers[0], value);
        let [a, b] = [&written, project].map(|p| serde_json::to_value(p).unwrap());
        assert_eq!(a, b, "{setting:?}");
    }
    // From a gesture that stays put a lane takes it over, and no more than that.
    let link = |param: &str| json!({"param": param, "from": 0, "to": 1});
    for (links, left) in [
        (json!([link("delay_send")]), 0),
        (json!([link("delay_send"), link("room_send")]), 1),
    ] {
        let gesture = json!([{"id": "hand", "points": [point(0., 0.5)], "links": links}]);
        let mut held = brief("poly", json!({"gestures": gesture}));
        assert_eq!(send.read(&held.layers[0]), Some(0.5));
        send.write(&mut held.layers[0], 7.);
        held.validate().unwrap();
        assert_eq!(send.read(&held.layers[0]), Some(send.limits().1));
        assert_eq!(held.layers[0].gestures.len(), left);
    }
}

/// Wherever a hand stops, the score it leaves can be opened again.
#[test]
fn no_value_of_a_setting_writes_a_score_that_is_refused() {
    for voice in VOICES {
        for project in [brief(voice, json!({})), full(voice)] {
            for setting in Setting::all() {
                let (min, max) = setting.limits();
                for n in -1..=41 {
                    // Close to the lower end, too, where some have a gap.
                    let share = f64::from(n) / 40.;
                    let value = min + (max - min) * share * share.abs();
                    let mut written = project.clone();
                    setting.write(&mut written.layers[0], value);
                    let refused = written.validate();
                    assert!(refused.is_ok(), "{setting:?} at {value}: {refused:?}");
                }
            }
        }
    }
    let mut layer = brief("poly", json!({})).layers.remove(0);
    let bass = Setting::Field(Field::BassMonoHz);
    for (hand, score) in [(19., 0.), (20., 40.), (39.9, 40.), (40., 40.), (41., 41.)] {
        bass.write(&mut layer, hand);
        assert_eq!(bass.read(&layer), Some(score));
    }
}

/// A gesture that holds the beats does so wherever its link starts.
#[test]
fn a_gesture_from_zero_can_hold_the_beats() {
    let reads = |points: serde_json::Value| {
        let link = json!([{"param": "lfo_sync_beats", "from": 0, "to": 1}]);
        let gesture = json!([{"id": "hand", "points": points, "links": link}]);
        let layer = &brief("poly", json!({"gestures": gesture})).layers[0];
        [Param::LfoSyncBeats, Param::LfoHz].map(|p| Setting::Lane(p).read(layer))
    };
    assert_eq!(reads(json!([{"beat": 0, "value": 0.5}])), [Some(0.5), None]);
    // Where it reaches zero the rate in Hz is heard.
    let [beats, hz] = reads(json!([{"beat": 0, "value": 0.5}, {"beat": 2, "value": 0}]));
    assert!(beats.is_none() && hz.is_some());
    let [beats, hz] = reads(json!([{"beat": 0, "value": 0}]));
    assert!(beats == Some(0.) && hz.is_some());
}
