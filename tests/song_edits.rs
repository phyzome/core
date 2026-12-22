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

fn times(dir: &Path) -> Vec<(f64, f64)> {
    let notes = line(dir)["notes"].clone();
    let number = |v: &Value| v.as_f64().unwrap();
    let notes = notes.as_array().unwrap().iter();
    notes
        .map(|n| (number(&n["beat"]), number(&n["beat"]) + number(&n["len"])))
        .collect()
}

fn near(got: &[(f64, f64)], want: &[(f64, f64)]) {
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g.0 - w.0).abs() < 1e-5 && (g.1 - w.1).abs() < 1e-5,
            "{got:?}\n{want:?}"
        );
    }
}

fn groove(fields: Value) -> Value {
    let mut op = json!({"op":"groove","layer":"line"});
    for (k, v) in fields.as_object().unwrap() {
        op[k] = v.clone();
    }
    op
}

#[test]
fn swing_moves_the_second_of_two_steps() {
    // Joined eighths, a short offbeat, sixteenths, a triplet, a long offbeat.
    let tmp = setup(json!([
        [0, 0.5, 60, 90],
        [0.5, 0.5, 60, 90],
        [1.5, 0.2, 62, 90],
        [2.25, 0.25, 64, 90],
        [2.75, 0.25, 64, 90],
        [3.3333, 0.3333, 65, 90],
        [3.6666, 0.3, 65, 90],
        [4.5, 2, 67, 90],
        [8.5, 0.5, 60, 90]
    ]));
    let dir = tmp.path();
    let start = fs::read(dir.join("p")).unwrap();
    let before = times(dir);
    edit(dir, groove(json!({"end":8,"swing":0.7})));
    let mut want = before.clone();
    want[0] = (0., 0.7);
    want[1] = (0.7, 1.);
    want[2] = (1.7, 1.9);
    want[7] = (4.7, 6.5);
    near(&times(dir), &want);
    // Undo gives the notes back, and sixteenths swing with a step of 0.25.
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), start);
    edit(dir, groove(json!({"swing":0.6,"step":0.25})));
    let mut want = before.clone();
    want[3] = (2.3, 2.5);
    want[4] = (2.8, 3.);
    near(&times(dir), &want);
    let e = refused(dir, groove(json!({"start":0,"end":0.5,"swing":0.6})));
    assert!(e.contains("no note in [0, 0.5)"), "{e}");
}

#[test]
fn late_notes_follow_the_tempo_map_and_stay_in_the_score() {
    let tmp = setup(json!([
        [0, 1, 60, 90],
        [1, 1, 60, 90],
        [2, 0.5, 60, 90],
        [8, 1, 62, 90],
        [15, 1, 62, 90]
    ]));
    let dir = tmp.path();
    edit(
        dir,
        json!({"op":"tempo","bpm":120,"tempo_map":[{"beat":4,"bpm":60}]}),
    );
    let before = fs::read(dir.join("p")).unwrap();
    // 20 ms are 0.04 beats at 120 BPM and 0.02 at 60.
    edit(dir, groove(json!({"late_ms":20})));
    near(
        &times(dir),
        &[
            (0.04, 1.04),
            (1.04, 2.04),
            (2.04, 2.54),
            (8.02, 9.02),
            (15.02, 16.),
        ],
    );
    fs::write(dir.join("p"), &before).unwrap();
    edit(dir, groove(json!({"late_ms":-20,"end":2})));
    // The first cannot be early; the second still ends where the third starts.
    near(
        &times(dir),
        &[(0., 0.96), (0.96, 2.), (2., 2.5), (8., 9.), (15., 16.)],
    );
}

#[test]
fn a_spread_is_small_seeded_and_never_breaks_a_line() {
    let rows: Vec<_> = (0..32)
        .map(|i| json!([i as f64 / 2., 0.5, 60 + i % 2 * 2, 90]))
        .collect();
    let tmp = setup(json!(rows));
    let dir = tmp.path();
    let legato = json!({"op":"performance","layer":"line","performance":{"legato":true}});
    edit(dir, legato);
    let before = fs::read(dir.join("p")).unwrap();
    let spread = |seed: u64| groove(json!({"spread_ms":12,"seed":seed}));
    edit(dir, spread(1));
    let one = times(dir);
    for (i, w) in one.windows(2).enumerate() {
        assert!((w[0].1 - w[1].0).abs() < 1e-5, "{i}: {w:?}");
        assert!((w[1].0 - (i + 1) as f64 / 2.).abs() <= 0.024001, "{w:?}");
    }
    let far = one.iter().enumerate();
    let far = far.map(|(i, n)| (n.0 - i as f64 / 2.) * 500.);
    let (low, high) = far.fold((0_f64, 0_f64), |(a, b), x| (a.min(x), b.max(x)));
    assert!(low < -5. && high > 5., "{low} {high}");
    fs::write(dir.join("p"), &before).unwrap();
    edit(dir, spread(1));
    assert_eq!(times(dir), one);
    fs::write(dir.join("p"), &before).unwrap();
    edit(dir, spread(2));
    assert_ne!(times(dir), one);
    // Another note changes nothing for the rest.
    fs::write(dir.join("p"), &before).unwrap();
    edit(
        dir,
        json!([{"op":"remove","layer":"line","index":0}, spread(1)]),
    );
    near(&times(dir)[..30], &one[1..31]);
}

