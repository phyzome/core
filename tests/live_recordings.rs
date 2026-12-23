//! One part of a score with recordings, computed in memory from the project's
//! text and the folder beside it, against the stem the CLI renders.
mod common;

use phyzome::audio::live;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str]) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

// A second of two quiet, slightly different sawtooth channels.
fn recording() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(288_036_u32.to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    wav.extend(48_000_u32.to_le_bytes());
    wav.extend(288_000_u32.to_le_bytes());
    wav.extend(b"\x06\0\x18\0data");
    wav.extend(288_000_u32.to_le_bytes());
    for i in 0_i32..48_000 {
        for word in [(i % 200 - 100) * 20_000, (i % 150 - 75) * 15_000] {
            wav.extend_from_slice(&word.to_le_bytes()[..3]);
        }
    }
    wav
}

#[test]
fn a_recorded_part_and_one_it_ducks_are_their_stems() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let layer = |id: &str, voice: &str, notes: Value| {
        json!({"id":id,"voice":voice,"gain":0.3,"pan":0,"space":0,"tone":0.5,"mute":false,
            "notes":notes,"automation":[]})
    };
    let score = json!({"version":1,"title":"Tape","bpm":120,"beats":4,"seed":17,"layers":[
        layer("tape", "audio", json!([])),
        layer("under", "round", json!([{"beat":0,"len":4,"key":40,"vel":90}])),
    ]});
    fs::write(dir.join("song.json"), score.to_string()).unwrap();
    fs::write(dir.join("one.wav"), recording()).unwrap();
    let imported = cli(dir, &["audio", "import", "song.json", "one.wav"]);
    let clip = json!({"source":imported["source"],"converted":imported["converted"],
        "start":0.5,"to":0.8,"speed":0.75,"fade_in":0.01});
    let edits = json!([
        {"op":"clip","layer":"tape","change":{"action":"add","clip":clip}},
        {"op":"duck","layer":"under","settings":{"layer":"tape","drop_db":12,"attack_ms":5,"release_ms":120}},
    ]);
    cli(dir, &["edit", "song.json", &edits.to_string()]);
    cli(dir, &["render", "song.json", "print"]);

    let path = dir.join("song.json");
    let mut project: phyzome::model::Project =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for id in ["tape", "under"] {
        let why = live::layer(&project, id).unwrap_err();
        assert!(
            why.contains("recordings of layer tape are not loaded"),
            "{why}"
        );
    }
    live::load_recordings(&mut project, &path).unwrap();
    for id in ["tape", "under"] {
        let stem = fs::read(dir.join(format!("print/stems/{id}.wav"))).unwrap();
        let words: Vec<i32> = stem[44..]
            .chunks(3)
            .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
            .collect();
        let part = live::layer(&project, id).unwrap();
        assert!(words.iter().any(|w| *w != 0), "{id} is silent");
        let got: Vec<i32> = part
            .iter()
            .flatten()
            .map(|x| (x * 8_388_608.).round() as i32)
            .collect();
        assert!(got == words, "{id} is not its stem");
    }
    // Together in a group they are the group's stem, in blocks as well.
    let edits = json!([
        {"op":"add_layer","id":"bus","voice":"group"},
        {"op":"group","layers":["tape","under"],"group":"bus"},
        {"op":"lane","layer":"bus","lane":{"param":"color","points":[{"beat":0,"value":0.5}]}},
        {"op":"lane","layer":"bus","lane":{"param":"low_pass_hz","points":[{"beat":0,"value":900}]}},
    ]);
    cli(dir, &["edit", "song.json", &edits.to_string()]);
    cli(dir, &["render", "song.json", "together"]);
    project = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert!(live::layer(&project, "bus").is_err());
    live::load_recordings(&mut project, &path).unwrap();
    let stem = fs::read(dir.join("together/stems/bus.wav")).unwrap();
    let words = stem[44..]
        .chunks(3)
        .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8);
    let bus = live::layer(&project, "bus").unwrap();
    let got = bus
        .iter()
        .flatten()
        .map(|x| (x * 8_388_608.).round() as i32);
    assert!(got.eq(words));
    let mut voice = live::LayerVoice::prepare(&project, "bus").unwrap();
    let mut blocks = vec![[0.; 2]; voice.frames()];
    blocks.chunks_mut(128).for_each(|b| _ = voice.process(b));
    assert!(blocks == bus, "the group in blocks is another");
    let refused = live::LayerVoice::prepare(&project, "under").err().unwrap();
    assert!(refused.contains("through the group bus"), "{refused}");
    // A name that is no hash never becomes a path.
    let mut strange = project.clone();
    strange.layers[0].clips[0].source = "../song".into();
    let why = live::load_recordings(&mut strange, &path).unwrap_err();
    assert!(why.contains("hashes must match"), "{why}");
    // A recording that was changed is refused, as everywhere.
    let source = imported["source"].as_str().unwrap();
    fs::write(dir.join(format!("song.audio/{source}.wav")), b"other").unwrap();
    assert!(live::load_recordings(&mut project, &path).is_err());
}
