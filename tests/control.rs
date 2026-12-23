mod common;

use phyzome::{
    control::{Cursor, Param, Performance},
    midi,
    model::{Drum, Project, Synth},
};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn project(voice: &str) -> Project {
    let mut p: Project = serde_json::from_value(json!({
        "version":1,"bpm":120,"beats":8,"title":"Test","seed":1,
        "layers":[{"id":"chime","voice":voice,"gain":1,"tone":0.5,"pan":0,"space":0,
            "mute":false,"automation":[{"beat":0,"value":1}],
            "notes":[{"beat":0,"len":2,"key":60,"vel":90},{"beat":2,"len":1,"key":60,"vel":80}]}]
    }))
    .unwrap();
    p.layers[0].synth = Synth::for_voice(voice);
    p.layers[0].drum = Drum::for_voice(voice);
    if matches!(voice, "audio" | "group") {
        p.layers[0].notes.clear();
    }
    p
}

fn cli(dir: &Path, args: &[&str], success: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
}

#[test]
fn catalog_matches_all_wire_names_ranges_and_voice_rules() {
    let temp = tempfile::tempdir().unwrap();
    let catalog = cli(temp.path(), &["params"], true);
    assert_eq!(catalog["version"], env!("CARGO_PKG_VERSION"));
    let rows = catalog["params"].as_array().unwrap();
    assert_eq!(rows.len(), Param::ALL.len());
    assert_eq!(rows.len(), 59);
    for (param, min, max, unit, scale, default) in [
        (Param::PitchSemitones, -12., 12., "semitones", "linear", 0.),
        (Param::ModRatio, 0.25, 16., "ratio", "log", 2.),
        (Param::AmDepth, 0., 1., "fraction", "linear", 0.),
        (Param::RingMix, 0., 1., "fraction", "linear", 0.),
        (Param::FmIndex, 0., 2., "rad", "linear", 0.),
    ] {
        let row = &rows[param as usize];
        assert_eq!(row["voices"], json!(["poly", "round", "velvet"]));
        assert_eq!(row["scope"], "held");
        assert_eq!(row["min"], min);
        assert_eq!(row["max"], max);
        assert_eq!(row["unit"], unit);
        assert_eq!(row["scale"], scale);
        assert_eq!(row["default"], default);
    }
    for (index, row) in rows.iter().enumerate() {
        let param = &row["param"];
        assert_eq!(param, &json!(Param::ALL[index]));
        assert!(!row["unit"].as_str().unwrap().is_empty());
        assert!(!row["default"].is_null());
        let min = row["min"].as_f64().unwrap();
        let max = row["max"].as_f64().unwrap();
        for voice in catalog["voices"].as_array().unwrap() {
            let allowed = row["voices"].as_array().unwrap().contains(voice);
            let mut p = project(voice.as_str().unwrap());
            for value in [min, max, min - 0.001, max + 0.001] {
                p.layers[0].lanes = serde_json::from_value(json!([
                    {"param":param,"points":[{"beat":0,"value":value}]}
                ]))
                .unwrap();
                assert_eq!(
                    p.validate().is_ok(),
                    allowed && (min..=max).contains(&value),
                    "{voice} {param} {value}"
                );
            }
        }
    }
}

#[test]
fn pitch_lane_edits_are_atomic_and_reversible() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let file = dir.join("p");
    let original = serde_json::to_vec(&project("round")).unwrap();
    fs::write(&file, &original).unwrap();
    let mut edit = json!({"op":"lane","layer":"chime","lane":{
        "param":"pitch_semitones","points":[{"beat":0,"value":-12},
        {"beat":1,"value":3.5},{"beat":2,"value":12}]}});
    cli(dir, &["edit", "p", &edit.to_string()], true);
    let bent = fs::read(&file).unwrap();
    let p: Project = serde_json::from_slice(&bent).unwrap();
    assert_eq!(p.layers[0].lanes[0].param, Param::PitchSemitones);
    assert_eq!(p.layers[0].lanes[0].points[1].value, 3.5);
    for invalid in [json!(-12.01), json!(12.01), json!(null), json!("2")] {
        edit["lane"]["points"][1]["value"] = invalid;
        cli(dir, &["edit", "p", &edit.to_string()], false);
        assert_eq!(fs::read(&file).unwrap(), bent);
    }
    edit["lane"]["points"] = json!([{"beat":0,"value":2.5}]);
    cli(dir, &["edit", "p", &edit.to_string()], true);
    let replaced = fs::read(&file).unwrap();
    let current: Project = serde_json::from_slice(&replaced).unwrap();
    let lanes = &current.layers[0].lanes;
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].param, Param::PitchSemitones);
    assert_eq!(lanes[0].points.len(), 1);
    assert_eq!(lanes[0].points[0].value, 2.5);

    let history = dir.join(".p.phyzome-undo");
    let undo = fs::read(&history).unwrap();
    let conflict = json!({"op":"gesture","layer":"chime","gesture":{"id":"bend",
        "links":[{"param":"pitch_semitones","from":-2,"to":2}],
        "points":[{"beat":0,"value":0.5}]}});
    let err = cli(dir, &["edit", "p", &conflict.to_string()], false);
    let msg = err["error"].as_str().unwrap();
    assert!(
        msg.contains("duplicate writer") && msg.contains("pitch_semitones"),
        "{msg}"
    );
    assert_eq!(fs::read(&file).unwrap(), replaced);
    assert_eq!(fs::read(&history).unwrap(), undo);

    let remove = r#"{"op":"remove_lane","layer":"chime","param":"pitch_semitones"}"#;
    cli(dir, &["edit", "p", remove], true);
    let mut plain = project("round");
    plain.saved_by = Some(env!("CARGO_PKG_VERSION").into());
    assert_eq!(cli(dir, &["inspect", "p"], true), json!(plain));
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(&file).unwrap(), replaced);
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(&file).unwrap(), bent);
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(file).unwrap(), original);
}