#[test]
fn legato_joins_and_gaps_survive_a_groove() {
    // Joined, detached by three ticks, overlapped.
    let tmp = setup(json!([
        [0, 1, 60, 90],
        [1, 0.99, 62, 90],
        [2, 1.01, 64, 90],
        [3, 1, 65, 90]
    ]));
    let dir = tmp.path();
    let legato = json!({"op":"performance","layer":"line","performance":{"legato":true}});
    edit(dir, legato);
    let before = fs::read(dir.join("p")).unwrap();
    for seed in 0..40 {
        fs::write(dir.join("p"), &before).unwrap();
        edit(dir, groove(json!({"spread_ms":30,"seed":seed})));
        let t = times(dir);
        let tick = |x: f64| (x * 480.).round() as i64;
        assert_eq!(tick(t[0].1), tick(t[1].0), "{seed}: {t:?}");
        assert!(tick(t[1].1) < tick(t[2].0), "{seed}: {t:?}");
        assert!(tick(t[2].1) >= tick(t[3].0), "{seed}: {t:?}");
    }
}

#[test]
fn groove_refuses_what_it_cannot_do() {
    let tmp = setup(json!([
        [0, 0.05, 60, 90],
        [0.05, 0.05, 60, 90],
        [15.99, 0.01, 60, 90]
    ]));
    let dir = tmp.path();
    for (fields, why) in [
        (json!({}), "at least one of swing"),
        (json!({"swing":0.5}), "at least one of swing"),
        (json!({"swing":0.8}), "swing must be in 0.5..=0.75"),
        (json!({"step":0.25,"late_ms":3}), "only with swing"),
        (json!({"late_ms":300}), "late_ms must be in"),
        (json!({"start":4,"end":4,"late_ms":3}), "start < end"),
        (json!({"start":4,"end":8,"late_ms":3}), "no onsets"),
        (json!({"late_ms":30}), "notes[2] (beat 15.99, key 60)"),
        (json!({"end":0.01,"late_ms":60}), "notes[0]"),
        (json!({"late_ms":3,"swing":null}), "swing"),
        (json!({"late_ms":3,"humanize":2}), "unknown field"),
    ] {
        let e = refused(dir, groove(fields.clone()));
        assert!(e.contains(why), "{fields}: {e}");
    }
    let lock =
        json!({"op":"lock","lock":{"id":"groove","layer":"line","kind":"notes","start":0,"end":4}});
    if cli(dir, &["edit", "p", &lock.to_string()], true)["changed"] == true {
        let e = refused(dir, groove(json!({"end":4,"late_ms":3})));
        assert!(e.contains("groove"), "{e}");
    }
}

#[test]
fn cut_ends_an_earlier_note_where_its_key_is_struck_again() {
    let tmp = setup(json!([[0, 4, 60, 90], [0, 4, 64, 90], [6.1003, 1, 60, 90]]));
    let dir = tmp.path();
    let start = fs::read(dir.join("p")).unwrap();
    // The new note cuts one and is cut by another; the other key rings on.
    let rows =
        json!({"op":"notes","layer":"line","rows":[[1.3337, 0.5, 60, 80], [1.7, 9, 60, 80]]});
    assert!(refused(dir, rows.clone()).contains("overlapping"));
    let mut cut = rows;
    cut["cut"] = json!(true);
    edit(dir, cut);
    near(
        &times(dir),
        &[
            (0., 1.3337),
            (0., 4.),
            (6.1003, 7.1003),
            (1.3337, 1.7),
            (1.7, 6.1003),
        ],
    );
    let together = json!({"op":"notes","layer":"line","cut":true,"rows":[[1.7, 1, 60, 80]]});
    assert!(refused(dir, together).contains("overlapping"));
    fs::write(dir.join("p"), &start).unwrap();
    let mut pattern = json!({"op":"pattern","pattern":{"layer":"line","start":1,"end":8,"step":2,"gate":1,"key":60}});
    assert!(refused(dir, pattern.clone()).contains("conflicts"));
    pattern["pattern"]["cut"] = json!(true);
    edit(dir, pattern);
    near(
        &times(dir),
        &[
            (0., 1.),
            (0., 4.),
            (6.1003, 7.),
            (1., 3.),
            (3., 5.),
            (5., 6.1003),
            (7., 8.),
        ],
    );
}

