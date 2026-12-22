//! Check discovery against other wire contracts and projects written by the CLI.
mod common;

use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::{fs, path::Path};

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

fn new(dir: &Path, voices: &Value) -> Vec<u8> {
    let layers: Vec<_> = voices
        .as_array()
        .unwrap()
        .iter()
        .map(|v| json!({"id":v,"voice":v}))
        .collect();
    let score = json!({"title":"Controls","bpm":120,"beats":4,"layers":layers});
    cli(dir, &["new", "p", &score.to_string()], true);
    fs::read(dir.join("p")).unwrap()
}

fn voices(list: &Value) -> BTreeSet<&str> {
    let items = list.as_array().unwrap();
    let names: BTreeSet<_> = items.iter().map(|v| v.as_str().unwrap()).collect();
    assert!(!names.is_empty());
    assert_eq!(names.len(), items.len(), "{list}");
    names
}

fn check_domain(row: &Value) {
    assert!(!row["unit"].as_str().unwrap().trim().is_empty(), "{row}");
    let default = &row["default"];
    assert!(
        default.is_number()
            || default.is_boolean()
            || default.as_str().is_some_and(|s| !s.trim().is_empty())
            || default.is_object(),
        "{row}"
    );
    if let Some(map) = default.as_object() {
        assert_eq!(
            map.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            voices(&row["voices"]),
            "{row}"
        );
    }
    match row["scale"].as_str().unwrap() {
        "reference" => {
            // Only the triggers beside the first may be left out.
            let expected = if row["id"] == "also" {
                "none"
            } else {
                "required"
            };
            assert_eq!(default, expected, "{row}");
            assert!(
                !row["reference"].as_str().unwrap().trim().is_empty(),
                "{row}"
            );
            for key in ["choices", "min", "max", "off"] {
                assert!(row.get(key).is_none(), "unexpected {key}: {row}");
            }
        }
        "choice" => {
            assert!(row["choices"].as_array().unwrap().len() >= 2, "{row}");
            assert!(row.get("min").is_none() && row.get("max").is_none());
        }
        "linear" | "log" => {
            assert!(row.get("choices").is_none());
            let min = row["min"].as_f64().unwrap();
            let max = row["max"].as_f64().unwrap();
            assert!(min < max && (row["scale"] != "log" || min > 0.), "{row}");
            if let Some(n) = default.as_f64() {
                assert!(
                    (min..=max).contains(&n) || row["off"].as_f64() == Some(n),
                    "{row}"
                );
            }
        }
        _ => panic!("unknown scale: {row}"),
    }
}

fn check_schema_domain(row: &Value, schema: &Value) {
    let mut off = None;
    let mut domain = schema;
    if let Some(branches) = schema["oneOf"].as_array() {
        assert_eq!(branches.len(), 2);
        off = branches.iter().find_map(|v| v.get("const"));
        domain = branches
            .iter()
            .find(|v| v.get("minimum").is_some())
            .unwrap();
    }
    if let Some(n) = off.and_then(Value::as_f64) {
        assert_eq!(row["off"].as_f64(), Some(n));
    } else {
        assert_eq!(row.get("off"), off, "{row}");
    }
    match domain["type"].as_str().unwrap() {
        "boolean" => assert_eq!(row["choices"], json!([false, true])),
        "string" => assert_eq!(row["choices"], domain["enum"]),
        "number" => {
            assert_eq!(row["min"].as_f64(), domain["minimum"].as_f64(), "{row}");
            assert_eq!(row["max"].as_f64(), domain["maximum"].as_f64(), "{row}");
        }
        _ => panic!("unhandled control domain: {schema}"),
    }
}

fn branch<'a>(schema: &'a Value, key: &str, tag: &str) -> &'a Value {
    let mut matches = schema["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["properties"][key]["const"] == tag);
    let found = matches
        .next()
        .unwrap_or_else(|| panic!("missing {key}={tag}"));
    assert!(matches.next().is_none(), "duplicate {key}={tag}");
    found
}

fn required_keys(schema: &Value) -> BTreeSet<&str> {
    let keys = schema["required"].as_array().unwrap();
    let unique: BTreeSet<_> = keys.iter().map(|k| k.as_str().unwrap()).collect();
    assert_eq!(unique.len(), keys.len(), "{schema}");
    unique
}

fn check_range(row: &Value, min: f64, max: f64, unit: &str, scale: &str) {
    assert_eq!(row["min"].as_f64(), Some(min), "{row}");
    assert_eq!(row["max"].as_f64(), Some(max), "{row}");
    assert_eq!(row["unit"], unit, "{row}");
    assert_eq!(row["scale"], scale, "{row}");
}