#[test]
fn pitch_lane_rejects_pluck_kit_and_clip_layers() {
    let edit = json!({"op":"lane","layer":"chime","lane":{"param":"pitch_semitones",
        "points":[{"beat":0,"value":1}]}});
    for voice in ["pluck", "thump", "audio"] {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("p");
        let bytes = serde_json::to_vec(&project(voice)).unwrap();
        fs::write(&file, &bytes).unwrap();
        let reply = cli(temp.path(), &["edit", "p", &edit.to_string()], false);
        let msg = reply["error"].as_str().unwrap();
        assert!(
            msg.contains(&format!("unavailable on {voice}: pitch_semitones")),
            "{msg}"
        );
        assert_eq!(fs::read(file).unwrap(), bytes);
        assert!(!temp.path().join(".p.phyzome-undo").exists());
    }
}

#[test]
fn all_curves_and_exact_onset_timing() {
    for (name, expected) in [
        ("linear", 0.25),
        ("smooth", 0.15625),
        ("hold", 0.),
        ("exponential", 1. / 15.),
        ("log", 4.75_f64.log2() / 4.),
        ("bezier", 0.015625),
    ] {
        let mut p = project("tick");
        let mut a = json!({"beat":0.0005,"value":0,"curve":name});
        if name == "bezier" {
            a["c1"] = json!(0);
            a["c2"] = json!(0);
        }
        p.layers[0].lanes = serde_json::from_value(json!([
            {"param":"strike","points":[a,{"beat":0.001,"value":1}]},
            {"param":"decay_ms","points":[{"beat":0,"value":20},{"beat":0.001,"value":500}]}
        ]))
        .unwrap();
        p.validate().unwrap();
        let mut cursor = Cursor::new(&p.layers[0], 24000.);
        assert!(cursor.active(Param::Strike));
        assert_eq!(cursor.get(Param::Pan), None);
        for i in 0..30 {
            cursor.advance();
            let value = cursor.get(Param::Strike).unwrap();
            assert!((0. ..=1.).contains(&value));
            if i <= 12 {
                assert_eq!(value, 0.);
            }
            if i == 12 {
                assert_eq!(cursor.get(Param::DecayMs), Some(100.));
            }
            if i == 15 {
                assert!((f64::from(value) - expected).abs() < 1e-6, "{name}");
            }
            if i >= 24 {
                assert_eq!(value, 1.);
            }
        }
    }
}

fn gesture() -> Value {
    json!({"id":"breathe","links":[
        {"param":"cutoff_hz","from":100,"to":10000},
        {"param":"pan","from":1,"to":-1}],
        "points":[{"beat":0,"value":0,"curve":"hold"},
                  {"beat":0.02,"value":0.5,"curve":"hold"},
                  {"beat":0.04,"value":1,"curve":"hold"},
                  {"beat":0.06,"value":0}]})
}

