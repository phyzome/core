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

use super::LayerVoice;
use crate::audio::{grid, layer_audio};
use crate::model::Project;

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

    let mut other_voice = score();
    other_voice.layers[0].voice = "pad".into();
    assert!(refusal(&other_voice, "lead").contains("round and velvet"));

    let mut muted = score();
    muted.layers[0].mute = true;
    assert!(refusal(&muted, "lead").contains("makes no sound"));

    let mut bedded = score();
    bedded.layers[0].continuous =
        Some(serde_json::from_str(r#"{"color": "pink", "seed": 1}"#).expect("a bed parses"));
    let why = refusal(&bedded, "lead");
    assert!(why.contains("continuous bed"), "unexpected refusal: {why}");

    // Voice processing cannot be reached: the score validator allows it only on
    // an `audio` layer, which this module refuses for its voice anyway. The
    // direct check in `prepare` is there in case that rule is ever relaxed; the
    // validator's own message is what a person sees today.
    let mut processed = score();
    processed.layers[0].voice_processing =
        Some(serde_json::from_str(r#"{"de_ess_db": 3.0}"#).expect("voice processing parses"));
    let why = refusal(&processed, "lead");
    assert!(
        why.contains("voice_processing requires voice audio"),
        "unexpected refusal: {why}"
    );

    // Ducking is sampled from another layer's signal, which a single-layer
    // block driver cannot see. This refusal is reachable, unlike the two above.
    let mut ducked = score();
    let mut other = ducked.layers[0].clone();
    other.id = "other".into();
    other.duck = None;
    ducked.layers.push(other);
    ducked.layers[0].duck = Some(
        serde_json::from_str(
            r#"{"layer": "other", "drop_db": 6.0, "attack_ms": 20.0, "release_ms": 180.0}"#,
        )
        .expect("a duck parses"),
    );
    let why = refusal(&ducked, "lead");
    assert!(
        why.contains("ducked by another layer"),
        "unexpected refusal: {why}"
    );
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