fn check_context(field: &Value, rule: &str) {
    assert_eq!(
        field["$comment"]
            .as_str()
            .and_then(|s| s.strip_prefix("cross-field: ")),
        Some(rule),
        "{field}"
    );
}

fn check_duck_clip_tempo(
    rows: &mut BTreeMap<(&str, &str), &Value>,
    edit: &Value,
    project: &Value,
    all: &BTreeSet<&str>,
) {
    let ed = &edit["$defs"];
    let pd = &project["$defs"];
    let layer = &pd["layer"];
    let ops = &ed["edit_op"];

    // The target layer in the edit envelope is not the pre-duck source.
    let duck = branch(ops, "op", "duck");
    assert_eq!(
        required_keys(duck),
        BTreeSet::from(["op", "layer", "settings"])
    );
    assert_eq!(duck["properties"]["layer"]["$ref"], "#/$defs/id");
    assert_eq!(duck["properties"]["settings"]["$ref"], "#/$defs/duck");
    assert_eq!(layer["properties"]["duck"]["$ref"], "#/$defs/duck");
    assert!(!required_keys(layer).contains("duck"));
    for defs in [ed, pd] {
        assert_eq!(
            required_keys(&defs["duck"]),
            BTreeSet::from(["layer", "drop_db", "attack_ms", "release_ms"])
        );
        assert_eq!(defs["id"]["type"], "string");
    }
    for id in ["layer", "drop_db", "attack_ms", "release_ms"] {
        let row = rows.remove(&("duck", id)).unwrap();
        assert_eq!(&voices(&row["voices"]), all, "{row}");
        assert!(row.get("scope").is_none(), "{row}");
        assert_eq!(row["default"], "required", "{row}");
        assert_eq!(row["replaces"], "duck", "{row}");
        for defs in [ed, pd] {
            let field = &defs["duck"]["properties"][id];
            assert!(field.get("default").is_none(), "{field}");
            match id {
                "layer" => {
                    let reference = "a different existing layer, sampled pre-duck";
                    assert_eq!(row["field"], "settings.layer");
                    assert_eq!(row["unit"], "layer_id");
                    assert_eq!(row["scale"], "reference");
                    assert_eq!(row["reference"], reference);
                    assert_eq!(field["$ref"], "#/$defs/id");
                    check_context(field, reference);
                    continue;
                }
                "drop_db" => check_range(row, 0., 60., "dB", "linear"),
                "attack_ms" => check_range(row, 0.1, 5000., "ms", "log"),
                "release_ms" => check_range(row, 0.1, 10000., "ms", "log"),
                _ => unreachable!(),
            }
            assert_eq!(field["type"], "number", "{row}");
            check_schema_domain(row, field);
        }
    }
    let also = rows.remove(&("duck", "also")).unwrap();
    assert_eq!(&voices(&also["voices"]), all, "{also}");
    assert_eq!(also["replaces"], "duck", "{also}");
    assert_eq!(also["field"], "settings.also", "{also}");
    let length = rows.remove(&("duck", "length_ms")).unwrap();
    assert_eq!(&voices(&length["voices"]), all, "{length}");
    assert_eq!(length["replaces"], "duck", "{length}");
    assert_eq!(length["default"], "auto", "{length}");
    check_range(length, 1., 5000., "ms", "log");
    for defs in [ed, pd] {
        let field = &defs["duck"]["properties"]["also"];
        assert_eq!(field["items"]["$ref"], "#/$defs/id");
        assert_eq!(field["maxItems"], also["max_items"]);
        check_schema_domain(length, &defs["duck"]["properties"]["length_ms"]);
    }

    let clip = branch(ops, "op", "clip");
    assert_eq!(clip["properties"]["change"]["$ref"], "#/$defs/clip_edit");
    let add = branch(&ed["clip_edit"], "action", "add");
    assert_eq!(add["properties"]["clip"]["$ref"], "#/$defs/clip");
    let set = branch(&ed["clip_edit"], "action", "set");
    assert_eq!(required_keys(set), BTreeSet::from(["action", "index"]));
    let clips = &layer["properties"]["clips"];
    assert_eq!(clips["items"]["$ref"], "#/$defs/clip");
    for id in [
        "gain", "speed", "pitch", "stretch", "fade_in", "fade_out", "reverse",
    ] {
        let row = rows.remove(&("clip", id)).unwrap();
        assert_eq!(row["voices"], json!(["audio"]), "{row}");
        assert!(row.get("scope").is_none(), "{row}");
        let (default, kind) = match id {
            "reverse" => {
                assert_eq!(row["unit"], "boolean");
                assert_eq!(row["scale"], "choice");
                assert_eq!(row["choices"], json!([false, true]));
                (json!(false), "boolean")
            }
            _ => {
                let (min, max, unit, scale, default) = match id {
                    "gain" => (0., 4., "amplitude", "linear", 1),
                    "speed" | "stretch" => (1. / 16., 16., "factor", "log", 1),
                    "pitch" => (-48., 48., "semitones", "linear", 0),
                    "fade_in" | "fade_out" => (0., 360., "seconds", "linear", 0),
                    _ => unreachable!(),
                };
                check_range(row, min, max, unit, scale);
                (json!(default), "number")
            }
        };
        assert_eq!(row["default"], default, "{row}");
        for (object, has_default) in [(&ed["clip"], true), (&pd["clip"], true), (set, false)] {
            assert!(!required_keys(object).contains(id));
            let field = &object["properties"][id];
            assert_eq!(field["type"], kind, "{row}");
            check_schema_domain(row, field);
            // Clip-set omission preserves the value; only add/project have defaults.
            assert_eq!(
                field.get("default"),
                has_default.then_some(&default),
                "{field}"
            );
            if matches!(id, "fade_in" | "fade_out") {
                let constraint = "at most the clip's playback duration";
                assert_eq!(row["constraint"], constraint, "{row}");
                check_context(field, constraint);
            } else if matches!(id, "speed" | "stretch") {
                check_context(
                    field,
                    "playback must span at least one frame, accommodate each fade and fit the score",
                );
            }
        }
    }

    let tempo = branch(ops, "op", "tempo");
    assert_eq!(required_keys(tempo), BTreeSet::from(["op", "bpm"]));
    assert!(tempo["properties"].get("layer").is_none());
    assert!(layer["properties"].get("tempo_map").is_none());
    assert!(required_keys(project).contains("bpm"));
    assert!(!required_keys(project).contains("tempo_map"));
    let maps = [
        &tempo["properties"]["tempo_map"],
        &project["properties"]["tempo_map"],
    ];
    for map in maps {
        assert_eq!(map["type"], "array");
        assert_eq!(
            required_keys(&map["items"]),
            BTreeSet::from(["beat", "bpm"])
        );
    }
    for id in ["beat", "bpm", "curve"] {
        let row = rows.remove(&("tempo", id)).unwrap();
        assert_eq!(row["scope"], "score", "{row}");
        assert_eq!(row["voices"], json!([]), "{row}");
        assert_eq!(row["replaces"], "tempo_map", "{row}");
        let (kind, constraint) = match id {
            "beat" => {
                check_range(row, 0., 1800., "beats", "linear");
                ("number", "strictly increasing within the score")
            }
            "bpm" => {
                check_range(row, 30., 300., "BPM", "linear");
                (
                    "number",
                    "match base bpm at beat zero; score at most 360 seconds",
                )
            }
            "curve" => {
                assert_eq!(row["unit"], "curve");
                assert_eq!(row["scale"], "choice");
                assert_eq!(row["choices"], json!(["step", "ramp"]));
                ("string", "ramp requires a following point")
            }
            _ => unreachable!(),
        };
        assert_eq!(row["constraint"], constraint, "{row}");
        assert_eq!(
            row["default"],
            if id == "curve" { "step" } else { "required" }
        );
        for map in maps {
            let field = &map["items"]["properties"][id];
            assert_eq!(field["type"], kind, "{row}");
            check_schema_domain(row, field);
            assert_eq!(
                field.get("default"),
                (id == "curve").then_some(&row["default"])
            );
            if id == "bpm" {
                check_context(field, &format!("must {constraint}"));
            } else {
                check_context(field, constraint);
            }
        }
    }
}