#[test]
fn linked_log_ramp_signed_inverse_static_and_exact_returns() {
    let mut p = project("poly");
    p.layers[0].gestures = serde_json::from_value(json!([gesture()])).unwrap();
    p.layers[0].lanes = serde_json::from_value(json!([
        {"param":"gain","points":[{"beat":8,"value":0.25}]}
    ]))
    .unwrap();
    p.validate().unwrap();
    let mut c = Cursor::new(&p.layers[0], 24000.);
    let mut pan = 1.;
    for frame in 0..1800 {
        c.advance();
        let last = pan;
        pan = c.get(Param::Pan).unwrap();
        assert!((pan - last).abs() < 0.011);
        assert_eq!(c.get(Param::Gain), Some(0.25));
        let pair = (pan, c.get(Param::CutoffHz).unwrap());
        match frame {
            479 | 1631 => assert_eq!(pair, (1., 100.)),
            480 => assert!((0.99..1.).contains(&pan)),
            671 => assert_eq!(pair, (0., 1000.)),
            1151 => assert_eq!(pair, (-1., 10000.)),
            _ => {}
        }
    }
}

#[test]
fn default_performance_has_one_wire_form_and_reloads_as_none() {
    let canonical = project("poly");
    let mut explicit = canonical.clone();
    explicit.layers[0].performance = Some(Performance::default());
    let bytes = serde_json::to_vec(&explicit).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&canonical).unwrap());
    assert_eq!(
        serde_json::from_slice::<Project>(&bytes).unwrap(),
        canonical
    );
    let smf = midi::encode(&explicit).unwrap();
    assert_eq!(smf, midi::encode(&canonical).unwrap());
    assert_eq!(midi::decode(&smf).unwrap(), canonical);

    let mut wire = json!(explicit);
    assert!(wire["layers"][0].get("performance").is_none());
    for defaults in [json!({}), json!({"stable":false,"sustain":1})] {
        wire["layers"][0]["performance"] = defaults;
        assert_eq!(
            serde_json::from_value::<Project>(wire.clone()).unwrap(),
            canonical
        );
    }
    wire["layers"][0]["performance"] = Value::Null;
    assert!(serde_json::from_value::<Project>(wire).is_err());
}

#[test]
fn native_midi_preserves_fractional_knots_and_large_metadata() {
    let mut p = project("velvet");
    p.layers[0].performance = Some(Performance {
        stable: true,
        legato: true,
        glide_ms: 25.,
        sustain: 0.3,
        ..Performance::default()
    });
    let points: Vec<_> = (0..1024)
        .map(|n| json!({"beat":n as f64/22000.,"value":0.123456789}))
        .collect();
    p.layers[0].lanes = serde_json::from_value(json!([{"param":"tone","points":points}])).unwrap();
    p.layers[0].gestures = serde_json::from_value(json!([gesture()])).unwrap();
    let bytes = midi::encode(&p).unwrap();
    assert!(bytes.len() > 32768);
    assert_eq!(midi::decode(&bytes).unwrap(), p);
    let mut damaged = bytes;
    let start = damaged.windows(9).position(|s| s == b"cutoff_hz").unwrap();
    damaged[start] = b'X';
    assert!(midi::decode(&damaged).is_err());
    let mut layer = p.layers[0].clone();
    let last = layer.lanes[0].points[1023];
    layer.lanes[0].points.push(last);
    p.layers[0] = layer;
    assert!(p.validate().unwrap_err().contains("1024"));
    p.layers[0].lanes[0].points.pop();
    for i in 1..16 {
        let mut l = p.layers[0].clone();
        l.id = format!("chime{i}");
        p.layers.push(l);
    }
    assert!(p.validate().unwrap_err().contains("16384"));
}

#[test]
fn strict_shapes_no_hidden_fields_or_partial_writes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let base = serde_json::to_vec(&project("poly")).unwrap();
    fs::write(dir.join("p"), &base).unwrap();
    let valid =
        r#"{"op":"lane","layer":"chime","lane":{"param":"tone","points":[{"beat":0,"value":1}]}}"#;
    for bad in [
        r#"{"op":"lane","layer":"chime","lane":{"param":"pwm","points":[{"beat":0,"value":1}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[[0,1]]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","param":"gain","points":[]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":{"pan":null},"points":[{"beat":1,"value":0}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1,"curve":{"linear":null}}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1,"c1":null}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1,"c1":0}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1,"curve":"hold"}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1,"curve":"bezier","c1":0,"c2":1.1},{"beat":1,"value":0}]}}"#,
        r#"{"op":"lane","layer":"chime","lane":{"param":"pan","points":[{"beat":0,"value":1},{"beat":0.000001,"value":0}]}}"#,
        r#"{"op":"gesture","layer":"chime","gesture":{"id":"x","points":[{"beat":0,"value":1}],"links":[{"param":"tone","from":0,"to":1}]}}"#,
        r#"{"op":"gesture","layer":"chime","gesture":{"id":"x","points":[{"beat":0,"value":1}],"links":[{"param":"pan","from":0,"to":1},{"param":"pan","from":0,"to":1}]}}"#,
        r#"{"op":"performance","layer":"chime","performance":null}"#,
        r#"{"op":"performance","layer":"chime","performance":{"glide_ms":50}}"#,
        r#"{"op":"performance","layer":"chime","performance":{"sustain":0.2,"sustain":1}}"#,
        r#"{"op":"performance","layer":"chime","performance":{"legato":true,"extra":true}}"#,
        r#"{"op":"velocity","layer":"chime","start":0,"end":2,"delta":40}"#,
        r#"{"op":"velocity","layer":"chime","start":5,"end":6,"delta":1}"#,
    ] {
        cli(dir, &["edit", "p", &format!("[{valid},{bad}]")], false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), base);
        assert!(!dir.join(".p.phyzome-undo").exists());
    }
}

