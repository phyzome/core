//! Effects that are off: the settings stay, the sound is that of a score
//! without them.
mod common;
use phyzome::audio::live::{Field, LayerVoice, Setting};
use phyzome::control::Param;
use phyzome::player::Player;
use phyzome::switches::Effect;
use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str]) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {error}");
    serde_json::from_slice(&out.stdout).unwrap()
}

const EFFECTS: [&str; 20] = [
    "space",
    "delay",
    "room",
    "chorus",
    "cuts",
    "eq",
    "vowel",
    "comp",
    "color",
    "crush",
    "fold",
    "hard_clip",
    "duck",
    "filter",
    "filter_env",
    "free_env",
    "lfo",
    "lfo2",
    "drive",
    "noise",
];

fn lane(param: &str, value: f64) -> Value {
    json!({"param":param,"points":[{"beat":0,"value":value}]})
}

/// The settings of one effect on the layer, and what is left without them.
fn score(without: &[&str]) -> Value {
    let has = |name: &str| !without.contains(&name);
    let mut lanes = vec![lane("dry", 0.8)];
    for (effect, settings) in [
        (
            "delay",
            &[
                ("delay_send", 0.4),
                ("delay_ms", 210.),
                ("delay_feedback", 0.4),
            ][..],
        ),
        ("room", &[("room_send", 0.4), ("room_decay", 0.6)]),
        ("chorus", &[("chorus_send", 0.4)]),
        ("cuts", &[("high_pass_hz", 300.), ("low_pass_hz", 3000.)]),
        ("eq", &[("eq_db", 6.), ("eq_hz", 900.)]),
        ("vowel", &[("vowel_mix", 0.6), ("vowel_sound", 0.3)]),
        (
            "comp",
            &[("comp_mix", 1.), ("threshold_db", -30.), ("ratio", 6.)],
        ),
        ("color", &[("color", 0.4)]),
        ("crush", &[("crush", 0.4)]),
        ("fold", &[("fold", 0.4)]),
        ("hard_clip", &[("hard_clip", 0.4)]),
    ] {
        if has(effect) {
            lanes.extend(settings.iter().map(|&(p, v)| lane(p, v)));
        }
    }
    let amount = |name: &str, v: f64| if has(name) { v } else { 0. };
    let mut synth = json!({"lfo_hz":3,"lfo_depth":amount("lfo", 0.5),"lfo_target":"filter",
        "lfo_wave":"sine","detune_cents":4,"drive":amount("drive", 0.4),"attack_ms":5,"release_ms":120,
        "lfo2_hz":2,"lfo2_depth":amount("lfo2", 0.5),"lfo2_target":"level"});
    let mut performance = json!({"stable":true,"filter_octaves":amount("filter_env", 1.),
        "filter_decay_ms":200,"mod_pitch_semitones":amount("free_env", 3.),"mod_decay_ms":200,
        "noise_level":amount("noise", 0.3)});
    if has("filter") {
        synth["cutoff_hz"] = json!(900);
        synth["resonance"] = json!(0.5);
        performance["cutoff_tracking"] = json!(0.5);
    }
    let mut pad = json!({"id":"pad","voice":"poly","gain":0.4,"pan":0.1,"tone":0.5,
        "space":amount("space", 0.5),"mute":false,"synth":synth,"performance":performance,"lanes":lanes,
        "notes":[{"beat":0,"len":1,"key":50,"vel":80},{"beat":1.5,"len":1,"key":57,"vel":100}],
        "automation":[]});
    if has("duck") {
        pad["duck"] = json!({"layer":"kick","drop_db":12,"attack_ms":5,"release_ms":120});
    }
    json!({"version":1,"title":"Switches","bpm":120,"beats":4,"seed":3,"layers":[
        {"id":"kick","voice":"thump","gain":0.5,"pan":0,"tone":0.4,"space":0,"mute":false,
         "notes":[{"beat":0,"len":0.5,"key":36,"vel":100},{"beat":2,"len":0.5,"key":36,"vel":100}],
         "automation":[]},
        pad]})
}

