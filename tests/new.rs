//! `new`, `schema`, the layer and length ops, and errors that say where.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(dir: &Path, args: &[&str]) -> Result<Value, String> {
    let out = common::phyzome(dir).args(args).output().unwrap();
    if out.status.success() {
        assert!(
            out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        assert!(out.stdout.is_empty());
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(error["ok"], false);
        Err(error["error"].as_str().unwrap().to_string())
    }
}

fn ok(dir: &Path, args: &[&str]) -> Value {
    run(dir, args).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

fn err(dir: &Path, args: &[&str]) -> String {
    run(dir, args).expect_err(&format!("{args:?} was accepted"))
}

fn request() -> Value {
    json!({"title": "First light", "bpm": 96, "beats": 64, "seed": 7,
           "layers": [{"id": "pad", "voice": "pad", "gain": 0.6},
                      {"id": "bass", "voice": "round"},
                      {"id": "kit", "voice": "thump"}]})
}

#[test]
fn video_reference_tracks_elapsed_time_and_round_trips_history() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let file = dir.join("song");
    let mut req = request();
    req["bpm"] = json!(120);
    ok(dir, &["new", "song", &req.to_string()]);
    let original = fs::read(&file).unwrap();
    let cues = || ok(dir, &["cues", "song"]);
    let legacy = cues();
    assert!(legacy.get("video").is_none());
    assert!(legacy["beats"][0].get("video_ms").is_none());
    let set = r#"{"op":"video","path":"media/Scene 01.mov","offset_ms":-500}"#;
    assert_eq!(
        ok(dir, &["diff", "song", set])["changes"][0]["path"],
        "/video"
    );
    assert_eq!(fs::read(&file).unwrap(), original);
    ok(dir, &["edit", "song", set]);
    let saved = fs::read(&file).unwrap();
    assert_eq!(ok(dir, &["edit", "song", set])["changed"], false);
    let sheet = cues();
    assert_eq!(
        sheet["video"],
        json!({"path":"media/Scene 01.mov","offset_ms":-500})
    );
    assert_eq!(sheet["beats"][0].get("video_ms"), Some(&Value::Null));
    assert_eq!(sheet["beats"][1]["video_ms"], 0);
    assert_eq!(sheet["beats"][2]["video_ms"], 500);
    ok(dir, &["undo", "song"]);
    assert_eq!(fs::read(&file).unwrap(), original);
    ok(dir, &["redo", "song"]);
    assert_eq!(fs::read(&file).unwrap(), saved);
    ok(dir, &["take", "song", "save", "cut"]);
    ok(dir, &["midi", "song", "score.mid"]);
    ok(dir, &["import", "score.mid", "copy"]);
    assert_eq!(ok(dir, &["inspect", "copy"])["video"], sheet["video"]);
    ok(dir, &["edit", "song", r#"{"op":"clear_video"}"#]);
    assert_eq!(fs::read(&file).unwrap(), original);
    assert_eq!(cues(), legacy);
    let takes = ok(dir, &["take", "song", "list"]);
    assert_eq!(takes["takes"][0]["differs"]["project"], json!(["video"]));
    assert_eq!(takes["takes"][0]["mixable"], true);
    let batch = json!([
        {"op":"video","path":"clip.webm","offset_ms":250},
        {"op":"tempo","bpm":120,"tempo_map":[{"beat":1,"bpm":60}]}
    ]);
    ok(dir, &["edit", "song", &batch.to_string()]);
    let sheet = cues();
    assert_eq!(sheet["beats"][0]["video_ms"], 250);
    assert_eq!(sheet["beats"][2]["video_ms"], 1750);
}

#[test]
fn video_refusals_are_atomic_on_edit_and_strict_on_load() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    ok(dir, &["new", "song", &request().to_string()]);
    let original = fs::read(dir.join("song")).unwrap();
    let mut project: Value = serde_json::from_slice(&original).unwrap();
    let mut inspect = |video: &Value| {
        project["video"] = video.clone();
        fs::write(dir.join("candidate"), project.to_string()).unwrap();
        run(dir, &["inspect", "candidate"])
    };
    let edit = |mut op: Value| {
        op["op"] = json!("video");
        let batch = json!([{"op":"tempo","bpm":120},op]);
        run(dir, &["edit", "song", &batch.to_string()])
    };
    let valid = json!({"path":"video/clip.mp4","offset_ms":100});
    assert_eq!(inspect(&valid).unwrap()["video"], valid);
    let traversal = "video path must not contain . or .. components";
    for (bad, reason) in [
        (json!({"path":"../outside.mp4","offset_ms":100}), traversal),
        (
            json!({"path":"video/../../outside.mov","offset_ms":-100}),
            traversal,
        ),
        (
            json!({"path":"clip.webm","offset_ms":1.5}),
            "offset_ms must be an integer",
        ),
        (
            json!({"path":"clip.webm","offset_ms":2147483648_i64}),
            "offset_ms must be in -2147483648..=2147483647",
        ),
        (json!({"path":"clip.webm"}), "missing field `offset_ms`"),
        (
            json!({"path":"clip.webm","offset_ms":0,"extra":true}),
            "unknown field `extra`",
        ),
    ] {
        let load_error = inspect(&bad).unwrap_err();
        assert!(load_error.contains(reason), "{bad}: {load_error}");
        let edit_error = edit(bad.clone()).unwrap_err();
        assert!(edit_error.contains(reason), "{bad}: {edit_error}");
        assert_eq!(fs::read(dir.join("song")).unwrap(), original);
    }
    for bad in [json!(null), json!(["clip.webm", 0])] {
        inspect(&bad).unwrap_err();
    }
    assert_eq!(edit(valid.clone()).unwrap()["changed"], true);
    let saved = ok(dir, &["inspect", "song"]);
    assert_eq!(saved["video"], valid);
    assert_eq!(saved["bpm"].as_f64(), Some(120.));
}

#[test]
fn new_writes_the_same_valid_empty_project_every_time() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let req = request().to_string();
    let a = ok(dir, &["new", "a.json", &req]);
    let b = ok(dir, &["new", "b.json", &req]);
    let bytes = fs::read(dir.join("a.json")).unwrap();
    assert_eq!(bytes, fs::read(dir.join("b.json")).unwrap());
    assert_eq!(a["revision"], b["revision"]);
    assert_eq!(
        (a["ok"].clone(), a["command"].clone()),
        (json!(true), json!("new"))
    );
    assert_eq!(a["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        (a["bpm"].as_f64(), a["beats"].as_f64()),
        (Some(96.), Some(64.))
    );
    assert_eq!(
        (a["frames"].as_u64(), a["seconds"].as_f64()),
        (Some(1_920_000), Some(40.))
    );
    // The file is what inspect prints, and its revision is the response's.
    let file: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(ok(dir, &["inspect", "a.json"]), file);
    assert_eq!(
        ok(dir, &["inspect", "a.json", "--revision"])["revision"],
        a["revision"]
    );
    assert_eq!(file["version"], 1, "the format version, not the tool's");
    // No music: no notes, automation or curves; the voice's own patch.
    let params = ok(dir, &["params"]);
    for layer in file["layers"].as_array().unwrap() {
        assert_eq!(layer["notes"], json!([]));
        assert_eq!(layer["automation"], json!([]));
        assert_eq!(layer["mute"], false);
        for key in ["lanes", "gestures", "performance", "width", "bass_mono_hz"] {
            assert!(layer.get(key).is_none(), "{key}");
        }
        let patch = &params["patch_defaults"][layer["voice"].as_str().unwrap()];
        for kind in ["synth", "drum"] {
            assert_eq!(layer.get(kind), patch.get(kind), "{kind}");
        }
    }
    // Defaults per voice, as `schema new` documents them; given values win.
    let defaults = ok(dir, &["schema", "new"])["defaults"].clone();
    let bass = &file["layers"][1];
    for key in ["gain", "pan", "tone", "space"] {
        assert_eq!(bass[key], defaults["voices"]["round"][key], "{key}");
    }
    assert_eq!(file["layers"][0]["gain"], 0.6);
    assert_eq!(file["layers"][0]["tone"], defaults["voices"]["pad"]["tone"]);
    // MIDI and back: the same bytes.
    ok(dir, &["midi", "a.json", "a.mid"]);
    ok(dir, &["import", "a.mid", "back.json"]);
    assert_eq!(fs::read(dir.join("back.json")).unwrap(), bytes);
    // The seed defaults to 0; bars of beats_per_bar give beats.
    let r = ok(
        dir,
        &[
            "new",
            "bars.json",
            r#"{"title":"Bars","bpm":120,"bars":8,"beats_per_bar":3,"layers":[{"id":"keys","voice":"poly"}]}"#,
        ],
    );
    assert_eq!(
        (r["beats"].as_f64(), r["seed"].as_u64(), r["bars"].as_u64()),
        (Some(24.), Some(0), Some(8))
    );
    assert_eq!(r["seconds"], 12.);
}

#[test]
fn new_refuses_without_writing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let req = request().to_string();
    ok(dir, &["new", "a.json", &req]);
    let before = fs::read(dir.join("a.json")).unwrap();
    assert!(err(dir, &["new", "a.json", &req]).contains("exists"));
    assert_eq!(fs::read(dir.join("a.json")).unwrap(), before);
    for name in [".a.phyzome-undo", ".phyzome-export"] {
        assert!(err(dir, &["new", name, &req]).contains("reserved"));
        assert!(!dir.join(name).exists());
    }
    fs::write(dir.join(".old.json.phyzome-undo"), "{}").unwrap();
    assert!(err(dir, &["new", "old.json", &req]).contains("fresh filename"));
    ok(dir, &["render", "a.json", "out"]);
    assert!(err(dir, &["new", "out/b.json", &req]).contains("inside an export"));
    for (bad, why) in [
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "layers": []}),
            "add_layer",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "bars": 2, "layers": [{"id": "a", "voice": "pad"}]}),
            "not both",
        ),
        (
            json!({"title": "t", "bpm": 90, "layers": [{"id": "a", "voice": "pad"}]}),
            "missing the length",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "beats_per_bar": 3, "layers": [{"id": "a", "voice": "pad"}]}),
            "goes with bars",
        ),
        (
            json!({"title": "t", "bpm": 90, "bars": 136, "layers": [{"id": "a", "voice": "pad"}]}),
            "bars: 136 bars of 4 beats is 544 beats",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "layers": [{"id": "a", "voice": "flute"}]}),
            "layers[0] (a): voice: unknown voice: \"flute\"; allowed: kick",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "layers": [{"id": "a", "voice": "pad"}, {"id": "a", "voice": "round"}]}),
            "layers[1]: invalid or duplicate layer id: \"a\" is already used by layers[0]",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "layers": [{"id": "a", "voice": "pad", "gain": 3}]}),
            "layers[0] (a): gain must be in 0..=2, got 3",
        ),
        (
            json!({"title": "t", "bpm": 20, "beats": 8, "layers": [{"id": "a", "voice": "pad"}]}),
            "bpm must be in 30..=300, got 20",
        ),
        (
            json!({"title": "t", "bpm": 90, "beats": 8, "colour": 1, "layers": [{"id": "a", "voice": "pad"}]}),
            "unknown field `colour`; allowed fields: bars, beats, beats_per_bar, bpm, layers, seed, title",
        ),
    ] {
        let e = err(dir, &["new", "n.json", &bad.to_string()]);
        assert!(e.starts_with("invalid new request: "), "{e}");
        assert!(e.contains(why), "{bad}: {e}");
        assert!(!dir.join("n.json").exists());
    }
}