#[test]
fn public_model_rejects_nonfinite_values_and_wrong_voices() {
    let mut p = project("poly");
    p.layers[0].gestures = serde_json::from_value(json!([gesture()])).unwrap();
    for x in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for change in [
            |p: &mut Project, x| p.layers[0].gestures[0].points[0].beat = x,
            |p: &mut Project, x| p.layers[0].gestures[0].points[0].value = x,
            |p: &mut Project, x| p.layers[0].gestures[0].links[0].to = x,
            |p: &mut Project, x| {
                p.layers[0].performance = Some(Performance {
                    drift: x,
                    ..Performance::default()
                })
            },
        ] {
            let mut bad = p.clone();
            change(&mut bad, x);
            assert!(midi::encode(&bad).is_err());
        }
    }
    for voice in ["round", "lead", "tick"] {
        let mut p = project(voice);
        p.layers[0].performance = Some(Performance {
            stable: true,
            ..Performance::default()
        });
        p.validate().unwrap();
        p.layers[0].performance.as_mut().unwrap().stack = 0.;
        assert!(p.validate().is_err());
    }
}

#[test]
fn guarded_edits_receipts_noop_and_exact_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let p = project("poly");
    let base = serde_json::to_vec(&p).unwrap();
    fs::write(dir.join("p"), &base).unwrap();
    let initial = cli(dir, &["inspect", "p", "--revision"], true);
    assert_eq!(initial["project"], json!(p));
    let revision = initial["revision"].as_str().unwrap();
    assert_eq!(revision, blake3::hash(&base).to_hex().as_str());
    let reset = r#"{"op":"performance","layer":"chime","performance":{"sustain":1}}"#;
    assert_eq!(cli(dir, &["edit", "p", reset], true)["changed"], false);
    assert!(!dir.join(".p.phyzome-undo").exists());
    let edits = json!([
        {"op":"gesture","layer":"chime","gesture":gesture()},
        {"op":"lane","layer":"chime","lane":{"param":"gain","points":[{"beat":0,"value":0.3}]}},
        {"op":"performance","layer":"chime","performance":{"stable":true,"legato":true}},
        {"op":"velocity","layer":"chime","start":0,"end":2,"delta":-8}
    ])
    .to_string();
    let plan = cli(dir, &["diff", "p", &edits], true);
    assert_eq!(plan["revision"], revision);
    assert_eq!(plan["changes"].as_array().unwrap().len(), 4);
    assert!(
        plan["changes"]
            .as_array()
            .unwrap()
            .contains(&json!({"path":"/layers/0/notes/0/vel","before":90,"after":82}))
    );
    assert!(!dir.join(".p.phyzome-undo").exists());
    let done = cli(dir, &["edit", "p", &edits, "--if-match", revision], true);
    assert_eq!(done["changed"], true);
    let changed = fs::read(dir.join("p")).unwrap();
    let history = fs::read(dir.join(".p.phyzome-undo")).unwrap();
    cli(dir, &["edit", "p", &edits, "--if-match", revision], false);
    cli(dir, &["undo", "p", "--if-match", revision], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), changed);
    assert_eq!(fs::read(dir.join(".p.phyzome-undo")).unwrap(), history);
    let remove = json!([
        {"op":"remove_lane","layer":"chime","param":"gain"},
        {"op":"remove_gesture","layer":"chime","id":"breathe"},
        {"op":"clear_performance","layer":"chime"}
    ])
    .to_string();
    cli(dir, &["edit", "p", &remove], true);
    let mut expected = p.clone();
    expected.layers[0].notes[0].vel = 82;
    expected.saved_by = Some(env!("CARGO_PKG_VERSION").into());
    assert_eq!(cli(dir, &["inspect", "p"], true), json!(expected));
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), changed);
    cli(
        dir,
        &[
            "undo",
            "p",
            "--if-match",
            done["revision"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), base);
}
