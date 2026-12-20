mod common;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Output};

fn layer(id: &str, gain: f64) -> Value {
    json!({
        "id":id,"voice":"poly","gain":gain,"pan":0,"tone":0.4,"space":0,
        "mute":false,"automation":[],"notes":[{"beat":0,"len":1,"key":50,"vel":72}]
    })
}

fn score(layers: Value) -> Value {
    json!({"version":1,"title":"Peaks","seed":9,"beats":3,"bpm":120,"layers":layers})
}

fn run(dir: &Path, args: &[&str], mode: &str) -> Output {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", mode)
        .env("PHYZOME_CACHE_LOG", "1")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn refused(dir: &Path, args: &[&str]) -> String {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "on")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{args:?}");
    assert!(out.stdout.is_empty());
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["ok"], false);
    err["error"].as_str().unwrap().to_owned()
}

fn cached_levels(dir: &Path, mode: &str) -> (Vec<u8>, Value) {
    let out = run(dir, &["levels", "p"], mode);
    let log: Value = serde_json::from_slice(&out.stderr).unwrap();
    let cache = &log["phyzome_cache"];
    println!(
        "mode={mode} engine_ms={} hits={} synthesized={} events={}",
        cache["engine_ms"], cache["hits"], cache["synthesized"], cache["layers"]
    );
    (out.stdout, cache.clone())
}

#[test]
fn isolated_peaks_are_revisioned_and_only_an_edited_layer_is_resynthesized() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let p = score(json!([layer("z", 1.), layer("b", 0.25), layer("off", 0.)]));
    let original = serde_json::to_vec(&p).unwrap();
    fs::write(dir.join("p"), &original).unwrap();
    let call = |args: &[&str], mode: &str| run(dir, args, mode);
    let levels = |mode: &str| cached_levels(dir, mode);
    let (cold, log) = levels("on");
    assert_eq!(log["synthesized"], json!(["z", "b"]));
    assert_eq!(log["layers"][2]["result"], "silent");
    let v: Value = serde_json::from_slice(&cold).unwrap();
    let layers = &v["layers"];
    assert_eq!(layers[0]["id"], "z");
    assert_eq!(layers[0]["gain_db"], 0.);
    assert_eq!(layers[2]["gain_db"], "silence");
    assert_eq!(v["duration_frames"], 264000);
    assert_eq!(v["duration_seconds"], 5.5);
    assert_eq!(
        layers[2]["outline"][5],
        json!({"start_frame":240000,"start_seconds":5,
        "frames":24000,"seconds":0.5,"peak":0.,"peak_dbfs":"silence"})
    );
    let peak = layers[0]["outline"][0]["peak"].as_f64().unwrap();
    assert!(peak > 0.);
    assert_eq!(layers[0]["outline"][0]["peak_dbfs"], 20. * peak.log10());
    let (warm, log) = levels("on");
    assert_eq!(cold, warm);
    assert_eq!(log["hits"], 2);
    assert_eq!(log["synthesized"], json!([]));
    assert_eq!(cold, levels("verify").0);
    assert_eq!(cold, call(&["levels", "p"], "off").stdout);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    let op = json!({"op":"set","layer":"z","param":"gain_db","value":20.*0.5_f64.log10()});
    call(
        &[
            "edit",
            "p",
            &op.to_string(),
            "--if-match",
            v["revision"].as_str().unwrap(),
        ],
        "on",
    );
    let (edited, log) = levels("on");
    assert_eq!(log["synthesized"], json!(["z"]));
    assert_eq!(log["hits"], 1);
    assert_eq!(log["layers"][1]["result"], "hit");
    let after: Value = serde_json::from_slice(&edited).unwrap();
    assert_ne!(after["revision"], v["revision"]);
    assert_eq!(after["layers"][0]["outline"][0]["peak"], peak / 2.);
    assert_eq!(after["layers"][1], layers[1]);
    assert_eq!(edited, call(&["levels", "p"], "off").stdout);
    call(&["undo", "p"], "on");
    let (undo, log) = levels("on");
    assert_eq!(undo, cold);
    assert_eq!(log["hits"], 2);
    let schema: Value = serde_json::from_slice(&call(&["schema"], "on").stdout).unwrap();
    let props = &schema["outputs"]["levels"]["properties"];
    assert_eq!(props["levels_version"]["const"], v["levels_version"]);
    assert_eq!(
        props["layers"]["items"]["properties"]["outline"]["items"]["properties"]["peak_dbfs"]["oneOf"]
            [1]["const"],
        "silence"
    );
}

