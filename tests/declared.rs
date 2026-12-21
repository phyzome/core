//! Controls that are accepted and saved before any sound reads them.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(d: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(d)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn edit(d: &Path, op: Value) -> Value {
    run(d, &["edit", "p", &op.to_string()], true)
}

fn refused(d: &Path, op: Value, fragment: &str) {
    let before = bytes(d);
    let reply = run(d, &["edit", "p", &op.to_string()], false);
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains(fragment), "{op}: {error}");
    assert_eq!(before, bytes(d), "{op}");
}

fn bytes(d: &Path) -> Vec<u8> {
    fs::read(d.join("p")).unwrap()
}

fn layer(d: &Path, index: usize) -> Value {
    serde_json::from_slice::<Value>(&bytes(d)).unwrap()["layers"][index].clone()
}

const VOICES: [&str; 4] = ["poly", "round", "velvet", "thump"];

fn score() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let layers = VOICES.map(|v| json!({"id":v,"voice":v,"gain":0.1,"space":0}));
    let score = json!({"title":"Declared","bpm":120,"beats":2,"seed":1,"layers":layers});
    run(tmp.path(), &["new", "p", &score.to_string()], true);
    let notes = VOICES
        .map(|v| json!({"op":"insert","layer":v,"note":{"beat":0,"len":1,"key":48,"vel":90}}));
    edit(tmp.path(), json!(notes));
    tmp
}

