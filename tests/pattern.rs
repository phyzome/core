mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn lead(project: &Value) -> &Vec<Value> {
    project["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "lead")
        .unwrap()["notes"]
        .as_array()
        .unwrap()
}

#[test]
fn discovery_examples_are_real_edits_with_recall_and_revision_guards() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let discovery = cli(dir, &["musician"], true);
    let examples = discovery["pattern"]["examples"].as_array().unwrap();
    assert_eq!(examples.len(), 3);
    common::copy_score(dir, "ensemble", "take.json");
    let original = fs::read(dir.join("take.json")).unwrap();
    let before = cli(dir, &["inspect", "take.json"], true);
    for (i, example) in examples.iter().enumerate() {
        let edit = example.to_string();
        let diff = cli(dir, &["diff", "take.json", &edit], true);
        assert_eq!(diff["changed"], true);
        let base = diff["revision"].as_str().unwrap();
        let result = cli(dir, &["edit", "take.json", &edit, "--if-match", base], true);
        let hash = result["revision"].as_str().unwrap();
        assert_ne!(hash, base);
        let edited = cli(dir, &["inspect", "take.json"], true);
        let notes = lead(&edited);
        let old = lead(&before);
        assert!(notes.starts_with(old));
        let printed = &notes[old.len()..];
        assert_eq!(printed.len(), 6);
        let midi = format!("print{i}.mid");
        let recall = format!("recall{i}.json");
        cli(dir, &["midi", "take.json", &midi], true);
        cli(dir, &["import", &midi, &recall], true);
        let recalled = cli(dir, &["inspect", &recall], true);
        assert!(lead(&recalled).starts_with(printed)); // MIDI sorts by time
        cli(dir, &["undo", "take.json", "--if-match", base], false);
        assert_eq!(cli(dir, &["inspect", "take.json"], true), edited);
        cli(dir, &["undo", "take.json", "--if-match", hash], true);
        assert_eq!(fs::read(dir.join("take.json")).unwrap(), original);
        let reprint = cli(dir, &["edit", "take.json", &edit, "--if-match", base], true);
        assert_eq!(reprint["revision"], hash);
        cli(dir, &["undo", "take.json"], true);
    }
}

#[test]
fn held_read_respects_harmony_and_silent_target_locks_and_batch_rollback() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "ensemble", "take.json");
    let locks = json!([
        {"op":"lock","lock":{"kind":"harmony","id":"pedal","layer":"pad"}},
        {"op":"lock","lock":{"kind":"time","id":"pause","layer":"lead","start":2,"end":4}}
    ]);
    cli(dir, &["edit", "take.json", &locks.to_string()], true);
    let before = cli(dir, &["inspect", "take.json"], true);
    let safe = json!({"op":"pattern","pattern":{
        "layer":"lead","held":"pad","start":0,"end":2,"step":1,"gate":1}});
    let crossing = json!({"op":"pattern","pattern":{
        "layer":"lead","key":77,"start":1.5,"end":2.5,"step":1,"gate":1}});
    let rejected = json!([safe, crossing]);
    let error = cli(dir, &["edit", "take.json", &rejected.to_string()], false);
    assert!(error.to_string().contains("pause"), "{error}");
    assert_eq!(cli(dir, &["inspect", "take.json"], true), before);
    cli(dir, &["edit", "take.json", &safe.to_string()], true);
    let mut after = cli(dir, &["inspect", "take.json"], true);
    let target = after["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["id"] == "lead")
        .unwrap();
    let notes = target["notes"].as_array_mut().unwrap();
    assert_eq!(notes.len(), lead(&before).len() + 2);
    notes.truncate(lead(&before).len());
    assert_eq!(after, before);
}

#[test]
fn strict_pattern_wire_shape_and_project_budget() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    // Long enough for the dense pattern below to reach the note budget.
    let mut p = common::project("ensemble");
    p.beats = 96.;
    fs::write(dir.join("take.json"), serde_json::to_vec(&p).unwrap()).unwrap();
    let original = fs::read(dir.join("take.json")).unwrap();
    for extra in [
        r#""key":61"#,
        r#""rate":2"#,
        r#""chord":null"#,
        r#""seed":null"#,
        r#""order":{"up":null}"#,
        r#""phase":["reset"]"#,
        r#""euclid":[3,8,1]"#,
        r#""held":false"#,
        r#""range":[0]"#,
        r#""vel":80.1"#,
    ] {
        let edit = format!(
            r#"{{"op":"pattern","pattern":{{"layer":"lead","start":0,"end":8,"step":1,"key":60,{extra}}}}}"#
        );
        cli(dir, &["edit", "take.json", &edit], false);
    }
    cli(
        dir,
        &[
            "edit",
            "take.json",
            r#"{"op":"pattern","pattern":["lead",0,8,1,60]}"#,
        ],
        false,
    );
    let dense = |key: u8| {
        json!({"op":"pattern","pattern":{
        "layer":"lead","start":0,"end":8192./480.,"step":1./480.,"key":key,"gate":1}})
    };
    let twice = json!([dense(0), dense(1)]);
    let e = cli(dir, &["edit", "take.json", &twice.to_string()], false);
    assert!(e.to_string().contains("16384"), "{e}");
    assert_eq!(fs::read(dir.join("take.json")).unwrap(), original);
    assert!(!dir.join(".take.json.phyzome-undo").exists());
}