/// The patch fields a file omits at their default: voices and default.
fn left_out(id: &str) -> Option<(Value, Value)> {
    let synths = json!(["poly", "round", "velvet"]);
    let drums = json!(["thump", "rim", "tick"]);
    Some(match id {
        "cutoff_hz" | "resonance" => (synths, json!("auto")),
        "pulse_width" => (json!(["poly", "velvet"]), json!("auto")),
        "filter_mode" => (synths, json!("low")),
        "osc_wave" => (synths, json!("default")),
        "lfo2_hz" => (synths, json!(1.0)),
        "lfo2_depth" => (synths, json!(0.0)),
        "lfo2_wave" => (synths, json!("sine")),
        "lfo2_target" => (synths, json!("filter")),
        "sweep_semitones" => (drums, json!(0.0)),
        "sweep_ms" => (drums, json!(60.0)),
        _ => return None,
    })
}

#[test]
fn every_wire_control_has_one_complete_row() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let params = cli(dir, &["params"], true);
    let schema = cli(dir, &["schema", "edit", "full"], true);
    let all = voices(&params["voices"]);
    let defs = &schema["schema"]["$defs"];
    let project_schema = cli(dir, &["schema", "project"], true);
    assert_eq!(
        all,
        voices(&project_schema["schema"]["$defs"]["layer"]["properties"]["voice"]["enum"])
    );
    let mut rows = BTreeMap::new();
    for row in params["controls"].as_array().unwrap() {
        check_domain(row);
        if row["scope"] == "score" {
            assert_eq!(row["op"], "tempo", "{row}");
            assert_eq!(row["voices"], json!([]), "{row}");
        } else {
            assert!(voices(&row["voices"]).is_subset(&all), "{row}");
        }
        let key = (row["op"].as_str().unwrap(), row["id"].as_str().unwrap());
        assert!(rows.insert(key, row).is_none(), "duplicate {key:?}");
    }

    check_duck_clip_tempo(
        &mut rows,
        &schema["schema"],
        &project_schema["schema"],
        &all,
    );

    // Pin the inventory independently: schema and discovery share Param::ALL.
    let lanes: BTreeSet<_> = "tone drive detune_cents pitch_semitones lfo_depth lfo_hz thickness pwm cutoff_hz resonance
        strike damping noise body decay_ms tune_semitones gain pan width delay_send room_send chorus_send
        delay_ms delay_feedback delay_hz room_decay room_damping eq_db eq_hz eq_q comp_mix threshold_db
        ratio comp_attack_ms comp_release_ms makeup_db color noise_lowpass_hz noise_highpass_hz
        mod_ratio am_depth ring_mix fm_index crush fold hard_clip ping_pong delay_sync_beats noise_resonance
        low_pass_hz high_pass_hz pass_resonance pulse_width dry delay_level room_level
        lfo_sync_beats vowel_sound vowel_mix".split_whitespace().collect();
    for id in ["de_ess_db", "ceiling_dbtp"] {
        let row = rows.remove(&("voice_processing", id)).unwrap();
        assert_eq!(row["voices"], json!(["audio"]));
        assert_eq!(row["default"], "bypass");
        let field = &defs["voice_processing"]["properties"][id];
        assert_eq!(row["min"], field["minimum"]);
        assert_eq!(row["max"], field["maximum"]);
    }
    for id in ["frequency_hz", "amplitude", "decay_ms"] {
        let row = rows.remove(&("resonators", id)).unwrap();
        assert_eq!(row["voices"], json!(["thump", "rim", "tick"]));
        assert_eq!(row["default"], "required");
        let field = &defs["resonator"]["properties"][id];
        assert_eq!(row["min"], field["minimum"]);
        assert_eq!(row["max"], field["maximum"]);
        assert_eq!(row["max_modes"], defs["resonators"]["maxItems"]);
        assert_eq!(row["min_modes"], defs["resonators"]["minItems"]);
    }
    let key = rows.remove(&("resonators", "resonator_key")).unwrap();
    assert_eq!(key["voices"], json!(["thump", "rim", "tick"]));
    assert_eq!(key["default"], "absent");
    let op = branch(&defs["edit_op"], "op", "resonators");
    for schema in [op, &project_schema["schema"]["$defs"]["layer"]] {
        let field = &schema["properties"]["resonator_key"];
        assert_eq!(key["min"], field["minimum"]);
        assert_eq!(key["max"], field["maximum"]);
    }
    for id in ["seed", "color"] {
        let row = rows.remove(&("continuous", id)).unwrap();
        assert_eq!(row["voices"], json!(["poly", "round", "velvet"]));
        assert_eq!(row["default"], "required");
        let field = &defs["continuous"]["properties"][id];
        if id == "seed" {
            assert_eq!(row["min"], field["minimum"]);
            assert_eq!(row["max"], field["maximum"]);
        } else {
            assert_eq!(row["choices"], field["enum"]);
        }
    }
    for def in ["lane", "link"] {
        let branches = defs[def]["oneOf"].as_array().unwrap();
        assert_eq!(branches.len(), lanes.len());
        let ids = branches
            .iter()
            .map(|b| b["properties"]["param"]["const"].as_str().unwrap());
        assert_eq!(ids.collect::<BTreeSet<_>>(), lanes);
    }
    for &id in &lanes {
        assert_eq!(rows[&("lane", id)]["max_writers_per_layer"], 1);
    }
    assert_eq!(params["params"].as_array().unwrap().len(), lanes.len());
    for lane in params["params"].as_array().unwrap() {
        let id = lane["param"].as_str().unwrap();
        let row = rows
            .remove(&("lane", id))
            .unwrap_or_else(|| panic!("lane {id}"));
        for field in ["min", "max", "default", "unit", "scale", "voices"] {
            assert_eq!(row[field], lane[field], "lane {id}.{field}");
        }
    }
    for (op, id, min, max, default) in [
        ("automation", "cc1", 0., 1., json!(0.5)),
        ("gesture", "position", 0., 1., json!("required")),
        ("clip", "speed_curve", 1. / 16., 16., json!("clip.speed")),
        (
            "clip",
            "stretch_curve",
            1. / 16.,
            16.,
            json!("clip.stretch"),
        ),
        ("clip", "pitch_curve", -48., 48., json!("clip.pitch")),
    ] {
        let row = rows
            .remove(&(op, id))
            .unwrap_or_else(|| panic!("{op} {id}"));
        assert_eq!(row["min"].as_f64(), Some(min), "{id}");
        assert_eq!(row["max"].as_f64(), Some(max), "{id}");
        assert_eq!(row["default"], default, "{id}");
        if op == "clip" {
            assert_eq!(row["voices"], json!(["audio"]));
            let source = default.as_str().unwrap().strip_prefix("clip.").unwrap();
            let scalar = &defs["clip"]["properties"][source];
            assert_eq!(scalar["minimum"].as_f64(), Some(min), "{source}");
            assert_eq!(scalar["maximum"].as_f64(), Some(max), "{source}");
        } else {
            assert_eq!(voices(&row["voices"]), all, "{id}");
        }
    }
    let preservation = rows.remove(&("clip", "formant_preservation")).unwrap();
    let amount = &defs["clip"]["properties"]["formant_preservation"];
    assert_eq!(preservation["voices"], json!(["audio"]));
    assert_eq!(preservation["default"], amount["default"]);
    assert_eq!(preservation["min"].as_f64(), amount["minimum"].as_f64());
    assert_eq!(preservation["max"].as_f64(), amount["maximum"].as_f64());
    let correction = rows.remove(&("clip", "correction_cents")).unwrap();
    let curve = &defs["clip"]["properties"]["correction_cents"];
    let items = &curve["items"];
    assert_eq!(correction["voices"], json!(["audio"]));
    assert_eq!(correction["unit"], "cents");
    assert_eq!(correction["scale"], "linear");
    assert_eq!(correction["time"], "10ms");
    assert_eq!(correction["max_cells"], 12_000);
    assert_eq!(correction["max_cells"], curve["maxItems"]);
    assert_eq!(items["type"], "integer");
    assert_eq!(correction["min"], items["minimum"]);
    assert_eq!(correction["max"], items["maximum"]);
    assert_eq!(correction["default"], "bypass");
    let mut instruments = all.clone();
    assert!(instruments.remove("audio"));
    assert!(instruments.remove("group"));
    assert_eq!(
        voices(&params["performance"]["stable"]["voices"]),
        instruments
    );
    let fields: BTreeSet<_> =
        "stable legato lfo_restart lfo_start glide_ms decay_ms sustain filter_attack_ms filter_decay_ms
        filter_sustain filter_release_ms filter_octaves drift scoop stack
        gear_num gear_den gear_phase gear_mix mod_attack_ms mod_decay_ms mod_sustain mod_release_ms
        mod_pitch_semitones mod_cutoff_octaves mod_resonance mod_fm_index mod_level_db fm_index
        mod_filter cutoff_tracking vel_cutoff_octaves vel_fm_index vel_mod_amount noise_level
        noise_attack_ms noise_decay_ms"
            .split_whitespace()
            .collect();
    for inventory in [&params["performance"], &defs["performance"]["properties"]] {
        assert_eq!(
            inventory
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>(),
            fields
        );
    }
    assert_eq!(
        rows[&("performance", "glide_ms")]["requires_nonzero"],
        json!({"legato":true})
    );
    for (id, unit, kind, min, max) in [
        ("gear_num", "integer", "integer", json!(1), json!(16)),
        ("gear_den", "integer", "integer", json!(1), json!(16)),
        ("gear_phase", "cycles", "number", json!(0.), json!(1.)),
        ("gear_mix", "fraction", "number", json!(0.), json!(1.)),
    ] {
        let row = rows[&("performance", id)];
        assert_eq!(row["voices"], json!(["poly", "round", "velvet"]));
        assert_eq!(row["scale"], "linear");
        assert_eq!(row["unit"], unit);
        assert_eq!(row["min"], min);
        assert_eq!(row["max"], max);
        assert_eq!(row["default"], min);
        for schema in [defs, &project_schema["schema"]["$defs"]] {
            let field = &schema["performance"]["properties"][id];
            assert_eq!(field["type"], kind);
            assert_eq!(field["minimum"], row["min"]);
            assert_eq!(field["maximum"], row["max"]);
            assert_eq!(field["default"], row["default"]);
        }
    }
    for (id, spec) in params["performance"].as_object().unwrap() {
        let row = rows
            .remove(&("performance", id.as_str()))
            .unwrap_or_else(|| panic!("performance {id}"));
        assert_eq!(row["default"], spec["default"], "{id}");
        assert_eq!(row["replaces"], "performance");
        assert_eq!(voices(&row["voices"]), voices(&spec["voices"]), "{id}");
        if spec["default"].is_boolean() {
            assert_eq!(row["choices"], json!([false, true]));
        } else {
            for field in ["min", "max", "unit", "scale"] {
                assert_eq!(row[field], spec[field], "performance {id}.{field}");
            }
        }
    }

    // Use actual serialized patches, including fields present on velvet alone.
    for group in ["layer", "synth", "drum"] {
        let ids = rows
            .iter()
            .filter(|(_, row)| row["group"] == group)
            .map(|((_, id), _)| *id);
        assert_eq!(ids.collect::<BTreeSet<_>>(), voices(&params["set"][group]));
    }
    for id in ["thickness", "pwm"] {
        assert_eq!(rows[&("set", id)]["required_in_patch"], json!(["velvet"]));
    }
    assert_eq!(
        rows[&("set", "voice")]["requires_compatible"],
        json!([
            "lanes",
            "gestures",
            "performance",
            "notes",
            "clips",
            "continuous",
            "resonators",
            "voice_processing"
        ])
    );
    assert_eq!(
        rows[&("set", "gain_db")]["default"],
        params["set"]["static_only"]["gain_db"]["default"]
    );
    let bytes = new(dir, &params["voices"]);
    let project: Value = serde_json::from_slice(&bytes).unwrap();
    // Read sparse fields via the actual loader, not guessed wire defaults.
    let loaded: phyzome::model::Project = serde_json::from_slice(&bytes).unwrap();
    for missing in ["thickness", "pwm"] {
        let mut bad = project.clone();
        let velvet = bad["layers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["voice"] == "velvet")
            .unwrap();
        velvet["synth"]
            .as_object_mut()
            .unwrap()
            .remove(missing)
            .unwrap();
        let patch: phyzome::model::Project = serde_json::from_value(bad).unwrap();
        assert!(
            patch
                .validate()
                .unwrap_err()
                .contains("velvet patch needs thickness and pwm")
        );
    }
    let mut patches = BTreeMap::<&str, BTreeMap<&str, &Value>>::new();
    for layer in project["layers"].as_array().unwrap() {
        let voice = layer["voice"].as_str().unwrap();
        for kind in ["synth", "drum"] {
            assert_eq!(layer[kind], params["patch_defaults"][voice][kind]);
            if let Some(fields) = layer[kind].as_object() {
                for (id, value) in fields {
                    patches.entry(id).or_default().insert(voice, value);
                }
            }
        }
    }
    let ops = schema["schema"]["$defs"]["edit_op"]["oneOf"]
        .as_array()
        .unwrap();
    let set = ops
        .iter()
        .find(|op| op["properties"]["op"]["const"] == "set")
        .unwrap();
    for branch in set["oneOf"].as_array().unwrap() {
        let fields = &branch["properties"];
        // The `values` branch sets several params in one op and has no
        // single `param` const; every param it covers is already walked
        // through its own single-param branch below.
        if fields.get("param").is_none() {
            continue;
        }
        // Lane targets without a field share one branch and keep their
        // `lane` row, checked above.
        if let Some(names) = fields["param"].get("enum") {
            assert_eq!(names, &params["set"]["lane"]);
            continue;
        }
        let id = fields["param"]["const"].as_str().unwrap();
        let row = rows
            .remove(&("set", id))
            .unwrap_or_else(|| panic!("set {id}"));
        check_schema_domain(row, &fields["value"]);
        let relative = matches!(id, "gain_db" | "tone");
        assert_eq!(row.get("by").is_some(), relative, "{id}");
        assert_eq!(fields.get("by").is_some(), relative, "{id}");
        if relative {
            assert_eq!(fields["by"]["type"], "number");
            assert_eq!(row["by"], fields["by"]["description"]);
        }
        if let Some(defaults) = patches.remove(id) {
            assert_eq!(
                voices(&row["voices"]),
                defaults.keys().copied().collect(),
                "{id}"
            );
            for (voice, value) in defaults {
                let default = &row["default"];
                assert_eq!(default.get(voice).unwrap_or(default), value, "{voice}.{id}");
            }
        } else if let Some((on, default)) = left_out(id) {
            // No voice's patch writes these, so the row alone says where
            // they apply.
            assert_eq!(row["voices"], on, "{id}");
            assert_eq!(row["default"], default, "{id}");
        } else {
            assert_eq!(voices(&row["voices"]), all, "{id}");
            for (layer, decoded) in project["layers"]
                .as_array()
                .unwrap()
                .iter()
                .zip(&loaded.layers)
            {
                let voice = layer["voice"].as_str().unwrap();
                let default = &row["default"];
                let value = default.get(voice).unwrap_or(default);
                match id {
                    "voice" => assert_eq!(default, "layer.voice"),
                    "width" => assert_eq!(value.as_f64(), Some(decoded.width)),
                    "bass_mono_hz" => assert_eq!(value.as_f64(), Some(decoded.bass_mono_hz)),
                    "gain_db" => {
                        let db = 20. * layer["gain"].as_f64().unwrap().log10();
                        assert!((value.as_f64().unwrap() - db).abs() < 1e-12);
                    }
                    _ => assert_eq!(value, &layer[id], "{voice}.{id}"),
                }
            }
        }
    }
    assert!(
        patches.is_empty(),
        "patch fields missing from set: {patches:?}"
    );
    assert!(rows.is_empty(), "unmatched controls: {:?}", rows.keys());
}

