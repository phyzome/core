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
    let schema = cli(temp.path(), &["schema", "edit", "full"], true);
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

fn relative(param: &str, by: f64) -> Value {
    json!({"op":"set","param":param,"layer":"pad","by":by})
}

fn score(dir: &Path) -> Value {
    serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap()
}

#[test]
fn relative_set_uses_each_targets_current_value_in_batch_order() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let initial = json!({"title":"Levels","bpm":120,"beats":8,"seed":1,"layers":[
        {"id":"other","voice":"pad","gain":0.75,"tone":0.25},
        {"id":"pad","voice":"pad","gain":0.42,"tone":0.125}
    ]});
    cli(dir, &["new", "p", &initial.to_string()], true);
    let preview = cli(
        dir,
        &["diff", "p", &relative("gain_db", 3.).to_string()],
        true,
    );
    let change = &preview["changes"][0];
    assert_eq!(change["before"], 0.42);
    assert!((change["after"].as_f64().unwrap() - 0.5932657687415568).abs() < 1e-14);
    let batch = json!([
        set(json!(20. * 0.25_f64.log10())),
        relative("gain_db", 20. * 2_f64.log10()),
        relative("gain_db", 20. * 0.5_f64.log10()),
        {"op":"set","layer":"pad","param":"tone","value":0.5},
        relative("tone", 0.125),
        relative("tone", -0.25)
    ]);
    let result = cli(dir, &["edit", "p", &batch.to_string()], true);
    assert_eq!(result["changed"], true);
    let saved = score(dir);
    let layers = saved["layers"].as_array().unwrap();
    let other = layers.iter().find(|l| l["id"] == "other").unwrap();
    let pad = layers.iter().find(|l| l["id"] == "pad").unwrap();
    assert_eq!(other["gain"], 0.75);
    assert_eq!(other["tone"], 0.25);
    assert!((pad["gain"].as_f64().unwrap() - 0.25).abs() <= f64::EPSILON);
    assert_eq!(pad["tone"], 0.375);
    assert!(pad.get("gain_db").is_none());
}

#[test]
fn relative_gain_db_keeps_silence_and_zero_delta_is_a_noop() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let bytes = || fs::read(dir.join("p")).unwrap();
    let original = bytes();
    let apply = |by| {
        cli(
            dir,
            &["edit", "p", &relative("gain_db", by).to_string()],
            true,
        )
    };
    assert_eq!(apply(0.)["changed"], false);
    assert_eq!(bytes(), original);
    cli(
        dir,
        &["edit", "p", &set(json!("silence")).to_string()],
        true,
    );
    let silent = bytes();
    for by in [6., -6., 1e308, -1e308] {
        assert_eq!(apply(by)["changed"], false);
        assert_eq!(bytes(), silent);
    }
}

#[test]
fn relative_set_requires_exactly_one_operand_and_rejects_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let original = fs::read(dir.join("p")).unwrap();
    // Keep raw JSON so duplicate fields survive all the way to the parser.
    for fields in [
        "",
        r#","value":null"#,
        r#","by":null"#,
        r#","by":"1""#,
        r#","by":"silence""#,
        r#","by":false"#,
        r#","value":0,"by":1"#,
        r#","value":null,"by":1"#,
        r#","by":null,"value":0"#,
        r#","value":null,"value":0"#,
        r#","by":null,"by":1"#,
        r#","by":1,"by":2"#,
    ] {
        let input = format!(r#"{{"op":"set","layer":"pad","param":"gain_db"{fields}}}"#);
        cli(dir, &["edit", "p", &input], false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
    let unsupported = relative("gain", 0.125).to_string();
    cli(dir, &["edit", "p", &unsupported], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn relative_set_checks_numeric_bounds_without_clamping_or_publishing_failures() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let max = 20. * 2_f64.log10();
    let min = 20. * f64::from_bits(1).log10();
    let apply = |edit: Value, ok| cli(dir, &["edit", "p", &edit.to_string()], ok);
    for (bound, outside, gain) in [(max, 1., 2.), (min, -1., f64::from_bits(1))] {
        apply(set(json!(0)), true);
        apply(relative("gain_db", bound), true);
        assert_eq!(score(dir)["layers"][0]["gain"].as_f64(), Some(gain));
        let original = fs::read(dir.join("p")).unwrap();
        // In particular, multiplying the minimum subnormal by 10^(-1/20)
        // rounds back to the minimum; the out-of-range result must still fail.
        apply(relative("gain_db", outside), false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
    apply(set(json!(0)), true);
    let original = fs::read(dir.join("p")).unwrap();
    // A positive step at full tone must fail even if the sum rounds to 1.
    apply(
        json!([
            {"op":"set","layer":"pad","param":"tone","value":1},
            relative("tone", 1e-18)
        ]),
        false,
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    for edit in [
        relative("gain_db", 1e308),
        relative("gain_db", -1e308),
        relative("tone", 1e308),
        relative("tone", -1e308),
    ] {
        apply(edit, false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
    let error = apply(
        json!([
            relative("gain_db", 6.),
            relative("gain_db", 6.),
            relative("gain_db", 0.01),
            relative("tone", 1e308)
        ]),
        false,
    )
    .to_string();
    assert!(error.contains("op 1 (set)"), "{error}");
    assert!(error.contains("op 3 (set)"), "{error}");
    assert!(!error.contains("op 0 (set)"), "{error}");
    assert!(!error.contains("op 2 (set)"), "{error}");
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn relative_rounding_does_not_cross_the_upper_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let check = |field: &str, base: f64, param: &str, step: f64, ok: bool| {
        let input = json!([
            {"op":"set","layer":"pad","param":field,"value":base},
            relative(param, step)
        ]);
        cli(dir, &["diff", "p", &input.to_string()], ok)
    };
    check("tone", 0.75, "tone", 0.25_f64.next_up(), false);
    check("tone", 0.75, "tone", 0.25, true);
    check("gain", 2_f64.next_down(), "gain_db", 1.5e-15, false);
    let valid = check(
        "gain",
        0.1919061338659905,
        "gain_db",
        20.358822788389997,
        true,
    );
    assert_eq!(valid["changes"][0]["after"], 2.);
}

#[test]
fn relative_set_keeps_the_winning_writer_warning() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    project(dir);
    let batch = json!([
        set(json!(0)),
        relative("gain_db", -6.),
        {"op":"lane","layer":"pad","lane":{"param":"gain","points":[{"beat":0,"value":0.5}]}}
    ]);
    let result = cli(dir, &["edit", "p", &batch.to_string()], true);
    let warnings = result["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{result}");
    let warning = warnings[0].as_str().unwrap();
    assert!(
        warning.starts_with("op 1 (pad): gain_db has no effect here;")
            && warning.contains("a lane overrides the fixed value"),
        "{warning}"
    );
}
