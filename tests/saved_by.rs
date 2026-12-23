//! Which version saved a project file: written on every save, and in nobody's way.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const GAIN: &str = r#"{"op":"set","layer":"bass","param":"gain","value":0.31}"#;

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

/// The file as another version would have saved it, without its history, which
/// a change by hand cuts off.
fn signed(file: &Path, by: &str) {
    let mut p: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    p["saved_by"] = by.into();
    fs::write(file, p.to_string()).unwrap();
    let _ = fs::remove_file(file.with_file_name(".p.phyzome-undo"));
}

#[test]
fn every_way_to_save_writes_the_version() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let by = |file: &str| run(dir, &["inspect", file], true)["saved_by"].clone();
    let new = json!({"title":"T","bpm":120,"beats":4,"layers":[{"id":"bass","voice":"round"}]});
    run(dir, &["new", "new", &new.to_string()], true);
    assert_eq!(by("new"), VERSION);
    common::copy_score(dir, "ensemble", "p");
    assert_eq!(by("p"), Value::Null);
    run(dir, &["edit", "p", GAIN], true);
    assert_eq!(by("p"), VERSION);
    // The next version to change the file takes the place of the last.
    signed(&dir.join("p"), "0.9.0");
    assert_eq!(by("p"), "0.9.0");
    run(dir, &["edit", "p", &GAIN.replace("0.31", "0.32")], true);
    assert_eq!(by("p"), VERSION);
    // MIDI holds no record: older versions read its patch.
    run(dir, &["midi", "p", "p.mid"], true);
    let midi = fs::read(dir.join("p.mid")).unwrap();
    assert!(!midi.windows(8).any(|w| w == b"saved_by"));
    run(dir, &["import", "p.mid", "back"], true);
    assert_eq!(by("back"), VERSION);
}

#[test]
fn an_older_file_opens_and_undo_and_diff_leave_the_record_alone() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    let read = || fs::read(dir.join("p")).unwrap();
    let old = read();
    let plan = run(dir, &["diff", "p", GAIN], true);
    assert_eq!(plan["changes"].as_array().unwrap().len(), 1, "{plan}");
    let done = run(dir, &["edit", "p", GAIN], true);
    assert_eq!(done["layers_changed"], json!(["bass"]));
    let new = read();
    run(dir, &["undo", "p"], true);
    assert_eq!(read(), old);
    run(dir, &["redo", "p"], true);
    assert_eq!(read(), new);
    // The same edit again changes nothing, whoever saved the file.
    signed(&dir.join("p"), "0.7.8");
    let other = read();
    assert_eq!(run(dir, &["diff", "p", GAIN], true)["changed"], false);
    assert_eq!(run(dir, &["edit", "p", GAIN], true)["changed"], false);
    assert_eq!(read(), other);
}

#[test]
fn a_take_that_differs_only_in_the_record_is_no_other_version() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    run(dir, &["take", "p", "save", "old"], true);
    signed(&dir.join("p"), "0.7.7");
    let bytes = fs::read(dir.join("p")).unwrap();
    let mix = r#"{"base":"old","layers":{"bass":"@current"}}"#;
    assert_eq!(run(dir, &["take", "p", "mix", mix], true)["changed"], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), bytes);
    let list = run(dir, &["take", "p", "list"], true);
    let differs = &list["takes"][0]["differs"];
    assert_eq!(differs["project"], json!([]), "{list}");
    assert_eq!(differs["layers"], json!([]), "{list}");
}

#[test]
fn a_record_that_is_no_version_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "p");
    let long = "1".repeat(65);
    for by in [json!(null), json!(7), json!(""), json!("a b"), json!(long)] {
        let mut p: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
        p["saved_by"] = by;
        fs::write(dir.join("bad"), p.to_string()).unwrap();
        let error = run(dir, &["inspect", "bad"], false)["error"].to_string();
        assert!(error.contains("saved_by"), "{error}");
    }
}
