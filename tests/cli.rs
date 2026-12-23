mod common;

use phyzome::model::Note;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::symlink, path::Path};

fn run(dir: &Path, args: &[&str], success: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    if success {
        assert!(out.stderr.is_empty());
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        assert!(out.stdout.is_empty());
        let error: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert!(error["error"].is_string());
        error
    }
}

/// BLAKE3 of two test scores (tests/scores, written by the binary). A
/// deliberate change to a test score changes its digest here.
const ENSEMBLE: &str = "239b655dd9da75b0ee42d669c7b01b535bbda45c137c48196925f4bd750c6691";
const ANALOG: &str = "9ab76bee1b40fb7d30d1de3ff4e94f799f1b4cd789fe3ab6acf7abd35f5d98c1";

/// A one-layer project for `new`, where a test needs a project file to be
/// written (or refused) and its content does not matter.
const PIECE: &str = r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"bass","voice":"bass"}]}"#;

fn digest(path: &Path) -> String {
    blake3::hash(&fs::read(path).unwrap()).to_hex().to_string()
}

const SET: &str = r#"{"op":"set","layer":"bass","param":"gain","value":0.6}"#;

/// Point PHYZOME_TEST_VOLUME at a scratch directory on the volume under test.
#[test]
fn storage_round_trip() {
    let tmp = match std::env::var_os("PHYZOME_TEST_VOLUME") {
        Some(path) => tempfile::tempdir_in(path),
        None => tempfile::tempdir(),
    }
    .unwrap();
    let dir = tmp.path();
    let score = dir.join("p");
    run(dir, &["new", "p", PIECE], true);
    let original = digest(&score);
    run(dir, &["new", "p", PIECE], false);
    assert_eq!(digest(&score), original);
    let cursor = run(dir, &["watch", "p"], true);
    let note = r#"{"op":"insert","layer":"bass","note":{"beat":0,"len":2,"key":45,"vel":90}}"#;
    run(dir, &["edit", "p", note], true);
    let edited = digest(&score);
    assert_ne!(edited, original);
    run(dir, &["undo", "p"], true);
    assert_eq!(digest(&score), original);
    run(dir, &["redo", "p"], true);
    assert_eq!(digest(&score), edited);
    let replay = run(
        dir,
        &["watch", "p", "--since", cursor["cursor"].as_str().unwrap()],
        true,
    );
    assert_eq!(replay["events"].as_array().unwrap().len(), 3, "{replay}");
    run(dir, &["take", "p", "save", "a"], true);
    run(dir, &["undo", "p"], true);
    run(dir, &["take", "p", "save", "a"], false);
    run(dir, &["take", "p", "restore", "a"], true);
    assert_eq!(digest(&score), edited);
    run(dir, &["midi", "p", "p.mid"], true);
    run(dir, &["render", "p", "print"], true);
    assert_eq!(
        digest(&dir.join("p.mid")),
        digest(&dir.join("print/song.mid"))
    );
    run(
        dir,
        &[
            "audition",
            "p",
            "pair",
            r#"{"compare":["a","@current"],"aligned":true,"match":false}"#,
        ],
        true,
    );
    for name in [
        "print/mix.wav",
        "print/stems/bass.wav",
        "pair/A.wav",
        "pair/B.wav",
    ] {
        let bytes = fs::read(dir.join(name)).unwrap();
        assert!(bytes.len() > 44 && bytes.starts_with(b"RIFF"));
    }
    assert_eq!(
        digest(&dir.join("pair/A.wav")),
        digest(&dir.join("pair/B.wav"))
    );
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "requires PHYZOME_TEST_VOLUME on a FAT-family volume"]
fn storage_companion_collision() {
    let root = std::env::var_os("PHYZOME_TEST_VOLUME").expect("set PHYZOME_TEST_VOLUME");
    // Use a FAT-family test volume: macOS may create ._NAME on our behalf.
    let tmp = tempfile::tempdir_in(root).unwrap();
    let dir = tmp.path();
    common::copy_score(dir, "analog", "p");
    for (name, args) in [
        (".p.phyzome-takes", &["take", "p", "save", "a"][..]),
        ("p.mid", &["midi", "p", "p.mid"]),
        ("print", &["render", "p", "print"]),
    ] {
        let companion = dir.join(format!("._{name}"));
        fs::write(&companion, b"foreign").unwrap();
        let output = common::phyzome(dir).args(args).output().unwrap();
        assert!(fs::read(&companion).unwrap() == b"foreign", "{name}");
        assert!(!output.status.success());
        assert!(!dir.join(name).exists());
    }
}