/// Field, a value that is not its default, and the default.
fn synth_fields() -> [(&'static str, Value, Value); 9] {
    [
        ("cutoff_hz", json!(900.0), json!("auto")),
        ("resonance", json!(0.5), json!("auto")),
        ("pulse_width", json!(0.3), json!("auto")),
        ("filter_mode", json!("high"), json!("low")),
        ("osc_wave", json!("pulse"), json!("default")),
        ("lfo2_hz", json!(3.0), json!(1)),
        ("lfo2_depth", json!(0.5), json!(0)),
        ("lfo2_wave", json!("smooth_random"), json!("sine")),
        ("lfo2_target", json!("pan"), json!("filter")),
    ]
}

const SWEEPS: [(&str, f64, f64); 2] = [("sweep_semitones", -7.0, 0.0), ("sweep_ms", 90.0, 60.0)];

const PERFORMANCE: [(&str, f64, f64); 18] = [
    ("mod_attack_ms", 20., 10.),
    ("mod_decay_ms", 200., 300.),
    ("mod_sustain", 0.5, 0.),
    ("mod_release_ms", 100., 200.),
    ("mod_pitch_semitones", 7., 0.),
    ("mod_cutoff_octaves", 2., 0.),
    ("mod_resonance", -0.5, 0.),
    ("mod_fm_index", 1., 0.),
    ("mod_level_db", -6., 0.),
    ("fm_index", 1., 0.),
    ("mod_filter", 0.5, 0.),
    ("cutoff_tracking", 1., 0.),
    ("vel_cutoff_octaves", 2., 0.),
    ("vel_fm_index", 1., 0.),
    ("vel_mod_amount", 0.5, 0.),
    ("noise_level", 0.5, 0.),
    ("noise_attack_ms", 20., 10.),
    ("noise_decay_ms", 100., 300.),
];

#[test]
fn a_set_field_is_saved_only_away_from_its_default() {
    let tmp = score();
    let d = tmp.path();
    let original = bytes(d);
    let mut cases: Vec<_> = synth_fields()
        .into_iter()
        .map(|(field, value, default)| (2, "synth", field, value, default))
        .collect();
    cases.extend(SWEEPS.map(|(f, v, default)| (3, "drum", f, json!(v), json!(default))));
    for (index, patch, field, value, default) in cases {
        let id = VOICES[index];
        for values in [false, true] {
            let set = |v: &Value| {
                if values {
                    json!({"op":"set","layer":id,"values":{field:v}})
                } else {
                    json!({"op":"set","layer":id,"param":field,"value":v})
                }
            };
            // At its default it is not written in the first place.
            assert_eq!(edit(d, set(&default))["changed"], false, "{field}");
            edit(d, set(&value));
            assert_eq!(layer(d, index)[patch][field], value, "{field}");
            edit(d, set(&default));
            assert!(layer(d, index)[patch].get(field).is_none(), "{field}");
            assert_eq!(bytes(d), original, "{field}");
        }
    }
}

#[test]
fn a_performance_field_is_saved_only_away_from_its_default() {
    let tmp = score();
    let d = tmp.path();
    let original = bytes(d);
    let perform =
        |field: &str, v: f64| json!({"op":"performance","layer":"poly","performance":{field:v}});
    for (field, value, default) in PERFORMANCE {
        assert_eq!(
            edit(d, perform(field, default))["changed"],
            false,
            "{field}"
        );
        edit(d, perform(field, value));
        assert_eq!(layer(d, 0)["performance"], json!({field: value}), "{field}");
        edit(d, perform(field, default));
        assert_eq!(bytes(d), original, "{field}");
    }
}

#[test]
fn a_resonator_key_belongs_to_its_bank() {
    let tmp = score();
    let d = tmp.path();
    let original = bytes(d);
    let modes = json!([{"frequency_hz":220,"amplitude":0.3,"decay_ms":120}]);
    let bank = |key: Option<f64>| {
        let mut op = json!({"op":"resonators","layer":"thump","modes":modes});
        if let Some(key) = key {
            op["resonator_key"] = json!(key);
        }
        op
    };
    edit(d, bank(Some(48.)));
    assert_eq!(layer(d, 3)["resonator_key"], 48.0);
    // The op replaces both.
    edit(d, bank(None));
    assert!(layer(d, 3).get("resonator_key").is_none());
    edit(d, bank(Some(127.)));
    edit(
        d,
        json!({"op":"set","layer":"thump","param":"voice","value":"rim"}),
    );
    assert_eq!(layer(d, 3)["resonator_key"], 127.0);
    edit(
        d,
        json!({"op":"set","layer":"thump","param":"voice","value":"thump"}),
    );
    edit(d, json!({"op":"clear_resonators","layer":"thump"}));
    assert_eq!(bytes(d), original);
    refused(d, bank(Some(128.)), "resonator_key must be in 0..=127");
    let mut null = bank(None);
    null["resonator_key"] = Value::Null;
    refused(d, null, "resonator_key");
    let eight = vec![modes[0].clone(); 8];
    edit(d, json!({"op":"resonators","layer":"thump","modes":eight}));

    let mut file: Value = serde_json::from_slice(&original).unwrap();
    file["layers"][3]["resonator_key"] = json!(48);
    fs::write(d.join("bad"), file.to_string()).unwrap();
    let reply = run(d, &["inspect", "bad"], false);
    let error = reply["error"].as_str().unwrap();
    assert!(error.contains("requires a resonators bank"), "{error}");
}

#[test]
fn a_file_may_not_say_null() {
    let tmp = score();
    let d = tmp.path();
    let original: Value = serde_json::from_slice(&bytes(d)).unwrap();
    let mut fields: Vec<_> = synth_fields()
        .into_iter()
        .map(|(f, ..)| (2, "synth", f))
        .collect();
    fields.extend(SWEEPS.map(|(f, ..)| (3, "drum", f)));
    for (index, patch, field) in fields {
        let mut file = original.clone();
        file["layers"][index][patch][field] = Value::Null;
        fs::write(d.join("bad"), file.to_string()).unwrap();
        run(d, &["inspect", "bad"], false);
    }
}

#[test]
fn round_has_no_pulse_width() {
    let tmp = score();
    let d = tmp.path();
    let set =
        |param: &str, value: Value| json!({"op":"set","layer":"round","param":param,"value":value});
    refused(d, set("pulse_width", json!(0.5)), "requires poly or velvet");
    refused(
        d,
        json!({"op":"set","layer":"thump","param":"pulse_width","value":0.5}),
        "pulse_width expected a poly or velvet voice; this layer's voice is thump",
    );
    for target in ["lfo_target", "lfo2_target"] {
        refused(
            d,
            set(target, json!("pulse_width")),
            "requires poly or velvet",
        );
    }
    refused(
        d,
        json!({"op":"lane","layer":"round","lane":{"param":"pulse_width",
            "points":[{"beat":0,"value":0.5}]}}),
        "pulse_width needs one of poly, velvet",
    );
}

fn warnings(reply: &Value) -> Vec<&str> {
    reply["warnings"]
        .as_array()
        .map(|w| w.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

#[test]
fn declared_controls_warn_where_they_cannot_act() {
    let tmp = score();
    let d = tmp.path();
    let lane = |layer: &str, param: &str, value: f64| {
        json!({"op":"lane","layer":layer,"lane":{"param":param,
            "points":[{"beat":0,"value":value}]}})
    };
    let set = |layer: &str, param: &str, value: f64| json!({"op":"set","layer":layer,"param":param,"value":value});
    let tracking = json!({"op":"performance","layer":"poly","performance":{"cutoff_tracking":1}});

    let reply = edit(d, tracking.clone());
    assert!(warnings(&reply)[0].contains("cutoff_tracking has no effect here"));
    edit(d, json!({"op":"clear_performance","layer":"poly"}));
    let reply = edit(d, json!([tracking, set("poly", "cutoff_hz", 800.)]));
    assert!(warnings(&reply).is_empty(), "{reply}");

    // Returning the cutoff to the voice's own leaves tracking idle.
    let auto = json!({"op":"set","layer":"poly","param":"cutoff_hz","value":"auto"});
    let reply = edit(d, auto.clone());
    assert!(warnings(&reply)[0].contains("cutoff_tracking has no effect here"));
    edit(d, set("poly", "cutoff_hz", 800.));
    let values = json!({"op":"set","layer":"poly","values":{"cutoff_hz":"auto"}});
    assert_eq!(warnings(&edit(d, values)).len(), 1);
    edit(d, set("poly", "cutoff_hz", 800.));
    edit(d, lane("poly", "cutoff_hz", 900.));
    let reply = edit(d, auto);
    assert!(warnings(&reply).is_empty(), "{reply}");

    for (param, value) in [
        ("cutoff_hz", 900.),
        ("resonance", 0.4),
        ("pulse_width", 0.4),
    ] {
        edit(d, lane("velvet", param, value));
        let reply = edit(d, set("velvet", param, value));
        assert!(warnings(&reply)[0].contains("a lane overrides"), "{reply}");
    }

    let bank = |key: Value| {
        let mut op = json!({"op":"resonators","layer":"thump",
            "modes":[{"frequency_hz":220,"amplitude":0.3,"decay_ms":120}]});
        if !key.is_null() {
            op["resonator_key"] = key;
        }
        op
    };
    let reply = edit(
        d,
        json!([bank(Value::Null), set("thump", "tune_semitones", 2.)]),
    );
    assert!(warnings(&reply)[0].contains("tune_semitones has no effect"));
    let reply = edit(
        d,
        json!([bank(json!(48)), set("thump", "tune_semitones", 3.)]),
    );
    assert!(warnings(&reply).is_empty(), "{reply}");

    // At 120 BPM, 3 beats are the whole 1.5 seconds.
    let reply = edit(d, lane("poly", "delay_sync_beats", 3.));
    assert!(warnings(&reply).is_empty(), "{reply}");
    let reply = edit(d, lane("poly", "delay_sync_beats", 10. / 3.));
    assert_eq!(
        warnings(&reply),
        [
            "op 0 (poly): delay_sync_beats 3.33 is 1.67 seconds at 120 BPM, longer than the 1.5 second delay line"
        ]
    );
    let tempo = json!({"op":"tempo","bpm":120,"tempo_map":[{"beat":0,"bpm":120}]});
    let reply = edit(d, json!([tempo, lane("poly", "delay_sync_beats", 1.)]));
    assert!(warnings(&reply)[0].contains("not tempo_map"), "{reply}");
}

fn print(d: &Path, name: &str) -> Vec<Vec<u8>> {
    run(d, &["render", "p", name], true);
    std::iter::once("mix".to_string())
        .chain(VOICES.map(|v| format!("stems/{v}")))
        .map(|file| fs::read(d.join(name).join(format!("{file}.wav"))).unwrap())
        .collect()
}

// The pieces that add sound replace this as they land.
#[test]
fn no_declared_control_is_heard_yet() {
    let tmp = score();
    let d = tmp.path();
    let plain = print(d, "plain");
    // A held lane alone moves the layer to the other renderer.
    for layer in ["poly", "velvet"] {
        edit(
            d,
            json!({"op":"lane","layer":layer,"lane":{"param":"pulse_width",
                "points":[{"beat":0,"value":0.2}]}}),
        );
    }
    assert!(plain == print(d, "lane_alone"));
    let mut ops = vec![];
    for layer in ["poly", "velvet"] {
        for (field, value, _) in synth_fields() {
            // The filter controls are heard now.
            if ["cutoff_hz", "resonance", "filter_mode"].contains(&field) {
                continue;
            }
            ops.push(json!({"op":"set","layer":layer,"param":field,"value":value}));
        }
        let performance: serde_json::Map<_, _> = PERFORMANCE
            .iter()
            .map(|&(f, v, _)| (f.to_string(), json!(v)))
            .collect();
        ops.push(json!({"op":"performance","layer":layer,"performance":performance}));
    }
    for (field, value, _) in SWEEPS {
        ops.push(json!({"op":"set","layer":"thump","param":field,"value":value}));
    }
    let lane = |layer: &str, param: &str, value: f64| {
        json!({"op":"lane","layer":layer,"lane":{"param":param,
            "points":[{"beat":0,"value":value},{"beat":1,"value":value}]}})
    };
    for layer in VOICES {
        for param in [
            "crush",
            "fold",
            "hard_clip",
            "ping_pong",
            "delay_sync_beats",
        ] {
            ops.push(lane(layer, param, 0.7));
        }
    }
    for layer in ["poly", "round", "velvet"] {
        ops.push(lane(layer, "noise_resonance", 0.7));
    }
    for layer in ["poly", "velvet"] {
        ops.push(lane(layer, "pulse_width", 0.2));
    }
    // Round takes the shapes and targets it can.
    for (param, value) in [("lfo2_wave", "square"), ("lfo2_target", "level")] {
        ops.push(json!({"op":"set","layer":"round","param":param,"value":value}));
    }
    edit(d, json!(ops));
    assert!(plain == print(d, "declared"));

    // A new shape or target on the first LFO sounds as its depth at zero.
    edit(
        d,
        json!({"op":"set","layer":"poly","param":"lfo_depth","value":0}),
    );
    let still = print(d, "still");
    for (param, value) in [
        ("lfo_wave", "square"),
        ("lfo_wave", "sample_hold"),
        ("lfo_wave", "smooth_random"),
        ("lfo_target", "level"),
        ("lfo_target", "pan"),
        ("lfo_target", "pulse_width"),
    ] {
        let depth = |v: f64| json!({"op":"set","layer":"poly","param":"lfo_depth","value":v});
        let set = json!({"op":"set","layer":"poly","param":param,"value":value});
        edit(d, json!([depth(1.), set]));
        assert!(still == print(d, value), "{value}");
        edit(
            d,
            json!([depth(0.), {"op":"set","layer":"poly","param":"lfo_wave","value":"sine"},
                {"op":"set","layer":"poly","param":"lfo_target","value":"filter"}]),
        );
    }
}