#[test]
fn layers_and_length_change_by_command_and_undo_to_new() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let created = ok(
        dir,
        &[
            "new",
            "s.json",
            r#"{"title":"S","bpm":120,"beats":16,"layers":[{"id":"sketch","voice":"pad"}]}"#,
        ],
    );
    let original = fs::read(dir.join("s.json")).unwrap();
    // The only layer cannot go; a guarded add and remove replaces it.
    assert!(
        err(
            dir,
            &[
                "edit",
                "s.json",
                r#"{"op":"remove_layer","layer":"sketch"}"#
            ]
        )
        .contains("only layer")
    );
    let rev = created["revision"].as_str().unwrap();
    let r = ok(
        dir,
        &[
            "edit",
            "s.json",
            r#"[{"op":"add_layer","id":"keys","voice":"velvet","pan":0.2},{"op":"remove_layer","layer":"sketch"}]"#,
            "--if-match",
            rev,
        ],
    );
    let p = ok(dir, &["inspect", "s.json"]);
    assert_eq!(p["layers"].as_array().unwrap().len(), 1);
    assert_eq!(p["layers"][0]["id"], "keys");
    assert_eq!(p["layers"][0]["pan"], 0.2);
    assert!(p["layers"][0]["synth"]["thickness"].is_number());
    // Duplicate ids, a 33rd layer, and a length the notes do not fit are refused.
    assert!(
        err(
            dir,
            &[
                "edit",
                "s.json",
                r#"{"op":"add_layer","id":"keys","voice":"pad"}"#
            ]
        )
        .contains("already used by layers[0]")
    );
    let many: Vec<Value> = (0..32)
        .map(|i| json!({"op":"add_layer","id":format!("l{i}"),"voice":"tick"}))
        .collect();
    assert!(
        err(dir, &["edit", "s.json", &json!(many).to_string()])
            .contains("op 31 (add_layer): expected 1..=32 layers")
    );
    ok(
        dir,
        &[
            "edit",
            "s.json",
            r#"{"op":"insert","layer":"keys","note":{"beat":12,"len":4,"key":60,"vel":80}}"#,
        ],
    );
    let e = err(dir, &["edit", "s.json", r#"{"op":"length","beats":14}"#]);
    assert!(
        e.contains(
            "op 0 (length): layers[0] (keys): invalid note 0 (notes[0]): the note ends at beat 16"
        ),
        "{e}"
    );
    let e = err(dir, &["edit", "s.json", r#"{"op":"length","beats":721}"#]);
    assert!(
        e.contains("beats must be in 0.0020833333333333333..=720"),
        "{e}"
    );
    ok(dir, &["edit", "s.json", r#"{"op":"length","beats":32}"#]);
    assert_eq!(ok(dir, &["inspect", "s.json"])["beats"], 32.);
    // A lock protects the set of layers and the length.
    ok(
        dir,
        &[
            "edit",
            "s.json",
            r#"{"op":"lock","lock":{"id":"keep","kind":"layer","layer":"keys"}}"#,
        ],
    );
    assert!(
        err(
            dir,
            &[
                "edit",
                "s.json",
                r#"{"op":"add_layer","id":"more","voice":"pad"}"#
            ]
        )
        .contains("lock keep requires the same layers")
    );
    assert!(
        err(dir, &["edit", "s.json", r#"{"op":"length","beats":16}"#])
            .contains("lock keep protects tempo, length and seed")
    );
    for _ in 0..4 {
        ok(dir, &["undo", "s.json"]);
    }
    assert_eq!(fs::read(dir.join("s.json")).unwrap(), original);
    assert!(err(dir, &["undo", "s.json"]).contains("nothing to undo"));
    assert_ne!(r["revision"], created["revision"]);
}

#[test]
fn schema_lists_every_input_and_names_the_two_versions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let all = ok(dir, &["schema"]);
    assert_eq!(all["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(all["format_version"], 1);
    let names: Vec<&str> = all["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "project", "new", "edit", "recipes", "suggest", "preview", "audition", "fit",
            "fit_file", "deliver", "cues", "take_mix", "snap"
        ]
    );
    assert_eq!(all["limits"]["layers"], 32);
    assert!(all["notes"].as_array().unwrap().len() > 5);
    let one = ok(dir, &["schema", "edit", "full"]);
    assert_eq!(one["schema"], all["inputs"]["edit"]["schema"]);
    assert_eq!(one["name"], "edit");
    let project = &all["inputs"]["project"]["schema"];
    assert!(
        project["properties"]["version"]["description"]
            .as_str()
            .unwrap()
            .contains("Not the tool version")
    );
    assert!(err(dir, &["schema", "nope"]).contains("the names are project, new, edit"));
}

#[test]
fn errors_say_where_and_what_is_allowed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    ok(dir, &["new", "p.json", &request().to_string()]);
    let before = fs::read(dir.join("p.json")).unwrap();
    for (op, want) in [
        (
            json!({"op":"set","layer":"bass","param":"drive","value":1.4}),
            "op 0 (set): layers[1] (bass): synth.drive must be in 0..=1, got 1.4",
        ),
        (
            json!({"op":"set","layer":"kit","param":"drive","value":0.4}),
            "op 0 (set): param: drive expected a poly, round or velvet voice; this layer's voice is thump",
        ),
        (
            json!({"op":"set","layer":"bass","param":"lfo_wave","value":"saw"}),
            "op 0 (set): value: lfo_wave expected a string, one of sine, triangle, square, sample_hold, smooth_random, got string \"saw\"",
        ),
        (
            json!({"op":"set","layer":"bass","param":"colour","value":1}),
            "op 0 (set): param: unknown parameter: colour; allowed: gain",
        ),
        (
            json!({"op":"set","layer":"drums","param":"gain","value":1}),
            "op 0 (set): layer: unknown layer: drums; the layers are pad, bass, kit",
        ),
        (
            json!([{"op":"tempo","bpm":100},{"op":"insert","layer":"pad","note":{"beat":4,"len":1,"key":60,"vel":0}}]),
            "op 1 (insert): layers[0] (pad): invalid note 0 (notes[0]): vel must be in 1..=127, got 0",
        ),
        (
            json!({"op":"insert","layer":"pad","note":{"beat":4,"len":1,"key":60}}),
            "invalid edit: op 0 (insert): note: missing field `vel`; required: beat, len, key, vel",
        ),
        (
            json!({"op":"lane","layer":"bass","lane":{"param":"cutoff_hz","points":[{"beat":0,"value":20}]}}),
            "op 0 (lane): layers[1] (bass): lanes[0] (cutoff_hz): points[0].value (the range of cutoff_hz) must be in 35..=16000, got 20",
        ),
        (
            json!({"op":"lane","layer":"bass","lane":{"param":"cutof_hz","points":[]}}),
            "invalid edit: op 0 (lane): lane.param: unknown variant \"cutof_hz\"; allowed: \"tone\"",
        ),
        (
            json!({"op":"pattern","pattern":{"layer":"pad","start":0,"end":8,"step":1,"key":60,"vary":20}}),
            "op 0 (pattern): pattern.vary must be in 0..=12, got 20",
        ),
    ] {
        let e = err(dir, &["edit", "p.json", &op.to_string()]);
        assert!(e.contains(want), "{op}:\n{e}\nwanted {want}");
        assert_eq!(fs::read(dir.join("p.json")).unwrap(), before);
    }
    // A JSON syntax slip is called a syntax error, never an op's content
    // (a missing brace must not read as a complaint about a field named `key`).
    for (text, want) in [
        (
            r#"[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":8,"step":1,"key":60,"vel":80},{"op":"set","layer":"bass","param":"gain","value":0.5}]"#,
            "invalid edit: JSON syntax error: an object key was expected here; a brace or bracket may be unclosed or misplaced",
        ),
        (
            r#"{"op":"set","layer":"bass","param":"gain","value":0.5,}"#,
            "invalid edit: JSON syntax error: a comma before a closing brace or bracket is not allowed",
        ),
        (
            r#"{'op':'set'}"#,
            "invalid edit: JSON syntax error: an object key was expected here",
        ),
    ] {
        let e = err(dir, &["edit", "p.json", text]);
        assert!(e.contains(want), "{text}:\n{e}\nwanted {want}");
        assert!(
            e.contains(" at line 1 column ") && !e.contains("op 0"),
            "{e}"
        );
        assert_eq!(fs::read(dir.join("p.json")).unwrap(), before);
    }
    let e = err(
        dir,
        &[
            "new",
            "q.json",
            r#"{"title":"t","bpm":90,"bars":4 "layers":[]}"#,
        ],
    );
    assert!(
        e.starts_with(
            "invalid new request: JSON syntax error: a comma or a closing brace was expected here"
        ),
        "{e}"
    );
    // A project file: the layer, the field and the range.
    let mut p: Value = serde_json::from_slice(&before).unwrap();
    p["layers"][1]["synth"]["drive"] = json!(1.4);
    fs::write(dir.join("bad.json"), p.to_string()).unwrap();
    assert_eq!(
        err(dir, &["inspect", "bad.json"]),
        "layers[1] (bass): synth.drive must be in 0..=1, got 1.4"
    );
    p["layers"][1]["synth"]["lfo_target"] = json!("gain");
    fs::write(dir.join("bad.json"), p.to_string()).unwrap();
    let e = err(dir, &["inspect", "bad.json"]);
    assert!(e.starts_with("invalid project: layers[1] (bass): synth.lfo_target: unknown variant \"gain\"; allowed: \"filter\", \"pitch\""), "{e}");
}

/// The located finding and serde's line and column describe the same problem.
#[test]
fn an_error_names_the_problem_serde_stopped_at() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let column = |text: &str, needle: &str| text.find(needle).unwrap() + needle.len();
    for (request, want, end_of) in [
        // Two problems, both orders: the first in the input is named.
        (
            r#"{"title":"t","bpm":"x","beats":"y","layers":[{"id":"a","voice":"pad"}]}"#,
            "bpm must be a number",
            r#""bpm":"x""#,
        ),
        (
            r#"{"title":"t","beats":"y","bpm":"x","layers":[{"id":"a","voice":"pad"}]}"#,
            "beats must be a number",
            r#""beats":"y""#,
        ),
        // Three: a range serde does not check comes first, then two shapes.
        (
            r#"{"title":"t","bpm":1000,"seed":"s","beats":"y","layers":[{"id":"a","voice":"pad"}]}"#,
            "seed must be an integer",
            r#""seed":"s""#,
        ),
        // Nested, in a later array element, in input order.
        (
            r#"{"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":"pad"},{"id":"b","voice":"pad","pan":"left","gain":"loud"}]}"#,
            "layers[1] (b): pan must be a number",
            r#""pan":"left""#,
        ),
        (
            r#"{"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":"pad"},{"id":"b","voice":"pad","gain":"loud","pan":"left"}]}"#,
            "layers[1] (b): gain must be a number",
            r#""gain":"loud""#,
        ),
        // An unknown field before a wrong value.
        (
            r#"{"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":"pad","gian":1,"pan":"x"}]}"#,
            "layers[0] (a): unknown field `gian`",
            r#""gian""#,
        ),
    ] {
        let e = err(dir, &["new", "n.json", request]);
        let col = column(request, end_of);
        assert!(e.contains(want), "{request}\n{e}");
        assert!(
            e.ends_with(&format!("(at line 1, column {col})")),
            "{request}\n{e}\nwanted column {col}"
        );
    }
    ok(dir, &["new", "p.json", &request().to_string()]);
    // A later op of a batch: serde stops at the end of the op it buffered;
    // the first problem inside it, in input order, is named.
    for (ops, want) in [
        (
            r#"[{"op":"tempo","bpm":100},{"op":"insert","layer":"pad","note":{"beat":"x","len":1,"key":300,"vel":1}}]"#,
            "op 1 (insert): note.beat must be a number",
        ),
        (
            r#"[{"op":"tempo","bpm":100},{"op":"insert","layer":"pad","note":{"key":300,"len":1,"beat":"x","vel":1}}]"#,
            "op 1 (insert): note.key must be in 0..=127, got 300",
        ),
        (
            r#"[{"op":"tempo","bpm":100},{"op":"tempo","bpm":"fast"},{"op":"insert","layer":"pad"}]"#,
            "op 1 (tempo): bpm must be a number",
        ),
    ] {
        let e = err(dir, &["edit", "p.json", ops]);
        assert!(
            e.starts_with(&format!("invalid edit: {want}")),
            "{ops}\n{e}"
        );
    }
    // A key given twice is reported as serde reports it, with its place.
    let e = err(
        dir,
        &[
            "new",
            "d.json",
            r#"{"title":"t","bpm":120,"bpm":120,"beats":800,"layers":[{"id":"a","voice":"pad"}]}"#,
        ],
    );
    assert!(
        e.starts_with("invalid new request: duplicate field `bpm`"),
        "{e}"
    );
    let e = err(
        dir,
        &[
            "new",
            "d.json",
            r#"{"title":"t","bpm":120,"beats":8,"layers":[{"id":"a","voice":"pad","gain":1,"gain":3}]}"#,
        ],
    );
    assert!(
        e.starts_with("invalid new request: layers[0] (a): duplicate field `gain`"),
        "{e}"
    );
    let e = err(
        dir,
        &[
            "edit",
            "p.json",
            r#"[{"op":"tempo","bpm":100},{"op":"insert","layer":"pad","op":"tempo"}]"#,
        ],
    );
    assert!(
        e.starts_with("invalid edit: op 1 (tempo): duplicate field `op`"),
        "{e}"
    );
}

/// Caller input repeated in a message is cut to 64 characters.
#[test]
fn errors_do_not_echo_huge_values() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    ok(dir, &["new", "p.json", &request().to_string()]);
    let huge = "q".repeat(60_000);
    for args in [
        vec!["new".to_string(), "n.json".into(), json!({"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":huge}]}).to_string()],
        vec!["new".into(), "n.json".into(), json!({"title":"t","bpm":90,"beats":8,"layers":[{"id":huge,"voice":"pad"}]}).to_string()],
        vec!["new".into(), "n.json".into(), json!({"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":"pad",huge.clone():1}]}).to_string()],
        vec!["edit".into(), "p.json".into(), json!({"op":"set","layer":huge,"param":"gain","value":1}).to_string()],
        vec!["edit".into(), "p.json".into(), json!({"op":"set","layer":"pad","param":huge,"value":1}).to_string()],
        vec!["edit".into(), "p.json".into(), json!({"op":huge}).to_string()],
        vec!["edit".into(), "p.json".into(), json!({"op":"remove_gesture","layer":"pad","id":huge}).to_string()],
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let e = err(dir, &args);
        assert!(e.len() < 2000, "{} bytes: {}", e.len(), &e[..300]);
    }
}