#[test]
fn test_scores_and_synth_settings_survive_midi() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "v");
    common::copy_score(dir, "analog", "s");
    // There is no built-in score to write.
    let gone = run(dir, &["demo", "other"], false);
    assert!(
        gone["error"]
            .as_str()
            .unwrap()
            .contains("unknown command: demo"),
        "{gone}"
    );
    assert!(!dir.join("other").exists());
    // The test scores are pinned by digest: a test below that relies on
    // their content notices a change.
    assert_eq!(
        digest(&dir.join("v")),
        ENSEMBLE,
        "tests/scores/ensemble.json changed"
    );
    assert_eq!(
        digest(&dir.join("s")),
        ANALOG,
        "tests/scores/analog.json changed"
    );
    let score = run(dir, &["inspect", "s"], true);
    assert_eq!(score["bpm"], 96.);
    assert_eq!(score["beats"], 16.);
    assert_eq!(score["version"], 1);
    let layers = score["layers"].as_array().unwrap();
    let poly = layers.iter().find(|l| l["id"] == "poly").unwrap();
    assert_eq!(poly["voice"], "poly");
    assert!(poly["synth"]["lfo_hz"].as_f64().unwrap() > 0.08);
    assert!(poly["synth"]["lfo_depth"].as_f64().unwrap() > 0.);
    for layer in layers {
        assert_eq!(
            layer.get("synth").is_some(),
            matches!(layer["voice"].as_str(), Some("round" | "poly" | "velvet"))
        );
        for note in layer["notes"].as_array().unwrap() {
            assert_eq!((note["beat"].as_f64().unwrap() * 2.).fract(), 0.);
        }
    }
    run(dir, &["midi", "s", "s.mid"], true);
    run(dir, &["import", "s.mid", "back"], true);
    assert_eq!(
        fs::read(dir.join("s")).unwrap(),
        common::without_record(&fs::read(dir.join("back")).unwrap())
    );
}