#[test]
fn control_edits_are_atomic_and_undoable() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let original = new(dir, &json!(["velvet", "round", "thump", "audio"]));
    let bytes = || fs::read(dir.join("p")).unwrap();
    let set = json!({"op":"set","layer":"velvet","param":"pwm","value":1});
    let lane = json!({"op":"lane","layer":"thump","lane":{
        "param":"decay_ms","points":[{"beat":0,"value":20},{"beat":1,"value":600}]}});
    let performance = json!({"op":"performance","layer":"velvet","performance":{
        "decay_ms":5000,"gear_num":16,"gear_den":3,"gear_phase":0.25,"gear_mix":1.0}});
    for id in ["gear_num", "gear_den"] {
        for value in [1.5, 3.0] {
            let bad = json!({"op":"performance","layer":"round","performance":{(id):value}});
            let err = cli(dir, &["edit", "p", &bad.to_string()], false);
            assert_eq!(err["ok"], false, "{bad}");
            assert_eq!(bytes(), original, "{bad}");
        }
    }
    let bad_edits = [
        json!({"op":"set","layer":"round","param":"pwm","value":1}),
        json!({"op":"set","layer":"velvet","param":"pwm","value":1.01}),
        json!({"op":"set","layer":"velvet","param":"lfo_wave","value":"saw"}),
        json!({"op":"lane","layer":"velvet","lane":lane["lane"]}),
        json!({"op":"lane","layer":"thump","lane":{"param":"decay_ms","points":[{"beat":0,"value":601}]}}),
        json!({"op":"performance","layer":"velvet","performance":{"decay_ms":5001}}),
        json!({"op":"performance","layer":"audio","performance":{"stable":true}}),
        json!({"op":"performance","layer":"velvet","performance":{"glide_ms":1}}),
        json!({"op":"performance","layer":"round","performance":{"gear_num":17}}),
        json!({"op":"performance","layer":"round","performance":{"gear_den":0}}),
        json!({"op":"performance","layer":"thump","performance":{"gear_num":2}}),
    ];
    let reasons = [
        "require velvet",
        "synth.pwm must be in",
        "lfo_wave expected",
        "unavailable on velvet",
        "points[0].value",
        "performance.decay_ms must be in",
        "no notes, instrument patch or performance",
        "glide_ms requires legato",
        "performance.gear_num must be in",
        "performance.gear_den must be in",
        "performance.gear_num unavailable on thump",
    ];
    assert_eq!(bad_edits.len(), reasons.len());
    for (bad, reason) in bad_edits.into_iter().zip(reasons) {
        let batch = json!([set, bad]);
        let err = cli(dir, &["edit", "p", &batch.to_string()], false);
        assert_eq!(err["ok"], false, "{bad}");
        assert!(err["error"].as_str().unwrap().contains(reason), "{err}");
        assert_eq!(bytes(), original, "{bad}");
    }
    for (bad, reason) in [
        (
            json!({"op":"set","layer":"thump","param":"voice","value":"velvet"}),
            "unavailable on velvet",
        ),
        (
            json!({"op":"gesture","layer":"thump","gesture":{"id":"move","points":[{"beat":0,"value":0}],
            "links":[{"param":"decay_ms","from":20,"to":600}]}}),
            "duplicate writer",
        ),
    ] {
        let err = cli(dir, &["edit", "p", &json!([lane, bad]).to_string()], false);
        assert!(err["error"].as_str().unwrap().contains(reason), "{err}");
        assert_eq!(bytes(), original);
    }
    let batch = json!([set, lane, {"op":"performance","layer":"velvet","performance":{"stable":true}}, performance]);
    let result = cli(dir, &["edit", "p", &batch.to_string()], true);
    assert_eq!(result["changed"], true);
    let edited: Value = serde_json::from_slice(&bytes()).unwrap();
    let layers = &edited["layers"];
    assert_eq!(layers[0]["synth"]["pwm"].as_f64(), Some(1.));
    assert!(layers[0]["performance"].get("stable").is_none());
    assert_eq!(layers[0]["performance"]["decay_ms"].as_f64(), Some(5000.));
    for id in ["gear_num", "gear_den", "gear_phase", "gear_mix"] {
        assert_eq!(layers[0]["performance"][id], performance["performance"][id]);
    }
    assert_eq!(
        layers[2]["lanes"][0]["points"][1]["value"].as_f64(),
        Some(600.)
    );
    cli(dir, &["undo", "p"], true);
    assert_eq!(bytes(), original);
}