fn off(mut score: Value, names: &[&str]) -> Value {
    score["layers"][1]["off"] = json!(names);
    score
}

fn player(score: &Value) -> Player {
    Player::open(score.to_string().as_bytes()).unwrap()
}

fn wav(score: &Value) -> Vec<u8> {
    player(score).wav().unwrap()
}

#[test]
fn an_effect_that_is_off_sounds_like_one_that_is_not_there() {
    let names: Vec<_> = Effect::ALL.iter().map(|e| e.id()).collect();
    assert_eq!(names, EFFECTS);
    let full = wav(&score(&[]));
    for name in EFFECTS {
        let silent = wav(&off(score(&[]), &[name]));
        assert!(silent == wav(&score(&[name])), "{name}: not as if removed");
        assert!(silent != full, "{name}: nothing to hear in this test");
    }
    assert!(wav(&off(score(&[]), &EFFECTS)) == wav(&score(&EFFECTS)));
}

#[test]
fn a_tempo_map_changes_nothing_about_it() {
    let mapped = |mut score: Value| {
        score["tempo_map"] = json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":90}]);
        score
    };
    let a = wav(&mapped(off(score(&[]), &["delay", "eq", "lfo"])));
    assert!(a == wav(&mapped(score(&["delay", "eq", "lfo"]))));
}

#[test]
fn off_and_on_keep_the_settings_and_remove_takes_them() {
    let plain = score(&[]);
    let mut p = player(&plain);
    let before = p.score().unwrap();
    let edit = |p: &mut Player, op: Value| p.edit(&op.to_string());
    let read = |p: &Player| -> Value { serde_json::from_slice(&p.score().unwrap()).unwrap() };
    edit(
        &mut p,
        json!({"op":"effects","layer":"pad","off":["room","delay"]}),
    )
    .unwrap();
    assert_eq!(read(&p)["layers"][1]["off"], json!(["delay", "room"]));
    // Twice is no error, and an effect without settings can be switched.
    edit(&mut p, json!({"op":"effects","layer":"pad","off":["room"]})).unwrap();
    edit(
        &mut p,
        json!({"op":"effects","layer":"pad","on":["room","delay","crush"]}),
    )
    .unwrap();
    assert!(
        p.score().unwrap() == before,
        "off and on again changed the score"
    );
    for name in EFFECTS {
        let mut p = player(&off(plain.clone(), &[name]));
        edit(
            &mut p,
            json!({"op":"effects","layer":"pad","remove":[name]}),
        )
        .unwrap();
        let left = player(&score(&[name])).score().unwrap();
        assert!(p.score().unwrap() == left, "{name}: something was left");
    }
}