#[test]
fn synth_edits_defaults_bounds_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    let set = |param: &str, value: Value, ok| {
        let op = json!({"op":"set","layer":"kick","param":param,"value":value});
        run(dir, &["edit", "p", &op.to_string()], ok);
    };
    let read = || fs::read(dir.join("p")).unwrap();
    let original = read();
    set("drive", json!(0.4), false);
    assert_eq!(original, read());
    set("voice", json!("poly"), true);
    let inspect = || run(dir, &["inspect", "p"], true)["layers"][0].clone();
    let defaults = inspect()["synth"].clone();
    assert_eq!(
        defaults,
        json!({"lfo_hz":0.18,"lfo_depth":0.28,"lfo_target":"filter","lfo_wave":"sine","detune_cents":7.,"attack_ms":36.,"release_ms":420.,"drive":0.5})
    );
    let before = read();
    for (param, value) in [
        ("lfo_hz", json!(0.009)),
        ("lfo_hz", json!(30.1)),
        ("lfo_depth", json!(1.1)),
        ("lfo_wave", json!("saw")),
        ("lfo_wave", json!({"sine": null})),
        ("lfo_target", json!("gain")),
        ("detune_cents", json!(-1)),
        ("drive", json!(true)),
        ("drive", json!(-0.01)),
        ("attack_ms", json!(0)),
        ("release_ms", json!(3001)),
    ] {
        set(param, value, false);
    }
    assert_eq!(before, read());
    let mut manual: Value = serde_json::from_slice(&before).unwrap();
    let path = dir.join("manual");
    manual["layers"][0]["synth"]["lfo_hz"] = json!(0);
    fs::write(&path, manual.to_string()).unwrap();
    run(dir, &["inspect", "manual"], false);
    manual["layers"][0]["synth"] = Value::Null;
    fs::write(&path, manual.to_string()).unwrap();
    run(dir, &["inspect", "manual"], false);
    manual["layers"][0].as_object_mut().unwrap().remove("synth");
    fs::write(&path, manual.to_string()).unwrap();
    assert_eq!(
        run(dir, &["inspect", "manual"], true)["layers"][0]["synth"],
        defaults
    );
    let patch = json!({"lfo_hz":0.01,"lfo_depth":1.,"lfo_target":"pitch","lfo_wave":"triangle","detune_cents":30.,"drive":1.,"attack_ms":1.,"release_ms":3000.});
    let ops: Vec<_> = patch
        .as_object()
        .unwrap()
        .iter()
        .map(|(param, value)| json!({"op":"set","layer":"kick","param":param,"value":value}))
        .collect();
    run(dir, &["edit", "p", &json!(ops).to_string()], true);
    set("voice", json!("poly"), true); // don't reset a patch by reselecting its voice
    assert_eq!(inspect()["synth"], patch);
    run(dir, &["midi", "p", "p.mid"], true);
    run(dir, &["import", "p.mid", "copy"], true);
    assert_eq!(read(), fs::read(dir.join("copy")).unwrap());
    set("voice", json!("round"), true);
    assert_eq!(inspect()["synth"]["attack_ms"], 19.);
    set("voice", json!("kick"), true);
    assert_eq!(original, common::without_record(&read()));
    for _ in 0..3 {
        run(dir, &["undo", "p"], true);
    }
    assert_eq!(read(), before);
    run(dir, &["undo", "p"], true);
    assert_eq!(read(), original);
}

#[test]
fn kit_and_image_settings_round_trip_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "analog", "score");
    let read = || fs::read(dir.join("score")).unwrap();
    let original = read();
    assert_eq!(
        digest(&dir.join("score")),
        ANALOG,
        "tests/scores/analog.json changed"
    );
    for (layer, param, value) in [
        ("thump", "width", 1.61),
        ("velvet", "bass_mono_hz", 39.),
        ("poly", "bass_mono_hz", 301.),
        ("thump", "body", -0.1),
        ("rim", "noise", 1.01),
        ("tick", "damping", 2.),
        ("tick", "strike", -1.),
        ("rim", "tune_semitones", 13.),
        ("tick", "decay_ms", 19.),
        ("thump", "decay_ms", 601.),
        ("velvet", "pwm", 1.1),
        ("velvet", "thickness", -0.01),
        ("round", "pwm", 0.5),
        ("velvet", "noise", 0.5),
        ("thump", "drive", 0.1),
    ] {
        let op = json!({"op":"set","layer":layer,"param":param,"value":value});
        run(dir, &["edit", "score", &op.to_string()], false);
    }
    assert_eq!(original, read());
    let ops = json!([
        {"op":"set","layer":"tick","param":"noise","value":0.14},
        {"op":"set","layer":"rim","param":"tune_semitones","value":-12},
        {"op":"set","layer":"velvet","param":"thickness","value":1},
        {"op":"set","layer":"velvet","param":"pwm","value":0},
        {"op":"set","layer":"velvet","param":"width","value":1.6},
        {"op":"set","layer":"velvet","param":"bass_mono_hz","value":300},
        {"op":"set","layer":"thump","param":"voice","value":"velvet"},
        {"op":"set","layer":"poly","param":"voice","value":"tick"}
    ]);
    run(dir, &["edit", "score", &ops.to_string()], true);
    let p = run(dir, &["inspect", "score"], true);
    let layer = |id: &str| {
        p["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == id)
            .unwrap()
    };
    assert!(layer("thump").get("drum").is_none());
    assert_eq!(layer("thump")["synth"]["thickness"], 0.72);
    assert!(layer("poly").get("synth").is_none());
    assert_eq!(layer("poly")["drum"]["decay_ms"], 110.);
    assert_eq!(layer("tick")["drum"]["noise"], 0.14);
    assert_eq!(layer("velvet")["width"], 1.6);
    assert_eq!(layer("velvet")["bass_mono_hz"], 300.);
    run(dir, &["midi", "score", "score.mid"], true);
    run(dir, &["import", "score.mid", "copy"], true);
    assert_eq!(read(), fs::read(dir.join("copy")).unwrap());
    run(dir, &["undo", "score"], true);
    assert_eq!(original, read());
}