#[test]
fn a_melody_whose_keys_return_keeps_its_joins() {
    let tmp = setup(json!([
        [0, 0.5, 60, 80],
        [0.5, 0.5, 62, 80],
        [1, 0.5, 60, 80],
        [1.5, 0.5, 62, 80],
        [15, 0.5, 60, 80],
        [15.5, 0.5, 62, 80]
    ]));
    let dir = tmp.path();
    let start = fs::read(dir.join("p")).unwrap();
    edit(dir, groove(json!({"end":2,"swing":0.62})));
    near(
        &times(dir)[..4],
        &[(0., 0.62), (0.62, 1.), (1., 1.62), (1.62, 2.)],
    );
    // A long fraction does not run past the end of the score.
    fs::write(dir.join("p"), &start).unwrap();
    edit(dir, groove(json!({"swing":0.5333333333})));
    near(&times(dir)[4..], &[(15., 15.533333), (15.533333, 16.)]);
}

#[test]
fn cut_strikes_the_key_again_on_a_legato_line_too() {
    let gap = 2. / 480.;
    for (legato, before) in [(false, 0.), (true, gap)] {
        // A held note, one far off, and one that ends a hair over the next.
        let tmp = setup(json!([
            [0, 2.0005, 60, 80],
            [4, 1, 60, 80],
            [8, 1.0005, 60, 80],
            [9, 1, 60, 80]
        ]));
        let dir = tmp.path();
        let line = json!({"op":"performance","layer":"line","performance":{"legato":legato}});
        if legato {
            edit(dir, line);
        }
        let start = fs::read(dir.join("p")).unwrap();
        let want = [
            (0., 2. - before),
            (4., 5.),
            (8., 9.0005),
            (9., 10.),
            (2., 3.),
            (3., 4. - before),
        ];
        let pattern = json!({"op":"pattern","pattern":{"layer":"line","start":2,"end":4,
            "step":1,"key":60,"gate":1,"cut":true}});
        let rows =
            json!({"op":"notes","layer":"line","cut":true,"rows":[[2,1,60,80],[3,1.5,60,80]]});
        for op in [pattern, rows] {
            fs::write(dir.join("p"), &start).unwrap();
            edit(dir, op);
            near(&times(dir), &want);
        }
    }
}

#[test]
fn groove_keeps_legato_keys_apart_and_leaves_the_rest_alone() {
    let tmp = setup(json!([
        [0.5, 0.25, 64, 80],
        [0.6666667, 0.1666667, 62, 80],
        [0.8333333, 0.25, 64, 80]
    ]));
    let dir = tmp.path();
    edit(
        dir,
        json!({"op":"performance","layer":"line","performance":{"legato":true}}),
    );
    edit(dir, groove(json!({"swing":0.62})));
    // A note that follows the next one stops where its own key returns.
    let tmp = setup(json!([[0, 1, 60, 80], [1, 1, 62, 80], [1.25, 0.5, 60, 80]]));
    let dir = tmp.path();
    edit(dir, groove(json!({"swing":0.75,"step":1})));
    near(&times(dir), &[(0., 1.25), (1.5, 2.), (1.25, 1.75)]);
    // At the start of the score there is nothing earlier to move to.
    let tmp = setup(json!([
        [0, 0.05, 60, 80],
        [1, 0.05, 60, 80],
        [8.333, 0.167, 60, 80],
        [8.5, 0.5, 60, 80]
    ]));
    let dir = tmp.path();
    let old = times(dir);
    edit(dir, groove(json!({"end":2,"late_ms":-30})));
    let new = times(dir);
    assert_eq!((new[0], &new[2..]), (old[0], &old[2..]));
    assert!(new[1].0 < 0.97 && (new[1].1 - new[1].0 - 0.05).abs() < 1e-5);
    assert!(refused(dir, groove(json!({"end":0.5,"late_ms":-30}))).contains("would move"));
}
