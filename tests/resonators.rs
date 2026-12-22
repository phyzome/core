//! Synthetic kit hits through the CLI.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

const KIT: [&str; 3] = ["thump", "rim", "tick"];

fn cli(d: &Path, args: &[&str], ok: bool) {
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
    if !ok {
        serde_json::from_slice::<Value>(&out.stderr).unwrap();
    }
}

fn kit(d: &Path) -> Vec<u8> {
    let layers = KIT.map(|v| json!({"id":v,"voice":v,"gain":0.1,"space":0}));
    let score = json!({"title":"Hits","beats":2,"bpm":120,"layers":layers});
    cli(d, &["new", "p", &score.to_string()], true);
    let hits = KIT
        .map(|v| json!({"op":"insert","layer":v,"note":{"beat":0,"len":0.25,"key":48,"vel":90}}));
    cli(d, &["edit", "p", &json!(hits).to_string()], true);
    fs::read(d.join("p")).unwrap()
}

fn bank() -> Value {
    json!([
        {"frequency_hz":220,"amplitude":0.3,"decay_ms":120},
        {"frequency_hz":550,"amplitude":0.2,"decay_ms":80}
    ])
}

fn set(layer: &str, modes: Value) -> Value {
    json!({"op":"resonators","layer":layer,"modes":modes})
}

fn render(d: &Path, name: &str) -> [Vec<u8>; 4] {
    cli(d, &["render", "p", name], true);
    ["mix", "stems/thump", "stems/rim", "stems/tick"].map(|file| {
        let wav = fs::read(d.join(name).join(format!("{file}.wav"))).unwrap();
        assert!(wav[44..].iter().any(|&b| b != 0));
        wav
    })
}

#[test]
fn custom_modes_repeat_and_each_control_changes_each_voice() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let initial = kit(d);
    let stock = render(d, "stock");
    let apply = |modes: Value| {
        let edits = KIT.map(|v| set(v, modes.clone()));
        cli(d, &["edit", "p", &json!(edits).to_string()], true);
    };
    apply(bank());
    let custom = render(d, "custom");
    assert!(custom == render(d, "repeat"));
    for (i, voice) in KIT.iter().enumerate() {
        assert!(stock[i + 1] != custom[i + 1], "{voice}");
    }
    for (field, value) in [
        ("frequency_hz", json!(880)),
        ("amplitude", json!(0.5)),
        ("decay_ms", json!(30)),
    ] {
        let mut modes = bank();
        modes[1][field] = value;
        apply(modes);
        let changed = render(d, field);
        for (i, voice) in KIT.iter().enumerate() {
            assert!(custom[i + 1] != changed[i + 1], "{voice}: {field}");
        }
        cli(d, &["undo", "p"], true);
    }
    cli(d, &["undo", "p"], true);
    assert_eq!(initial, fs::read(d.join("p")).unwrap());
    apply(bank());
    let clear = KIT.map(|v| json!({"op":"clear_resonators","layer":v}));
    cli(d, &["edit", "p", &json!(clear).to_string()], true);
    assert_eq!(initial, fs::read(d.join("p")).unwrap());
    assert!(stock == render(d, "restored"));
}

#[test]
fn malformed_banks_refuse_the_whole_batch() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let initial = kit(d);
    for modes in [
        json!([]),
        Value::Array(vec![bank()[0].clone(); 9]),
        json!([[220, 0.3, 120]]),
        json!([{"frequency_hz":220,"amplitude":0.3}]),
        json!([{"frequency_hz":220,"amplitude":0.3,"decay_ms":120,"extra":1}]),
    ] {
        let batch = json!([set("thump", bank()), set("rim", modes)]);
        cli(d, &["edit", "p", &batch.to_string()], false);
        assert_eq!(initial, fs::read(d.join("p")).unwrap());
    }
}

#[test]
fn bank_survives_kit_switch_but_not_incompatible_edits_or_invalid_files() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    kit(d);
    let voice = |v: &str| json!({"op":"set","layer":"thump","param":"voice","value":v});
    cli(d, &["edit", "p", &set("thump", bank()).to_string()], true);
    let before: Value = serde_json::from_slice(&fs::read(d.join("p")).unwrap()).unwrap();
    assert_eq!(
        before["layers"][0]["resonators"].as_array().unwrap().len(),
        2
    );
    cli(d, &["edit", "p", &voice("rim").to_string()], true);
    let saved = fs::read(d.join("p")).unwrap();
    let mut project: Value = serde_json::from_slice(&saved).unwrap();
    let layer = &project["layers"][0];
    assert_eq!(layer["voice"], "rim");
    assert_eq!(layer["resonators"], before["layers"][0]["resonators"]);
    cli(d, &["inspect", "p"], true);
    cli(d, &["edit", "p", &voice("velvet").to_string()], false);
    assert_eq!(fs::read(d.join("p")).unwrap(), saved);
    for invalid in [Value::Null, json!([[220, 0.3, 120]])] {
        project["layers"][0]["resonators"] = invalid;
        fs::write(d.join("bad"), project.to_string()).unwrap();
        cli(d, &["inspect", "bad"], false);
    }
}