#[test]
fn kit_patch_rejects_null_and_voice_mismatch_but_defaults_when_omitted() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut project: Value =
        serde_json::from_slice(&fs::read(common::score_path("analog")).unwrap()).unwrap();
    let snare = project["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["id"] == "rim")
        .unwrap();
    let mut manual = snare.clone();
    for invalid in [Value::Null, json!({}), json!({"noise":0})] {
        manual["drum"] = invalid;
        assert!(serde_json::from_value::<phyzome::model::Layer>(manual.clone()).is_err());
    }
    snare["voice"] = json!("pad");
    fs::write(dir.join("bad"), project.to_string()).unwrap();
    run(dir, &["inspect", "bad"], false);
    for layer in project["layers"].as_array_mut().unwrap() {
        layer.as_object_mut().unwrap().remove("drum");
        layer.as_object_mut().unwrap().remove("synth");
    }
    fs::write(dir.join("plain"), project.to_string()).unwrap();
    let loaded = run(dir, &["inspect", "plain"], true);
    for layer in loaded["layers"].as_array().unwrap() {
        match layer["voice"].as_str().unwrap() {
            "velvet" => assert_eq!(layer["synth"]["pwm"], 0.55),
            "thump" | "tick" => assert!(layer["drum"]["strike"].is_number()),
            _ => assert!(layer.get("drum").is_none()),
        }
    }
}
const BATCH: &str = r#"[
    {"op":"set","layer":"lead","param":"voice","value":"pad"},
    {"op":"modify","layer":"lead","index":0,"note":{"beat":8.5,"len":0.5,"key":75,"vel":86}},
    {"op":"insert","layer":"lead","note":{"beat":15.5,"len":0.5,"key":76,"vel":72}},
    {"op":"remove","layer":"lead","index":1},
    {"op":"automation","layer":"lead","points":[{"beat":0,"value":0.2},{"beat":15.5,"value":0.8}]},
    {"op":"tempo","bpm":126}
]"#;

