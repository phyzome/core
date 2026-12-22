//! Edits a whole song needs: a velocity ramp, fixed sends and inserts, and
//! the timing of notes already written.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn setup(rows: Value) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let new = json!({"title":"Song edits","bpm":120,"beats":16,"seed":5,"layers":[
        {"id":"line","voice":"poly","space":0},{"id":"kick","voice":"kick","space":0}]});
    cli(tmp.path(), &["new", "p", &new.to_string()], true);
    edit(tmp.path(), json!({"op":"notes","layer":"line","rows":rows}));
    tmp
}

fn edit(dir: &Path, ops: Value) -> Value {
    cli(dir, &["edit", "p", &ops.to_string()], true)
}

fn refused(dir: &Path, op: Value) -> String {
    let before = fs::read(dir.join("p")).unwrap();
    let e = cli(dir, &["edit", "p", &op.to_string()], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);
    e["error"].as_str().unwrap().to_string()
}

fn line(dir: &Path) -> Value {
    let score: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    score["layers"][0].clone()
}

#[test]
fn velocity_can_go_evenly_from_one_amount_to_another() {
    let rows: Vec<_> = (0..8).map(|i| json!([i, 0.5, 60, 60])).collect();
    let tmp = setup(json!(rows));
    let dir = tmp.path();
    let ramp = |delta: i32, to: i32| json!({"op":"velocity","layer":"line","start":0,"end":4,"delta":delta,"delta_to":to});
    let vels = || -> Vec<i64> {
        let notes = line(dir)["notes"].clone();
        let notes = notes.as_array().unwrap().iter();
        notes.map(|n| n["vel"].as_i64().unwrap()).collect()
    };
    edit(dir, ramp(-20, 20));
    assert_eq!(vels(), [40, 50, 60, 70, 60, 60, 60, 60]);
    edit(dir, ramp(20, -20));
    assert_eq!(vels(), [60; 8]);
    let e = refused(dir, ramp(0, 127));
    assert!(e.contains("got 155"), "{e}");
    // Null is not an omission.
    let null = json!({"op":"velocity","layer":"line","start":0,"end":4,"delta":1,"delta_to":null});
    refused(dir, null);
}

#[test]
fn set_keeps_a_send_or_insert_as_a_lane_with_one_point() {
    let tmp = setup(json!([[0, 2, 60, 90]]));
    let dir = tmp.path();
    let set =
        |param: &str, value: f64| json!({"op":"set","layer":"line","param":param,"value":value});
    let lane = |param: &str, value: f64| json!({"op":"lane","layer":"line","lane":{"param":param,"points":[{"beat":0,"value":value}]}});
    let start = fs::read(dir.join("p")).unwrap();
    edit(dir, json!([lane("eq_db", -3.), lane("room_send", 0.5)]));
    let by_lane = fs::read(dir.join("p")).unwrap();
    for ops in [
        json!([set("eq_db", 2.), set("room_send", 0.5), set("eq_db", -3.)]),
        json!({"op":"set","layer":"line","values":{"room_send":0.5,"eq_db":-3}}),
    ] {
        fs::write(dir.join("p"), &start).unwrap();
        edit(dir, ops);
        assert!(fs::read(dir.join("p")).unwrap() == by_lane);
    }
    // Every lane without a field of its own, and nothing else.
    let params = cli(dir, &["params"], true);
    let names = params["set"]["lane"].as_array().unwrap();
    let mut set_names: Vec<&Value> = ["layer", "synth", "drum"]
        .iter()
        .flat_map(|g| params["set"][g].as_array().unwrap())
        .collect();
    set_names.extend(names);
    for row in params["params"].as_array().unwrap() {
        assert!(set_names.contains(&&row["param"]), "{row}");
        if !names.contains(&row["param"]) {
            continue;
        }
        let id = row["param"].as_str().unwrap();
        for bound in ["min", "max"] {
            let value = row[bound].as_f64().unwrap();
            fs::write(dir.join("p"), &start).unwrap();
            edit(dir, set(id, value));
            assert_eq!(line(dir)["lanes"][0]["points"][0]["value"], value, "{id}");
        }
        let e = refused(dir, set(id, row["max"].as_f64().unwrap() + 0.1));
        assert!(e.contains(&format!("{id} must be in")), "{e}");
    }
    // What moves is not flattened.
    let moving = json!({"op":"lane","layer":"line","lane":{"param":"room_send",
        "points":[{"beat":0,"value":0},{"beat":4,"value":1}]}});
    edit(dir, moving);
    let e = refused(dir, set("room_send", 0.5));
    assert!(e.contains("lane of 2 points"), "{e}");
    let swell = json!({"op":"gesture","layer":"line","gesture":{"id":"swell",
        "points":[{"beat":0,"value":0},{"beat":4,"value":1}],
        "links":[{"param":"delay_send","from":0,"to":1}]}});
    edit(dir, swell);
    let e = refused(
        dir,
        json!({"op":"set","layer":"line","values":{"delay_send":0.5}}),
    );
    assert!(e.contains("gesture swell"), "{e}");
    let wrong = json!({"op":"set","layer":"kick","param":"pitch_semitones","value":2});
    let e = refused(dir, wrong);
    assert!(e.contains("poly, round, velvet"), "{e}");
    let by = json!({"op":"set","layer":"line","param":"eq_db","by":2});
    refused(dir, by);
    // The advice a lane gives.
    let reply = edit(dir, set("pass_resonance", 0.5));
    let warning = reply["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("no low_pass_hz or high_pass_hz"),
        "{warning}"
    );
}