#[test]
fn params_voice_filter_matches_the_full_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let params = cli(dir, &["params"], true);
    let all_voices = voices(&params["voices"]);
    for &voice in &all_voices {
        let filtered = cli(dir, &["params", "--voice", voice], true);
        for key in ["controls", "params"] {
            let expected: Vec<&Value> = params[key]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| {
                    row["voices"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|v| v.as_str() == Some(voice))
                })
                .collect();
            let got = filtered[key].as_array().unwrap();
            assert_eq!(got.len(), expected.len(), "{key} for {voice}");
            for (g, e) in got.iter().zip(expected) {
                assert_eq!(g, e, "{key} for {voice}");
            }
        }
        let empty = json!({});
        let patch = params["patch_defaults"].get(voice).unwrap_or(&empty);
        assert_eq!(
            filtered["patch_defaults"],
            json!({ voice: patch }),
            "{voice}"
        );
        assert_eq!(filtered["voice"], json!(voice));
        for (k, v) in params.as_object().unwrap() {
            if matches!(k.as_str(), "controls" | "params" | "patch_defaults") {
                continue;
            }
            assert_eq!(&filtered[k.as_str()], v, "{k} for {voice}");
        }
    }
    for bad in ["not_a_voice", "", "POLY"] {
        let err = cli(dir, &["params", "--voice", bad], false);
        assert_eq!(err["ok"], false, "{bad:?}");
        let message = err["error"].as_str().unwrap();
        for &voice in &all_voices {
            assert!(
                message.contains(voice),
                "{bad:?}: {message}: missing {voice}"
            );
        }
    }
}

#[test]
fn params_voice_filter_shrinks_the_reply() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let stdout_len = |args: &[&str]| {
        common::phyzome(dir)
            .args(args)
            .output()
            .unwrap()
            .stdout
            .len()
    };
    let full_len = stdout_len(&["params"]);
    println!("params: {full_len} bytes");
    let params = cli(dir, &["params"], true);
    for &voice in &voices(&params["voices"]) {
        let len = stdout_len(&["params", "--voice", voice]);
        println!("params --voice {voice}: {len} bytes");
        assert!(
            len < full_len,
            "params --voice {voice}: {len} >= {full_len}"
        );
    }
}