/// A reader that closed the pipe chose to stop reading: the edit still
/// completes exactly once, exits 0 and prints nothing
/// (docs/contract.md). Other write failures are still reported with
/// `completed` true (tests/pipe.rs).
#[test]
fn closed_stdout_completes_edit_quietly_without_panic_or_replay() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    let before = run(dir, &["inspect", "p"], true);
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = common::phyzome(dir)
        .args(["edit", "p", r#"{"op":"remove","layer":"lead","index":0}"#])
        .stdout(writer)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut expected = before.clone();
    let layer = expected["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["id"] == "lead")
        .unwrap();
    layer["notes"].as_array_mut().unwrap().remove(0);
    expected["saved_by"] = env!("CARGO_PKG_VERSION").into();
    assert_eq!(run(dir, &["inspect", "p"], true), expected);
    run(dir, &["undo", "p"], true);
    assert_eq!(run(dir, &["inspect", "p"], true), before);
}

#[test]
fn edit_batch_persists_and_undo_restores_exact_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("take.json");
    common::copy_score(dir, "ensemble", "take.json");
    let original = fs::read(&path).unwrap();
    run(dir, &["midi", "take.json", "score.mid"], true);
    run(dir, &["import", "score.mid", "decoded.json"], true);
    let decoded = fs::read(dir.join("decoded.json")).unwrap();
    assert_eq!(common::without_record(&decoded), original);
    run(dir, &["edit", "take.json", SET], true);
    let once = fs::read(&path).unwrap();
    assert_ne!(once, original);
    run(dir, &["edit", "take.json", SET], true); // no-op: no additional undo
    run(dir, &["edit", "take.json", BATCH], true);
    let changed = run(dir, &["inspect", "take.json"], true);
    let layers = changed["layers"].as_array().unwrap();
    let find = |id: &str| layers.iter().find(|l| l["id"] == id).unwrap();
    assert_eq!(find("bass")["gain"], 0.6);
    let lead = find("lead");
    assert_eq!(lead["voice"], "pad");
    assert_eq!(lead["notes"][0]["key"], 75);
    assert_eq!(
        lead["notes"].as_array().unwrap().last().unwrap()["beat"],
        15.5
    );
    assert_eq!(lead["automation"][1]["value"], 0.8);
    assert_eq!(changed["bpm"], 126.);
    run(dir, &["undo", "take.json"], true);
    assert_eq!(fs::read(&path).unwrap(), once);
    run(dir, &["undo", "take.json"], true);
    assert_eq!(fs::read(&path).unwrap(), original);
    run(dir, &["undo", "take.json"], false);
}

#[test]
fn bad_edits_are_atomic_and_history_is_guarded() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    let original = fs::read(dir.join("p")).unwrap();
    let log = dir.join(".p.phyzome-undo");
    for op in [
        "[]",
        "{",
        r#"{"op":"tempo","bpm":0}"#,
        r#"{"op":"set","layer":"bass","param":"mute","value":0}"#,
        r#"{"op":"set","layer":"bass","param":"gain","value":2.1}"#,
        r#"{"op":"set","layer":"bass","param":"gain","value":1,"extra":0}"#,
        r#"{"op":"set","layer":"missing","param":"pan","value":1}"#,
        r#"{"op":"remove","layer":"hat","index":9999}"#,
        r#"{"op":"insert","layer":"hat","note":{"beat":0,"len":1,"key":128,"vel":1}}"#,
        r#"{"op":"automation","layer":"lead","points":[{"beat":0,"value":0},{"beat":0,"value":1}]}"#,
        r#"[{"op":"tempo","bpm":140},{"op":"set","layer":"lead","param":"tone","value":-1}]"#,
    ] {
        run(dir, &["edit", "p", op], false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
        assert!(!log.exists());
    }
    fs::write(&log, b"unrelated").unwrap();
    run(dir, &["edit", "p", SET], false);
    assert_eq!(fs::read(&log).unwrap(), b"unrelated");
    fs::remove_file(&log).unwrap();
    run(dir, &["edit", "p", SET], true);
    let once = fs::read(dir.join("p")).unwrap();
    run(dir, &["edit", "p", BATCH], true);
    // Simulate interruption between the two atomic renames.
    fs::write(dir.join("p"), once).unwrap();
    run(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    fs::write(dir.join("p"), [original.as_slice(), b"\n"].concat()).unwrap();
    run(dir, &["edit", "p", SET], false);
}

#[test]
fn refuses_collisions_unsafe_paths_bad_inputs_and_busy_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    run(dir, &["midi", "p", "score"], true);
    let original = fs::read(dir.join("p")).unwrap();
    fs::create_dir(dir.join("unrelated")).unwrap();
    fs::write(dir.join("unrelated/keep"), b"unique").unwrap();
    fs::write(dir.join("bad"), br#"{"version":99}"#).unwrap();
    fs::File::create(dir.join("large"))
        .unwrap()
        .set_len(5 << 20)
        .unwrap();
    symlink("unrelated", dir.join("link")).unwrap();
    symlink("p", dir.join("alias")).unwrap();
    for args in [
        &["new", "p", PIECE][..],
        &["midi", "p", "p"],
        &["import", "score", "p"],
        &["import", "score", "score"],
        &["import", "large", "output"],
        &["inspect", "large"],
        &["render", "bad", "output"],
        &["edit", "alias", SET],
        &["render", "p", "p"],
        &["render", "p", "."],
        &["render", "p", ".."],
        &["render", "p", "/"],
        &["render", "p", "unrelated/."],
        &["render", "p", "unrelated"],
        &["render", "p", "link/"],
    ] {
        run(dir, args, false);
    }
    assert!(!dir.join("output").exists());
    assert_eq!(fs::read(dir.join("unrelated/keep")).unwrap(), b"unique");
    let lock = fs::File::open(dir).unwrap();
    lock.try_lock().unwrap();
    run(dir, &["edit", "p", SET], false);
    drop(lock);
    fs::hard_link(dir.join("p"), dir.join("duplicate")).unwrap();
    run(dir, &["edit", "p", SET], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn render_replace_and_undo_change_actual_pcm_and_protect_modified_output() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut p = common::project("ensemble");
    p.layers.retain(|l| l.id == "bass");
    p.beats = 1.;
    p.layers[0].automation.clear();
    p.layers[0].notes = vec![Note {
        beat: 0.,
        len: 0.5,
        key: 42,
        vel: 100,
    }];
    fs::write(dir.join("p"), serde_json::to_vec(&p).unwrap()).unwrap();
    let render = |ok| run(dir, &["render", "p", "audio/"], ok);
    render(true);
    let mix = dir.join("audio/mix.wav");
    let stem = dir.join("audio/stems/bass.wav");
    let first = fs::read(&mix).unwrap();
    assert_eq!(&first[..4], b"RIFF");
    assert_eq!(first.len(), 44 + 216000 * 6);
    assert_eq!(first, fs::read(&stem).unwrap());
    assert!(first[44..].iter().any(|&b| b != 0));
    run(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"bass","param":"mute","value":true}"#,
        ],
        true,
    );
    render(true);
    assert!(fs::read(&mix).unwrap()[44..].iter().all(|&b| b == 0));
    run(dir, &["undo", "p"], true);
    render(true);
    assert_eq!(fs::read(&mix).unwrap(), first);
    run(dir, &["new", "audio/other", PIECE], false);
    let extra = dir.join("audio/stems/extra.txt");
    fs::write(&extra, b"keep").unwrap();
    render(false);
    assert_eq!(fs::read(&extra).unwrap(), b"keep");
    fs::remove_file(&extra).unwrap();
    fs::remove_file(&stem).unwrap();
    symlink("../mix.wav", &stem).unwrap();
    render(false);
    fs::remove_file(&stem).unwrap();
    fs::write(&stem, b"my edit").unwrap();
    render(false);
    assert_eq!(fs::read(&stem).unwrap(), b"my edit");
    assert_eq!(fs::read(&mix).unwrap(), first);
}

/// After a project is deleted by hand, `new` with its name refuses and names
/// every leftover history file and both honest ways on; another name works,
/// and so does the same name once the leftovers are removed.
#[test]
fn new_over_leftover_history_names_each_file_and_the_ways_on() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let piece = r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"a","voice":"poly"}]}"#;
    run(dir, &["new", "p.json", piece], true);
    run(
        dir,
        &[
            "edit",
            "p.json",
            r#"{"op":"set","layer":"a","param":"tone","value":0.3}"#,
        ],
        true,
    );
    run(dir, &["take", "p.json", "save", "one"], true);
    run(dir, &["undo", "p.json"], true);
    fs::remove_file(dir.join("p.json")).unwrap();
    let refused = run(dir, &["new", "p.json", piece], false);
    let error = refused["error"].as_str().unwrap();
    // The v0.3/v0.4 phrases scripts match stay, with paths and the way on.
    for part in [
        "undo file already exists",
        "a redo file or takes directory already exists for this name",
        "choose a fresh filename",
        "the undo journal",
        ".p.json.phyzome-undo",
        "the redo file",
        ".p.json.phyzome-redo",
        "the takes folder",
        ".p.json.phyzome-takes",
        "remove those files",
    ] {
        assert!(error.contains(part), "{part}: {error}");
    }
    assert!(!dir.join("p.json").exists());
    run(dir, &["new", "q.json", piece], true);
    fs::remove_file(dir.join(".p.json.phyzome-undo")).unwrap();
    fs::remove_file(dir.join(".p.json.phyzome-redo")).unwrap();
    fs::remove_dir_all(dir.join(".p.json.phyzome-takes")).unwrap();
    run(dir, &["new", "p.json", piece], true);
}