/// A lock refuses layer and length changes with its name and the remedy.
#[test]
fn a_lock_refusal_says_what_to_do() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    ok(dir, &["new", "p.json", &request().to_string()]);
    ok(
        dir,
        &[
            "edit",
            "p.json",
            r#"{"op":"lock","lock":{"id":"lay","kind":"layer","layer":"bass"}}"#,
        ],
    );
    for (op, rule) in [
        (
            r#"{"op":"remove_layer","layer":"bass"}"#,
            "cannot remove layer bass: lock lay requires the same layers",
        ),
        (
            r#"{"op":"remove_layer","layer":"kit"}"#,
            "cannot remove layer kit: lock lay requires the same layers",
        ),
        (
            r#"{"op":"add_layer","id":"more","voice":"pad"}"#,
            "cannot add a layer: lock lay requires the same layers",
        ),
        (
            r#"{"op":"length","beats":32}"#,
            "cannot change the length: lock lay protects tempo, length and seed",
        ),
        (
            r#"{"op":"tempo","bpm":100}"#,
            "lock lay protects tempo, length and seed",
        ),
    ] {
        let e = err(dir, &["edit", "p.json", op]);
        assert!(e.contains(rule) && e.contains(r#"unlock lay first, which can be an earlier op of the same batch ({"op":"unlock","id":"lay"})"#), "{e}");
        assert!(!e.contains("unknown lock layer"), "{e}");
    }
    // Unlocking first in the same batch works; sections and motifs stay.
    ok(
        dir,
        &[
            "edit",
            "p.json",
            r#"[{"op":"section","section":{"id":"all","start":0,"end":64}},{"op":"unlock","id":"lay"},{"op":"remove_layer","layer":"bass"}]"#,
        ],
    );
    let p = ok(dir, &["inspect", "p.json"]);
    assert_eq!(p["memory"]["sections"][0]["id"], "all");
    assert!(
        p["layers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|l| l["id"] != "bass")
    );
}

/// Recipe refusals name the request value, not the recipe's test project.
#[test]
fn a_recipe_refusal_names_the_value() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let e = err(
        dir,
        &[
            "recipes",
            r#"{"id":"tone_answer","layer":"a","start":0,"end":4,"values":{"remaining":-3}}"#,
        ],
    );
    assert!(
        e.starts_with(
            "tone_answer: values.remaining = -3: gestures[0] (tone_answer): points[3].value"
        ),
        "{e}"
    );
    assert!(!e.contains("layers[0]") && !e.contains("op 0"), "{e}");
    let e = err(
        dir,
        &[
            "recipes",
            r#"{"id":"soft_anchor","layer":"a","values":{"vel":10,"key":200}}"#,
        ],
    );
    assert!(
        e.starts_with("soft_anchor: values.key = 200: pattern.key must be in 0..=127"),
        "{e}"
    );
    let e = err(
        dir,
        &[
            "recipes",
            r#"{"id":"phrase_arp","layer":"a","start":0,"end":1800.5}"#,
        ],
    );
    assert!(
        e.contains("end <= 1800 beats, got start 0, end 1800.5"),
        "{e}"
    );
    let e = err(
        dir,
        &["edit", "/nonexistent", r#"[{"op":"tempo","bpm":100}, 5]"#],
    );
    assert!(!e.is_empty());
}
