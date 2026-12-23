//! Disposable synthetic prints only. Disable cache to test actual repeatability.
mod common;

use phyzome::{midi, model::Project};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

fn cli(d: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(d)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn new(d: &Path) -> Vec<u8> {
    let score = json!({"title":"Air","beats":4,"bpm":120,
        "layers":[{"id":"air","voice":"round","space":0}]});
    cli(d, &["new", "p", &score.to_string()], true);
    fs::read(d.join("p")).unwrap()
}

fn bed(color: &str, seed: u32) -> Value {
    json!({"op":"continuous","layer":"air","settings":{"color":color,"seed":seed}})
}

fn print(d: &Path, name: &str) -> Vec<u8> {
    let now = Instant::now();
    let report = cli(d, &["render", "p", name], true);
    let dir = d.join(name);
    let mix = fs::read(dir.join("mix.wav")).unwrap();
    assert!(mix == fs::read(dir.join("stems/air.wav")).unwrap());
    println!(
        "{name}: {:?}, mix=stem {}, peak={} dBFS",
        now.elapsed(),
        blake3::hash(&mix),
        report["stems"][0]["peak_dbfs"]
    );
    let samples = &mix[44..];
    assert_eq!(samples.len(), 6 * 48000 * 6);
    for chunk in samples[..96000 * 6].chunks(4800 * 6) {
        assert!(chunk.iter().any(|&b| b != 0));
    }
    assert!(samples[144000 * 6..].iter().all(|&b| b == 0));
    samples.to_vec()
}

#[test]
fn note_free_prints_repeat_and_preview_resumes_the_filtered_stream() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let initial = new(d);
    let ops = json!([bed("pink",42),
        {"op":"lane","layer":"air","lane":{"param":"noise_lowpass_hz",
            "points":[{"beat":0,"value":400},{"beat":4,"value":12000}]}},
        {"op":"lane","layer":"air","lane":{"param":"noise_highpass_hz",
            "points":[{"beat":0,"value":60}]}}]);
    cli(d, &["edit", "p", &ops.to_string()], true);
    let mut p: Project = serde_json::from_slice(&fs::read(d.join("p")).unwrap()).unwrap();
    p.saved_by = None; // not in MIDI
    assert_eq!(midi::decode(&midi::encode(&p).unwrap()).unwrap(), p);
    let pink = print(d, "pink");
    assert!(pink == print(d, "repeat"));
    let request = json!({"layer":"air","start":1,"end":2,"loops":2,"join_ms":0});
    cli(d, &["preview", "p", "loop.wav", &request.to_string()], true);
    let capture = fs::read(d.join("loop.wav")).unwrap();
    assert!(capture[44..] == pink[24000 * 6..48000 * 6].repeat(2));
    let clear = r#"{"op":"clear_continuous","layer":"air"}"#;
    cli(d, &["edit", "p", clear], true);
    let off: Project = serde_json::from_slice(&fs::read(d.join("p")).unwrap()).unwrap();
    assert_eq!(off.layers[0].lanes, p.layers[0].lanes);
    assert!(off.layers[0].continuous.is_none());
    cli(d, &["undo", "p"], true);
    cli(d, &["undo", "p"], true);
    assert_eq!(initial, fs::read(d.join("p")).unwrap());
    for color in ["pink", "white", "brown"] {
        cli(d, &["edit", "p", &bed(color, 42).to_string()], true);
        let plain = print(d, &format!("dry_{color}"));
        assert!(plain == print(d, &format!("repeat_{color}")));
        assert!(plain != pink);
        cli(d, &["edit", "p", &bed(color, 43).to_string()], true);
        assert!(plain != print(d, &format!("another_{color}")));
    }
}

