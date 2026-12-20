mod common;

use serde_json::{Value, json};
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

fn project(dir: &Path) {
    let score = json!({"title":"Levels","bpm":120,"beats":8,"seed":1,
        "layers":[{"id":"pad","voice":"pad","gain":0.123456789}]});
    cli(dir, &["new", "p", &score.to_string()], true);
}

fn set(value: Value) -> Value {
    json!({"op":"set","param":"gain_db","layer":"pad","value":value})
}

#[test]
fn db_round_trips_without_changing_the_project_format() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let bytes = || fs::read(dir.join("p")).unwrap();
    let original = bytes();
    let apply = |value| cli(dir, &["edit", "p", &set(value).to_string()], true);
    let levels = cli(dir, &["levels", "p"], true);
    let reported = &levels["layers"][0]["gain_db"];
    assert_eq!(reported, &json!(20. * 0.123456789_f64.log10()));
    assert_eq!(apply(reported.clone())["changed"], false);
    assert_eq!(bytes(), original);
    for gain in [0.5_f64, 1., 2., f64::from_bits(1), 0.] {
        let db = if gain == 0. {
            json!("silence")
        } else {
            json!(20. * gain.log10())
        };
        assert_eq!(apply(db)["changed"], true);
        let score: Value = serde_json::from_slice(&bytes()).unwrap();
        let layer = &score["layers"][0];
        assert_eq!(layer["gain"].as_f64(), Some(gain));
        assert!(layer.get("gain_db").is_none());
        cli(dir, &["undo", "p"], true);
        assert_eq!(bytes(), original);
    }
}

#[test]
fn invalid_db_rejects_the_entire_batch_and_is_not_a_lane() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let original = fs::read(dir.join("p")).unwrap();
    for invalid in [
        json!((20. * 2_f64.log10()).next_up()),
        json!((20. * f64::from_bits(1).log10()).next_down()),
        json!(1e100),
        json!(-1e100),
        json!("0"),
        json!("Silence"),
        json!(false),
        Value::Null,
    ] {
        let batch = json!([set(json!(0)), set(invalid)]);
        let error = cli(dir, &["edit", "p", &batch.to_string()], false);
        assert!(error.to_string().contains("gain_db"));
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
    let lane = json!({"op":"lane","layer":"pad","lane":{"param":"gain_db","points":[{"beat":0,"value":0}]}});
    cli(dir, &["edit", "p", &lane.to_string()], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn db_alias_and_schema_agree() {
    let temp = tempfile::tempdir().unwrap();
    let params = cli(temp.path(), &["params"], true);
    assert!(
        params["set"]["layer"]
            .as_array()
            .unwrap()
            .contains(&json!("gain_db"))
    );
    assert!(
        params["params"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["param"] != "gain_db")
    );
    let alias = &params["set"]["static_only"]["gain_db"];
    assert_eq!(alias["alias_for"], "gain");
    assert_eq!(alias["unit"], "dB");
    assert_eq!(alias["off"], "silence");
    let schema = cli(temp.path(), &["schema", "edit"], true);
    let variants = &schema["schema"]["$defs"]["edit_op"]["oneOf"][0]["oneOf"];
    let branch = variants
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["properties"]["param"]["const"] == "gain_db")
        .unwrap();
    let values = &branch["properties"]["value"]["oneOf"];
    assert_eq!(values[0]["minimum"], alias["min"]);
    assert_eq!(values[0]["maximum"], alias["max"]);
    assert_eq!(values[1]["const"], alias["off"]);
    let dir = temp.path();
    project(dir);
    for (bound, gain) in [("max", 2.), ("min", f64::from_bits(1))] {
        cli(
            dir,
            &["edit", "p", &set(alias[bound].clone()).to_string()],
            true,
        );
        let levels = cli(dir, &["levels", "p"], true);
        let pad = &levels["layers"][0];
        assert_eq!(pad["gain"].as_f64(), Some(gain));
        assert_eq!(pad["gain_db"], alias[bound]);
    }
}