#[test]
fn layer_lock_protects_gain_from_numeric_and_silent_db_edits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let path = dir.join("p");
    fs::write(&path, score(json!([layer("lead", 1.)])).to_string()).unwrap();
    let lock = json!({"op":"lock","lock":{"id":"keep","kind":"layer","layer":"lead"}});
    run(dir, &["edit", "p", &lock.to_string()], "on");
    let locked = fs::read(&path).unwrap();
    for value in [json!(-6.), json!("silence")] {
        let op = json!({"op":"set","layer":"lead","param":"gain_db","value":value});
        let error = refused(dir, &["edit", "p", &op.to_string()]);
        assert!(error.contains("lock keep"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), locked);
    }
}

#[test]
fn mute_silences_positive_gain_but_a_lane_can_raise_zero_gain() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut muted = layer("muted", 1.);
    muted["mute"] = json!(true);
    let mut raised = layer("raised", 0.);
    raised["lanes"] = json!([{"param":"gain","points":[{"beat":0,"value":1}]}]);
    fs::write(dir.join("p"), score(json!([muted, raised])).to_string()).unwrap();
    let (cold, log) = cached_levels(dir, "on");
    assert_eq!(log["layers"][0]["result"], "silent");
    assert_eq!(log["synthesized"], json!(["raised"]));
    let v: Value = serde_json::from_slice(&cold).unwrap();
    let muted = &v["layers"][0];
    assert_eq!(muted["mute"], true);
    assert_eq!(muted["gain"], 1.);
    let windows = muted["outline"].as_array().unwrap();
    assert_eq!(windows.len(), 6);
    for window in windows {
        assert_eq!(window["peak"], 0.);
        assert_eq!(window["peak_dbfs"], "silence");
    }
    let raised = &v["layers"][1];
    assert_eq!(raised["gain_db"], "silence");
    assert!(raised["outline"][0]["peak"].as_f64().unwrap() > 0.);
    let (warm, log) = cached_levels(dir, "on");
    assert_eq!(log["layers"][1]["result"], "hit");
    assert_eq!(cold, warm);
    assert_eq!(cold, run(dir, &["levels", "p"], "off").stdout);
}

#[test]
fn warm_levels_cannot_hide_missing_or_corrupt_audio() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Generate the import entirely from a disposable synth score.
    fs::write(
        dir.join("synth"),
        score(json!([layer("lead", 1.)])).to_string(),
    )
    .unwrap();
    run(dir, &["render", "synth", "print"], "off");
    let tape = json!({"title":"Tape","bpm":120,"beats":3,"seed":1,
        "layers":[{"id":"tape","voice":"audio","gain":1}]});
    run(dir, &["new", "p", &tape.to_string()], "on");
    let import = run(dir, &["audio", "import", "p", "print/mix.wav"], "on");
    let media: Value = serde_json::from_slice(&import.stdout).unwrap();
    let add = json!({"op":"clip","layer":"tape","change":{"action":"add","clip":{
        "source":media["source"],"converted":media["converted"],"start":0,"to":1
    }}});
    run(dir, &["edit", "p", &add.to_string()], "on");
    let (cold, log) = cached_levels(dir, "on");
    assert_eq!(log["synthesized"], json!(["tape"]));
    for (field, ext) in [("source", "wav"), ("converted", "f32")] {
        let (warm, log) = cached_levels(dir, "on");
        assert_eq!(log["hits"], 1);
        assert_eq!(cold, warm);
        let name = format!("{}.{ext}", media[field].as_str().unwrap());
        let asset = dir.join("p.audio").join(&name);
        let saved = dir.join(&name);
        fs::rename(&asset, &saved).unwrap();
        let missing = refused(dir, &["levels", "p"]);
        assert!(missing.contains(&name), "{missing}");
        let mut changed = fs::read(&saved).unwrap();
        changed[100] ^= 1;
        fs::write(&asset, changed).unwrap();
        let corrupt = refused(dir, &["levels", "p"]);
        assert!(
            corrupt.contains("audio file changed") && corrupt.contains(&name),
            "{corrupt}"
        );
        fs::rename(saved, asset).unwrap();
    }
}
