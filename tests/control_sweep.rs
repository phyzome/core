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

fn new_score(dir: &Path, voice: &str, bpm: u32, beats: u32) {
    let score = json!({"title":"Sweep","bpm":bpm,"beats":beats,
        "layers":[{"id":voice,"voice":voice},{"id":"sidechain","voice":"poly"},{"id":"third","voice":"poly"}]});
    cli(dir, &["new", "p", &score.to_string()], true);
}

fn import_silence(dir: &Path, frames: u32) -> Value {
    let bytes = frames * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(48000_u32.to_le_bytes());
    wav.extend(96000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(bytes.to_le_bytes());
    wav.resize((44 + bytes) as usize, 0);
    fs::write(dir.join("silence.wav"), wav).unwrap();
    cli(dir, &["audio", "import", "p", "silence.wav"], true)
}

fn edit(op: &str, id: &str, voice: &str, value: &Value, asset: &Value) -> Value {
    let points = json!([{"beat":0,"value":value}]);
    let mut request = match op {
        "voice_processing" => json!({"settings":{(id):value}}),
        "resonators" if id == "resonator_key" => {
            json!({"resonator_key": value,
                "modes":[{"frequency_hz":220,"amplitude":0.5,"decay_ms":300}]})
        }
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
        "duck" => {
            let mut settings = json!({"layer":"sidechain","drop_db":6,
                "attack_ms":20,"release_ms":100});
            settings[id] = value.clone();
            json!({"settings":settings})
        }
        "tempo" => {
            let mut point = json!({"beat":1,"bpm":120,"curve":"step"});
            point[id] = value.clone();
            // Point zero, when used by the beat row, must match the base bpm.
            // Add a successor for the curve row so a ramp has a destination.
            let map = if id == "curve" {
                json!([point,{"beat":4,"bpm":90}])
            } else {
                json!([point])
            };
            return json!({"op":"tempo","bpm":120,"tempo_map":map});
        }
        "clip" => {
            let field = match id {
                "formant_preservation"
                | "gain"
                | "speed"
                | "pitch"
                | "stretch"
                | "fade_in"
                | "fade_out"
                | "reverse" => value.clone(),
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
            if id == "lfo_start" && value.as_f64() != Some(0.) {
                performance["lfo_restart"] = json!(true);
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
        "set" if voice == "round" && id == "pulse_width" => {
            "pulse_width requires poly or velvet".into()
        }
        "set" if id == "pulse_width" => "pulse_width expected a poly or velvet voice".into(),
        "set" if group == "synth" => format!("{id} expected a poly, round or velvet voice"),
        "set" if group == "drum" => format!("{id} expected a thump, rim or tick voice"),
        "performance" if voice == "audio" => "no notes, instrument patch or performance".into(),
        "performance" if voice == "group" => "a group has no notes or performance".into(),
        // Nonzero glide needs legato, which is validated first.
        "performance" if matches!(id, "legato" | "glide_ms") => {
            "performance.legato requires poly, round or velvet".into()
        }
        "performance" if matches!(id, "lfo_restart" | "lfo_start") => {
            "performance.lfo_restart requires poly, round or velvet".into()
        }
        "performance" => format!("performance.{id} unavailable on {voice}"),
        _ => panic!("unexpected exclusion: {op}.{id} on {voice}"),
    }
}

fn domain_error(op: &str, id: &str) -> String {
    match (op, id) {
        ("resonators", "resonator_key") => "resonator_key must be in".into(),
        ("resonators", _) => format!("resonators[0].{id} must be in"),
        ("voice_processing", _) => format!("voice_processing.{id} must be in"),
        ("continuous", "color") => "settings.color".into(),
        ("continuous", "seed") => "settings.seed".into(),
        ("automation", _) => "automation[0].value must be in".into(),
        ("gesture", _) => "value (gesture position) must be in".into(),
        ("clip", "correction_cents") => {
            "correction_cents: provide one integer -150..150 per 480 frames".into()
        }
        ("clip", "reverse") => "reverse must be a boolean".into(),
        ("clip", "pitch_curve" | "speed_curve" | "stretch_curve") => {
            format!("{id}[0].value must be in")
        }
        ("clip", _) => format!("{id} must be in"),
        ("duck", "layer") => "duck.layer must name another layer".into(),
        ("duck", "also") => "duck.also[0] must name another layer".into(),
        ("duck", _) => format!("duck.{id} must be in"),
        ("tempo", "curve") => "tempo_map[0].curve: unknown variant".into(),
        ("tempo", _) => format!("tempo_map[0].{id} must be in"),
        ("lane", _) => format!("value (the range of {id}) must be in"),
        ("performance", "legato" | "stable" | "lfo_restart") => format!("{id} must be a boolean"),
        ("performance", _) => format!("performance.{id} must be in"),
        ("set", "voice") => "voice: unknown voice".into(),
        ("set", "mute") => "mute expected boolean".into(),
        (
            "set",
            "lfo_wave" | "lfo_target" | "lfo2_wave" | "lfo2_target" | "filter_mode" | "osc_wave",
        ) => format!("{id} expected a string, one of"),
        ("set", "gain_db") => "gain_db expected a number in".into(),
        ("set", "bass_mono_hz") => "bass_mono_hz (or 0 to disable) must be in".into(),
        ("set", _) => format!("{id} must be in"),
        _ => panic!("unhandled operation {op}"),
    }
}

fn reject(dir: &Path, request: &Value, fragment: &str) {
    let original = fs::read(dir.join("p")).unwrap();
    let input = request.to_string();
    let reply = cli(dir, &["edit", "p", &input], false);
    let error = reply["error"].as_str().unwrap();
    assert!(
        error.contains(fragment),
        "{input}: expected {fragment:?}, got {error}"
    );
    assert!(fs::read(dir.join("p")).unwrap() == original, "{input}");
}

fn sweep(dir: &Path, voice: &str, asset: &Value, row: &Value, accepted: &mut Vec<Value>) {
    let op = row["op"].as_str().unwrap();
    let id = row["id"].as_str().unwrap();
    let probe = |value: &Value, reason: Option<&str>| {
        let request = edit(op, id, voice, value, asset);
        if let Some(fragment) = reason {
            reject(dir, &request, fragment);
        } else {
            let original = fs::read(dir.join("p")).unwrap();
            let input = request.to_string();
            let reply = cli(dir, &["edit", "p", &input], true);
            assert_eq!(reply["changed"], false, "expected inert default: {input}");
            assert!(
                fs::read(dir.join("p")).unwrap() == original,
                "project changed after {input}"
            );
        }
    };

    let (mut valid, invalid) = if (op, id) == ("duck", "layer") {
        // A reference has no finite choice list: resolve IDs on this score.
        (
            vec![json!("sidechain")],
            vec![json!(voice), json!("absent")],
        )
    } else if (op, id) == ("duck", "also") {
        (
            vec![json!(["third"])],
            vec![json!([voice]), json!(["absent"])],
        )
    } else if op == "continuous" && id == "seed" {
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
        let invalid = if (op, id) == ("clip", "reverse") {
            vec![json!(1), json!("true")]
        } else {
            vec![json!("invalid")]
        };
        (choices.clone(), invalid)
    } else {
        let lo = row["min"].as_f64().unwrap();
        let advertised_max = row["max"].as_f64().unwrap();
        let hi = match (op, id) {
            ("clip", "fade_in" | "fade_out") => advertised_max.min(0.1),
            ("tempo", "beat") => advertised_max.min(4.),
            _ => advertised_max,
        };
        (
            vec![json!(lo), json!(hi)],
            vec![json!(lo - 0.01), json!(hi + 0.01)],
        )
    };
    if op == "tempo" {
        assert_eq!(row["scope"], "score");
        assert_eq!(row["voices"], json!([]));
    } else if !row["voices"].as_array().unwrap().iter().any(|v| v == voice) {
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
    match (op, id) {
        ("duck", "layer") => {
            probe(&json!("Invalid ID"), Some("duck.layer: invalid"));
        }
        ("clip", "fade_in" | "fade_out") => {
            let mut request = edit(op, id, voice, &json!(0.05), asset);
            request["change"]["clip"]["speed"] = json!(2);
            accepted.push(request.clone());
            request["change"]["clip"][id] = json!(0.0501);
            reject(dir, &request, &domain_error(op, id));
        }
        ("tempo", "beat") => {
            let mut request = edit(op, id, voice, &json!(1), asset);
            request["layer"] = json!(voice);
            reject(dir, &request, "unknown field `layer`");
            request.as_object_mut().unwrap().remove("layer");
            let duplicate = request["tempo_map"][0].clone();
            request["tempo_map"].as_array_mut().unwrap().push(duplicate);
            reject(dir, &request, "tempo_map beats must strictly increase");
        }
        ("tempo", "bpm") => {
            let mut request = edit(op, id, voice, &json!(90), asset);
            request["tempo_map"][0]["beat"] = json!(0);
            reject(dir, &request, "tempo_map beat zero must match bpm");
        }
        ("tempo", "curve") => {
            let mut request = edit(op, id, voice, &json!("ramp"), asset);
            request["tempo_map"].as_array_mut().unwrap().pop();
            reject(dir, &request, "a ramp requires a following point");
        }
        _ => {}
    }
    if let Some(off) = row.get("off") {
        valid.push(off.clone());
    }
    // Round has no pulse wave for an LFO to move.
    if voice == "round" && matches!(id, "lfo_target" | "lfo2_target") {
        valid.retain(|v| v != "pulse_width");
        probe(&json!("pulse_width"), Some("requires poly or velvet"));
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

fn apply_and_undo(dir: &Path, batch: &[Value], must_change: bool) {
    let original = fs::read(dir.join("p")).unwrap();
    let input = serde_json::to_string(batch).unwrap();
    let result = cli(dir, &["edit", "p", &input], true);
    if must_change {
        assert_eq!(result["changed"], true, "{input}");
        assert!(fs::read(dir.join("p")).unwrap() != original, "{input}");
    }
    if result["changed"] == true {
        cli(dir, &["undo", "p"], true);
    }
    assert!(fs::read(dir.join("p")).unwrap() == original, "{input}");
}

#[test]
fn exactly_sixteen_duck_clip_and_tempo_control_pairs_are_added() {
    let tmp = tempfile::tempdir().unwrap();
    let params = cli(tmp.path(), &["params"], true);
    let mut pairs = Vec::new();
    for row in params["controls"].as_array().unwrap() {
        let op = row["op"].as_str().unwrap();
        let id = row["id"].as_str().unwrap();
        match (op, id) {
            (
                "clip",
                "correction_cents"
                | "formant_preservation"
                | "pitch_curve"
                | "speed_curve"
                | "stretch_curve",
            ) => {}
            ("clip" | "duck" | "tempo", _) => pairs.push((op, id)),
            _ => {}
        }
    }
    pairs.sort_unstable(); // Keep duplicates so they also fail the comparison.
    assert_eq!(
        pairs,
        [
            ("clip", "fade_in"),
            ("clip", "fade_out"),
            ("clip", "gain"),
            ("clip", "pitch"),
            ("clip", "reverse"),
            ("clip", "speed"),
            ("clip", "stretch"),
            ("duck", "also"),
            ("duck", "attack_ms"),
            ("duck", "drop_db"),
            ("duck", "layer"),
            ("duck", "length_ms"),
            ("duck", "release_ms"),
            ("tempo", "beat"),
            ("tempo", "bpm"),
            ("tempo", "curve"),
        ]
    );
}

#[test]
fn clip_set_persists_each_scalar_and_undo_restores_the_clip() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new_score(dir, "audio", 120, 4);
    let asset = import_silence(dir, 4_800);
    let add = edit("clip", "gain", "audio", &json!(1), &asset);
    cli(dir, &["edit", "p", &add.to_string()], true);
    let original = fs::read(dir.join("p")).unwrap();
    for (id, value) in [
        ("gain", json!(4.0)),
        ("speed", json!(0.0625)),
        ("pitch", json!(-48.0)),
        ("stretch", json!(16.0)),
        ("fade_in", json!(0.1)),
        ("fade_out", json!(0.1)),
        ("reverse", json!(true)),
    ] {
        let request = json!({"op":"clip","layer":"audio",
            "change":{"action":"set","index":0,(id):value}});
        cli(dir, &["edit", "p", &request.to_string()], true);
        let score: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
        assert_eq!(score["layers"][0]["clips"][0][id], value, "{request}");
        cli(dir, &["undo", "p"], true);
        assert!(fs::read(dir.join("p")).unwrap() == original, "{request}");
    }
}

#[test]
fn tempo_beat_and_clip_fades_accept_absolute_maxima() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // A 360-second score and a 22.5-second source at 1/16x speed let
    // both fades reach the advertised absolute limit, not just 100 ms.
    new_score(dir, "audio", 300, 1800);
    let asset = import_silence(dir, 1_080_000);
    let mut tempo = json!({"op":"tempo","bpm":300,"tempo_map":[{"beat":1800,"bpm":300}]});
    apply_and_undo(dir, &[tempo.clone()], true);
    tempo["tempo_map"][0]["beat"] = json!(1800.01);
    reject(dir, &tempo, "tempo_map[0].beat must be in");
    tempo["tempo_map"][0] = json!({"beat":1799,"bpm":30});
    reject(dir, &tempo, "tempo_map: score exceeds 360 seconds");
    for id in ["fade_in", "fade_out"] {
        let mut request = edit("clip", id, "audio", &json!(360), &asset);
        request["change"]["clip"]["to"] = json!(22.5);
        request["change"]["clip"]["speed"] = json!(0.0625);
        apply_and_undo(dir, &[request.clone()], true);
        request["change"]["clip"][id] = json!(360.01);
        reject(dir, &request, &domain_error("clip", id));
    }
}

#[test]
fn every_control_domain_and_voice_is_enforced_by_edit() {
    let tmp = tempfile::tempdir().unwrap();
    let params = cli(tmp.path(), &["params"], true);
    let rows = params["controls"].as_array().unwrap();
    let voices = params["voices"].as_array().unwrap();
    assert_eq!(rows.len(), 163);
    assert_eq!(voices.len(), 15);
    for voice in voices {
        let dir = tempfile::tempdir_in(tmp.path()).unwrap();
        let voice = voice.as_str().unwrap();
        new_score(dir.path(), voice, 120, 4);
        // 100 ms, which still fits the fixture's two seconds at 16x stretch.
        let asset = import_silence(dir.path(), 4_800);
        // Every op is validated in sequence. Batch successes by family to
        // amortize journal writes without overlapping gesture/lane writers.
        // Keep voice transitions separate since they reset the patch.
        let mut batches = std::collections::BTreeMap::new();
        for row in rows {
            if row["op"] == "tempo" && voice != "audio" {
                continue; // Score-scoped; independent of the fixture voice.
            }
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
        for (family, batch) in batches.into_iter().filter(|(_, b)| !b.is_empty()) {
            apply_and_undo(
                dir.path(),
                &batch,
                matches!(family, "clip" | "duck" | "tempo"),
            );
        }
    }
}