/// COMMANDS.md's interface table names every command `help` lists, so the
/// reference never silently misses one.
#[test]
fn the_command_reference_lists_every_command() {
    let temp = tempfile::tempdir().unwrap();
    let help = run(temp.path(), &["help"], true);
    let doc = include_str!("../COMMANDS.md");
    let table = doc
        .split("## Interface\n")
        .nth(1)
        .and_then(|s| s.trim_start().split("\n\n").next())
        .expect("the interface table");
    assert!(
        table.starts_with("| Arguments after `phyzome` |"),
        "{table}"
    );
    let mut named = std::collections::BTreeSet::new();
    for row in table.lines().skip(2) {
        let first = row
            .trim_start_matches("| ")
            .split(" |")
            .next()
            .unwrap_or("");
        for span in first.split('`').skip(1).step_by(2) {
            named.insert(span.split_whitespace().next().unwrap_or("").to_string());
        }
    }
    for command in help["commands"].as_array().unwrap() {
        let command = command.as_str().unwrap();
        assert!(
            named.contains(command),
            "COMMANDS.md's interface table has no row for {command}"
        );
    }
}

/// Exports (`deliver`, `audition`, `preview` and `midi`) are created like any
/// file a program makes: 0666 less the umask, as `render` writes its files.
/// Project files stay readable by their owner only.
#[test]
fn exports_follow_the_umask_and_project_files_stay_private() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mode = |name: &str| fs::metadata(dir.join(name)).unwrap().permissions().mode() & 0o777;
    // What this process's umask makes of an ordinary new file.
    fs::File::create(dir.join("ordinary")).unwrap();
    let ordinary = mode("ordinary");
    let piece = r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#;
    run(dir, &["new", "p.json", piece], true);
    let notes = r#"{"op":"insert","layer":"pad","note":{"beat":0,"len":2,"key":60,"vel":90}}"#;
    run(dir, &["edit", "p.json", notes], true);
    assert_eq!(mode("p.json"), 0o600);
    run(dir, &["midi", "p.json", "p.mid"], true);
    run(
        dir,
        &["audition", "p.json", "a.wav", r#"{"start":0,"end":1}"#],
        true,
    );
    run(
        dir,
        &["deliver", "p.json", "d.wav", r#"{"seconds":1}"#],
        true,
    );
    run(
        dir,
        &[
            "preview",
            "p.json",
            "v.wav",
            r#"{"layer":"pad","start":0,"end":1}"#,
        ],
        true,
    );
    for export in ["p.mid", "a.wav", "d.wav", "v.wav"] {
        assert_eq!(mode(export), ordinary, "{export}");
    }
    run(dir, &["import", "p.mid", "i.json"], true);
    assert_eq!(mode("i.json"), 0o600);
}
