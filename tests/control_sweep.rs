//! Exercise the advertised domains through real edits of disposable projects.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap();
    assert_eq!(reply["ok"], ok, "{args:?}: {reply}");
    reply
}

fn fixture(dir: &Path, voice: &str) -> Value {
    let score = json!({"title":"Sweep","bpm":120,"beats":4,
        "layers":[{"id":voice,"voice":voice}]});
    cli(dir, &["new", "p", &score.to_string()], true);

    // 100 ms of synthetic mono silence. Even at 16x stretch it fits the score.
    let mut wav = b"RIFF".to_vec();
    wav.extend(9636_u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(48000_u32.to_le_bytes());
    wav.extend(96000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(9600_u32.to_le_bytes());
    wav.resize(9644, 0);
    fs::write(dir.join("silence.wav"), wav).unwrap();
    cli(dir, &["audio", "import", "p", "silence.wav"], true)
}

fn edit(op: &str, id: &str, voice: &str, value: &Value, asset: &Value) -> Value {
    let points = json!([{"beat":0,"value":value}]);
    let mut request = match op {
        "voice_processing" => json!({"settings":{(id):value}}),
        "resonators" => {
            let mut mode = json!({"frequency_hz":220,"amplitude":0.5,"decay_ms":300});
            mode[id] = value.clone();
            json!({"modes":[mode]})
        }
        "continuous" => {
            let mut settings = json!({"color":"pink","seed":1});
            settings[id] = value.clone();
            json!({"settings":settings})
        }
        "automation" => json!({"points":points}),
        "gesture" => json!({"gesture":{"id":"g","points":points,
            "links":[{"param":"pan","from":-1,"to":1}]}}),
        "clip" => {
            let field = match id {
                "formant_preservation" => value.clone(),
                // One 480-frame cell per 10 ms of the 100 ms fixture.
                "correction_cents" => Value::Array(vec![value.clone(); 10]),
                "speed_curve" | "stretch_curve" | "pitch_curve" => {
                    json!([{"at":0,"value":value},{"at":1,"value":value}])
                }
                _ => panic!("unhandled clip control {id}"),
            };
            json!({"change":{"action":"add","clip":{
                "source":asset["source"],"converted":asset["converted"],"start":0,"to":0.1,
                (id):field}}})
        }
        "lane" => json!({"lane":{"param":id,"points":points}}),
        "set" => json!({"param":id,"value":value}),
        "performance" => {
            let mut performance = json!({(id):value});
            if id == "glide_ms" && value.as_f64() != Some(0.) {
                performance["legato"] = json!(true);
            }
            json!({"performance":performance})
        }
        _ => panic!("unhandled operation {op}"),
    };
    request["op"] = json!(op);
    request["layer"] = json!(voice);
    request
}

fn unavailable(op: &str, id: &str, voice: &str, group: &Value) -> String {
    match op {
        "resonators" => "resonators requires thump, rim or tick".into(),
        "voice_processing" => "voice_processing requires voice audio".into(),
        "continuous" => "continuous requires poly, round or velvet".into(),
        "lane" => format!("unavailable on {voice}: {id} needs one of"),
        "clip" => "clip edits require voice audio".into(),
        "set" if matches!(voice, "poly" | "round") && matches!(id, "pwm" | "thickness") => {
            "thickness and pwm require velvet".into()
        }
        "set" if group == "synth" => format!("{id} expected a poly, round or velvet voice"),
        "set" if group == "drum" => format!("{id} expected a thump, rim or tick voice"),
        "performance" if voice == "audio" => "no notes, instrument patch or performance".into(),
        // Nonzero glide needs legato, which is validated first.
        "performance" if matches!(id, "legato" | "glide_ms") => {
            "performance.legato requires poly, round or velvet".into()
        }
        "performance" => format!("performance.{id} unavailable on {voice}"),
        _ => panic!("unexpected exclusion: {op}.{id} on {voice}"),
    }
}

fn domain_error(op: &str, id: &str) -> String {
    match (op, id) {
        ("resonators", _) => format!("resonators[0].{id} must be in"),
        ("voice_processing", _) => format!("voice_processing.{id} must be in"),
        ("continuous", "color") => "settings.color".into(),
        ("continuous", "seed") => "settings.seed".into(),
        ("automation", _) => "automation[0].value must be in".into(),
        ("gesture", _) => "value (gesture position) must be in".into(),
        ("clip", "correction_cents") => {
            "correction_cents: provide one integer -150..150 per 480 frames".into()
        }
        ("clip", "formant_preservation") => format!("{id} must be in"),
        ("clip", _) => format!("{id}[0].value must be in"),
        ("lane", _) => format!("value (the range of {id}) must be in"),
        ("performance", "legato" | "stable") => format!("{id} must be a boolean"),
        ("performance", _) => format!("performance.{id} must be in"),
        ("set", "voice") => "voice: unknown voice".into(),
        ("set", "mute") => "mute expected boolean".into(),
        ("set", "lfo_wave" | "lfo_target") => format!("{id} expected a string, one of"),
        ("set", "gain_db") => "gain_db expected a number in".into(),
        ("set", "bass_mono_hz") => "bass_mono_hz (or 0 to disable) must be in".into(),
        ("set", _) => format!("{id} must be in"),
        _ => panic!("unhandled operation {op}"),
    }
}

fn sweep(dir: &Path, voice: &str, asset: &Value, row: &Value, accepted: &mut Vec<Value>) {
    let op = row["op"].as_str().unwrap();
    let id = row["id"].as_str().unwrap();
    let original = fs::read(dir.join("p")).unwrap();
    let probe = |value: &Value, reason: Option<&str>| {
        let input = edit(op, id, voice, value, asset).to_string();
        let reply = cli(dir, &["edit", "p", &input], reason.is_none());
        if let Some(fragment) = reason {
            let error = reply["error"].as_str().unwrap();
            assert!(
                error.contains(fragment),
                "{input}: expected {fragment:?}, got {error}"
            );
        } else {
            assert_eq!(reply["changed"], false, "expected inert default: {input}");
        }
        assert!(
            fs::read(dir.join("p")).unwrap() == original,
            "project changed after {input}"
        );
    };

    let (mut valid, invalid) = if op == "continuous" && id == "seed" {
        (
            vec![row["min"].clone(), row["max"].clone()],
            vec![json!(-1), json!(4294967296_u64), json!(0.5)],
        )
    } else if op == "clip" && id == "correction_cents" {
        let lo = row["min"].as_i64().unwrap();
        let hi = row["max"].as_i64().unwrap();
        (
            vec![json!(lo), json!(hi)],
            vec![json!(lo - 1), json!(hi + 1)],
        )
    } else if matches!(id, "gear_num" | "gear_den") {
        (
            vec![row["min"].clone(), row["max"].clone()],
            vec![json!(0), json!(17)],
        )
    } else if let Some(choices) = row["choices"].as_array() {
        (choices.clone(), vec![json!("invalid")])
    } else {
        let lo = row["min"].as_f64().unwrap();
        let hi = row["max"].as_f64().unwrap();
        (
            vec![json!(lo), json!(hi)],
            vec![json!(lo - 0.01), json!(hi + 0.01)],
        )
    };
    if !row["voices"].as_array().unwrap().iter().any(|v| v == voice) {
        // Default performance fields normalize away even on excluded voices.
        if op == "performance" {
            probe(&row["default"], None);
        }
        let default = &row["default"];
        let value = valid
            .iter()
            .rev()
            .find(|v| match default.as_object() {
                Some(map) => !map.values().any(|d| d == *v),
                None => *v != default && v.as_f64().is_none_or(|n| Some(n) != default.as_f64()),
            })
            .unwrap();
        probe(value, Some(&unavailable(op, id, voice, &row["group"])));
        return;
    }
    if op == "clip" && id == "correction_cents" {
        // Fractional cells fail decoding before the clip range check.
        probe(&json!(0.5), Some("correction_cents[0] must be an integer"));
    }
    if op == "clip" && id == "formant_preservation" {
        valid.push(json!(0.5));
        probe(
            &json!([{"at":0,"value":0},{"at":1,"value":1}]),
            Some("formant_preservation must be a number"),
        );
    }
    if let Some(off) = row.get("off") {
        valid.push(off.clone());
    }
    for value in valid {
        accepted.push(edit(op, id, voice, &value, asset));
        if op == "set" && id == "voice" {
            // Exercise every transition from the advertised source voice.
            accepted.push(edit(op, id, voice, &json!(voice), asset));
        }
    }
    for value in invalid {
        probe(&value, Some(&domain_error(op, id)));
    }
}

#[test]
fn every_control_domain_and_voice_is_enforced_by_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let params = cli(tmp.path(), &["params"], true);
    let rows = params["controls"].as_array().unwrap();
    let voices = params["voices"].as_array().unwrap();
    assert_eq!(rows.len(), 99);
    assert_eq!(voices.len(), 14);
    for voice in voices {
        let dir = tempfile::tempdir_in(tmp.path()).unwrap();
        let voice = voice.as_str().unwrap();
        let asset = fixture(dir.path(), voice);
        // Every op is validated in sequence. Batch successes by family to
        // amortize journal writes without overlapping gesture/lane writers.
        // Keep voice transitions separate since they reset the patch.
        let mut batches = std::collections::BTreeMap::new();
        for row in rows {
            let family = if row["id"] == "voice" {
                "voice"
            } else {
                row["op"].as_str().unwrap()
            };
            sweep(
                dir.path(),
                voice,
                &asset,
                row,
                batches.entry(family).or_default(),
            );
        }
        let original = fs::read(dir.path().join("p")).unwrap();
        for batch in batches.into_values().filter(|b| !b.is_empty()) {
            let input = serde_json::to_string(&batch).unwrap();
            let result = cli(dir.path(), &["edit", "p", &input], true);
            if result["changed"] == true {
                cli(dir.path(), &["undo", "p"], true);
            }
            assert!(
                fs::read(dir.path().join("p")).unwrap() == original,
                "{input}"
            );
        }
    }
}