#[test]
fn strict_atomic_replacement_and_gate_cap() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let initial = new(d);
    for settings in [
        json!({"color":"white"}),
        json!({"color":"white","seed":null}),
        json!({"seed":0}),
        json!({"color":{"pink":null},"seed":0}),
        json!({"color":"white","seed":0,"extra":true}),
        json!(["brown", 42]),
        Value::Null,
    ] {
        let batch = json!([bed("pink",0),{"op":"continuous","layer":"air","settings":settings}]);
        cli(d, &["edit", "p", &batch.to_string()], false);
        assert_eq!(initial, fs::read(d.join("p")).unwrap());
    }
    cli(d, &["edit", "p", &bed("brown", u32::MAX).to_string()], true);
    let mut p: Project = serde_json::from_slice(&fs::read(d.join("p")).unwrap()).unwrap();
    p.bpm = 75.;
    p.beats = 450.;
    for i in 1..28 {
        let mut layer = p.layers[0].clone();
        layer.id = format!("air{i}");
        p.layers.push(layer);
    }
    let held = |len| phyzome::model::Note {
        beat: 0.,
        len,
        key: 50,
        vel: 100,
    };
    // 28 streams and two notes of six minutes: exactly the limit.
    p.layers[0].notes.push(held(450.));
    p.layers[1].notes.push(held(450.));
    p.validate().unwrap();
    p.layers[2].notes.push(held(1.));
    assert!(p.validate().unwrap_err().contains("10800"));
    let clear = r#"{"op":"clear_continuous","layer":"air"}"#;
    cli(d, &["edit", "p", clear], true);
    assert_eq!(initial, fs::read(d.join("p")).unwrap());
}

#[test]
fn each_filter_enters_and_leaves_bypass_on_the_timeline() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    new(d);
    for (param, hz) in [("noise_lowpass_hz", 300), ("noise_highpass_hz", 16000)] {
        let ops = json!([bed("white",23),{"op":"lane","layer":"air","lane":{
            "param":param,"points":[{"beat":0,"value":0,"curve":"hold"},
            {"beat":1,"value":hz,"curve":"hold"},{"beat":3,"value":0}]}}]);
        cli(d, &["edit", "p", &ops.to_string()], true);
        let filtered = print(d, param);
        cli(d, &["undo", "p"], true);
        cli(d, &["edit", "p", &bed("white", 23).to_string()], true);
        let dry = print(d, &format!("{param}_dry"));
        assert!(dry[..24000 * 6] == filtered[..24000 * 6]);
        let energy = |pcm: &[u8]| {
            pcm[30000 * 6..70000 * 6]
                .as_chunks::<3>()
                .0
                .iter()
                .map(|w| (i32::from_le_bytes([0, w[0], w[1], w[2]]) as f64).powi(2))
                .sum::<f64>()
        };
        assert!(energy(&filtered) < energy(&dry) * 0.6);
        // Allow smoothing and the layer's shared DC blocker to settle.
        assert!(dry[92000 * 6..96000 * 6] == filtered[92000 * 6..96000 * 6]);
    }
}

#[test]
fn gated_kit_stems_do_not_follow_the_bed_or_its_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let mut p = common::project("analog");
    p.layers.retain(|l| l.drum.is_some());
    assert_eq!(p.layers.len(), 3);
    for l in &mut p.layers {
        l.gain = 0.1;
        l.automation.truncate(1);
        l.notes.truncate(1);
        l.notes[0].beat = 0.;
        l.notes[0].len = 0.25;
    }
    p.beats = 2.;
    let original = serde_json::to_vec(&p).unwrap();
    fs::write(d.join("p"), &original).unwrap();
    cli(d, &["render", "p", "before"], true);
    let edits = json!([
        {"op":"add_layer","id":"air","voice":"round","gain":0.1},
        bed("white",7),
        {"op":"lane","layer":"air","lane":{"param":"noise_highpass_hz",
            "points":[{"beat":0,"value":40},{"beat":2,"value":10000}]}}
    ]);
    cli(d, &["edit", "p", &edits.to_string()], true);
    cli(d, &["render", "p", "with_air"], true);
    cli(d, &["undo", "p"], true);
    assert_eq!(original, fs::read(d.join("p")).unwrap());
    cli(d, &["render", "p", "restored"], true);
    let read = |dir: &str, file: &str| fs::read(d.join(dir).join(file)).unwrap();
    for file in ["mix.wav", "song.mid"] {
        assert!(read("before", file) == read("restored", file));
        assert!(read("before", file) != read("with_air", file));
    }
    for layer in p.layers {
        let file = format!("stems/{}.wav", layer.id);
        let before = read("before", &file);
        assert!(before[44..].iter().any(|&x| x != 0));
        assert!(before == read("with_air", &file));
        assert!(before == read("restored", &file));
        println!("gated {} {}", layer.voice, blake3::hash(&before));
    }
}