#[test]
fn remove_takes_links_and_only_the_gestures_it_empties() {
    let mut with = score(&["room", "delay"]);
    let points = json!([{"beat":0,"value":0},{"beat":4,"value":1}]);
    with["layers"][1]["gestures"] = json!([
        {"id":"wet","points":points,"links":[{"param":"room_send","from":0,"to":0.5}]},
        {"id":"both","points":points,"links":[{"param":"delay_send","from":0,"to":0.5},
            {"param":"tone","from":0.2,"to":0.6}]}]);
    let mut p = player(&with);
    p.edit(r#"{"op":"effects","layer":"pad","remove":["room","delay"]}"#)
        .unwrap();
    let after: Value = serde_json::from_slice(&p.score().unwrap()).unwrap();
    let gestures = after["layers"][1]["gestures"].as_array().unwrap();
    assert_eq!(gestures.len(), 1);
    assert_eq!(gestures[0]["id"], "both");
    assert_eq!(gestures[0]["links"].as_array().unwrap().len(), 1);
}

#[test]
fn refusals_name_the_problem() {
    let mut p = player(&score(&[]));
    for (op, want) in [
        (json!({"op":"effects","layer":"pad"}), "at least one"),
        (
            json!({"op":"effects","layer":"pad","off":["eq"],"on":["eq"]}),
            "eq is named twice",
        ),
        (json!({"op":"effects","layer":"pad","off":["echo"]}), "echo"),
        (
            json!({"op":"effects","layer":"nobody","off":["eq"]}),
            "unknown layer",
        ),
    ] {
        let error = p.edit(&op.to_string()).unwrap_err();
        assert!(error.contains(want), "{op}: {error}");
    }
    for names in [
        json!(["eq", "eq"]),
        json!(["echo"]),
        json!("eq"),
        json!(null),
    ] {
        let mut wrong = score(&[]);
        wrong["layers"][1]["off"] = names;
        assert!(Player::open(wrong.to_string().as_bytes()).is_err());
    }
}

#[test]
fn an_edit_says_what_is_not_heard() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("s.json"), off(score(&[]), &["room"]).to_string()).unwrap();
    let warned = |ops: Value| -> Vec<String> {
        let reply = cli(dir, &["diff", "s.json", &ops.to_string()]);
        let list = reply["warnings"].as_array().cloned().unwrap_or_default();
        list.iter()
            .map(|w| w.as_str().unwrap().to_owned())
            .collect()
    };
    let send = json!({"op":"set","layer":"pad","param":"room_send","value":0.7});
    let got = warned(send.clone());
    assert!(got.iter().any(|w| w.contains("room is off")), "{got:?}");
    let speed = json!([{"op":"effects","layer":"pad","off":["lfo"]},
        {"op":"set","layer":"pad","param":"lfo_hz","value":5}]);
    let got = warned(speed);
    assert!(got.iter().any(|w| w.contains("lfo is off")), "{got:?}");
    let on = json!({"op":"effects","layer":"pad","on":["room"]});
    let got = warned(json!([send, on]));
    assert!(!got.iter().any(|w| w.contains("is off")), "{got:?}");
    let dry = json!({"op":"set","layer":"pad","param":"dry","value":0});
    let rest = json!({"op":"effects","layer":"pad","off":["space","delay","chorus"]});
    for both in [json!([dry, rest]), json!([rest, dry])] {
        let got = warned(both);
        assert!(
            got.iter().any(|w| w.contains("the layer is silent")),
            "{got:?}"
        );
    }
    // A locked layer refuses a switch like any other edit.
    let lock = json!([{"op":"lock","lock":{"id":"keep","kind":"layer","layer":"pad"}},
        {"op":"effects","layer":"pad","off":["eq"]}]);
    let out = common::phyzome(dir)
        .args(["diff", "s.json", &lock.to_string()])
        .output()
        .unwrap();
    assert!(!out.status.success(), "a locked layer was switched");
    // The score itself is shown with its list.
    let shown = cli(dir, &["inspect", "s.json"]);
    assert_eq!(shown["layers"][1]["off"], json!(["room"]));
}

#[test]
fn live_playing_leaves_it_out_and_a_knob_cannot_open_it() {
    let parse = |v: Value| serde_json::from_value(v).unwrap();
    let play = |score: Value, turn: bool| {
        let mut voice = LayerVoice::prepare(&parse(score), "pad").unwrap();
        if turn {
            for knob in [
                Setting::Field(Field::Space),
                Setting::Lane(Param::Drive),
                Setting::Lane(Param::LfoDepth),
                Setting::Lane(Param::CutoffHz),
            ] {
                voice.set(knob, 0.9);
            }
        }
        let mut out = vec![[0.; 2]; voice.frames()];
        voice.process(&mut out);
        out
    };
    let names = ["space", "drive", "lfo", "filter", "duck"];
    let without = play(score(&names), false);
    assert!(play(off(score(&[]), &names), false) == without);
    assert!(play(off(score(&[]), &names), true) == without);
}