#[test]
fn cache_distinguishes_a_single_changed_mode_and_recovers_stock() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    kit(d);
    let cached = |name: &str, hits: usize| {
        let out = common::phyzome(d)
            .env("PHYZOME_CACHE_LOG", "1")
            .args(["render", "p", name])
            .output()
            .unwrap();
        assert!(out.status.success());
        let log: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(log["phyzome_cache"]["hits"], hits);
        fs::read(d.join(name).join("stems/thump.wav")).unwrap()
    };
    let stock = cached("stock", 0);
    let apply = |edit: Value| cli(d, &["edit", "p", &edit.to_string()], true);
    apply(set("thump", bank()));
    let first = cached("custom", 2);
    assert!(first != stock);
    let mut modes = bank();
    modes[1]["frequency_hz"] = json!(880);
    apply(set("thump", modes));
    assert!(cached("changed", 2) != first);
    apply(json!({"op":"clear_resonators","layer":"thump"}));
    assert!(cached("restored", 3) == stock);
}

fn final_hit(d: &Path, count: usize) -> Value {
    let score = json!({"title":"Tail","beats":2,"bpm":120,
        "layers":[{"id":"hit","voice":"thump","gain":1,"space":0,"pan":0}]});
    cli(d, &["new", "p", &score.to_string()], true);
    let mode = json!({"frequency_hz":1000,"amplitude":1,"decay_ms":4000});
    let edits = json!([
        {"op":"set","layer":"hit","param":"noise","value":0},
        {"op":"set","layer":"hit","param":"decay_ms","value":100},
        set("hit", Value::Array(vec![mode; count])),
        {"op":"insert","layer":"hit","note":{"beat":1,"len":1,"key":48,"vel":127}}
    ]);
    cli(d, &["edit", "p", &edits.to_string()], true);
    let out = common::phyzome(d)
        .env("PHYZOME_CACHE", "off")
        .args(["render", "p", "print"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn sample(frame: &[u8]) -> f64 {
    f64::from(i32::from_le_bytes([0, frame[0], frame[1], frame[2]])) / 2147483648.
}

#[test]
fn final_beat_rings_past_short_drum_decay_and_releases_in_the_print_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    final_hit(d, 1);
    let wav = fs::read(d.join("print/stems/hit.wav")).unwrap();
    let hit = &wav[44 + 24000 * 6..];
    let gate = 24000;
    // 1 kHz has peaks 12 frames after each whole millisecond. Allow for
    // the synth DC blocker and the 12-frame offset from half-release.
    for (i, envelope) in [(12012, 1.), (gate - 36, 1.), (gate + 960 + 12, 0.5)] {
        let expected =
            0.96 * std::f64::consts::FRAC_1_SQRT_2 * 0.001_f64.powf(i as f64 / 192000.) * envelope;
        let actual = sample(&hit[i * 6..]);
        assert!(
            (actual - expected).abs() < 0.005,
            "{i}: {actual} vs {expected}"
        );
    }
    let tail = &hit[(gate + 1920) * 6..];
    assert!(tail.len() >= 48000 * 6);
    assert!(
        tail.as_chunks::<3>()
            .0
            .iter()
            .all(|s| sample(s).abs() < 0.00001)
    );
    assert!(tail[4800 * 6..].iter().all(|&b| b == 0));
}

#[test]
fn five_coherent_full_gain_modes_take_common_trim_without_clipping() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let report = final_hit(d, 5);
    let trim = report["common_trim_db"].as_f64().unwrap();
    assert!(trim.is_finite() && trim < -10.);
    let mix = fs::read(d.join("print/mix.wav")).unwrap();
    assert!(mix == fs::read(d.join("print/stems/hit.wav")).unwrap());
    let peak = mix[44..]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|s| sample(s).abs())
        .fold(0., f64::max);
    assert!((peak - 0.93).abs() < 0.00001, "{peak}");
}
