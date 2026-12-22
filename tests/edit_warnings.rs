//! Warning receipts are advisory: the edits still commit, and inert edits
//! leave the corresponding synthetic stem unchanged.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

const HIT: &str = "test_hit";
const KEYS: &str = "test_keys";
const AIR: &str = "test_air";

fn cli(dir: &Path, args: &[&str], success: bool) -> Value {
    let out = common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    if !success {
        assert!(out.stdout.is_empty(), "{args:?}: unexpected error receipt");
    }
    serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
}

fn score(dir: &Path, layer: &str, voice: &str, with_note: bool) {
    let request = json!({"title":"Warnings","beats":1,"bpm":120,"seed":42,
        "layers":[{"id":layer,"voice":voice,"gain":0.25,"tone":0.2,"space":0}]});
    cli(dir, &["new", "p", &request.to_string()], true);
    if with_note {
        let insert = json!({"op":"insert","layer":layer,
            "note":{"beat":0,"len":0.75,"key":60,"vel":90}});
        cli(dir, &["edit", "p", &insert.to_string()], true);
    }
}

fn set(layer: &str, param: &str, value: f64) -> Value {
    json!({"op":"set","layer":layer,"param":param,"value":value})
}

fn lane(layer: &str, param: &str, value: f64) -> Value {
    json!({"op":"lane","layer":layer,"lane":{
        "param":param,"points":[{"beat":0,"value":value}]}})
}

fn stem(dir: &Path, print: &str, layer: &str) -> Vec<u8> {
    cli(dir, &["render", "p", print], true);
    let wav = fs::read(dir.join(print).join("stems").join(format!("{layer}.wav"))).unwrap();
    assert!(wav[44..].iter().any(|&b| b != 0), "{print}: silent stem");
    wav
}

struct Warning<'a> {
    op: usize,
    layer: &'a str,
    param: &'a str,
    reason: &'a [&'a str],
}

fn warnings(reply: &Value) -> Vec<&str> {
    let Some(warnings) = reply.get("warnings") else {
        return vec![];
    };
    warnings
        .as_array()
        .expect("warnings must be an optional array")
        .iter()
        .map(|warning| warning.as_str().expect("warnings must be strings"))
        .collect()
}

fn check(dir: &Path, ops: Value, changed: bool, expected: &[Warning<'_>]) {
    let input = ops.to_string();
    let project = dir.join("p");
    let before = fs::read(&project).unwrap();
    let diff = cli(dir, &["diff", "p", &input], true);
    assert_eq!(
        fs::read(&project).unwrap(),
        before,
        "diff wrote the project"
    );
    let edit = cli(dir, &["edit", "p", &input], true);
    for (command, reply) in [("diff", &diff), ("edit", &edit)] {
        assert_eq!(reply["changed"], changed, "{command} {ops}: {reply}");
        let actual = warnings(reply);
        assert_eq!(actual.len(), expected.len(), "{command} {ops}: {reply}");
        for want in expected {
            let prefix = format!("op {} ", want.op);
            let message = actual
                .iter()
                .find(|message| message.starts_with(&prefix))
                .unwrap_or_else(|| panic!("{command} {ops}: missing {prefix:?} in {actual:?}"));
            let text = message.to_ascii_lowercase();
            assert!(
                text.contains(want.layer)
                    && text.contains(want.param)
                    && want.reason.iter().any(|term| text.contains(*term)),
                "{command} {ops}: expected layer {:?}, param {:?}, and a reason like {:?} in {message:?}",
                want.layer,
                want.param,
                want.reason
            );
        }
    }
    assert_eq!(warnings(&diff), warnings(&edit), "{ops}");
    assert_eq!(fs::read(&project).unwrap() != before, changed, "{ops}");
}

#[test]
fn custom_bank_warns_for_bypassed_kit_controls_but_respects_noise_lane() {
    for (custom, noise_lane) in [(true, false), (true, true), (false, false)] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, HIT, "thump", true);
        let mut setup = vec![set(HIT, "noise", 0.)];
        if custom {
            setup.push(json!({"op":"resonators","layer":HIT,
                "modes":[{"frequency_hz":220,"amplitude":0.3,"decay_ms":120}]}));
        }
        if noise_lane {
            // Fixed noise remains zero, but the lane supplies noise at the hit.
            setup.push(lane(HIT, "noise", 0.5));
        }
        cli(dir, &["edit", "p", &json!(setup).to_string()], true);
        let baseline = stem(dir, "before", HIT);

        for (param, change, pitched_only) in [
            ("tune_semitones", set(HIT, "tune_semitones", 7.), true),
            ("body", set(HIT, "body", 0.2), true),
            ("strike", set(HIT, "strike", 0.1), true),
            ("damping", set(HIT, "damping", 0.1), false),
            ("decay_ms", set(HIT, "decay_ms", 80.), false),
            ("tone", set(HIT, "tone", 0.95), false),
            (
                "cc1",
                json!({"op":"automation","layer":HIT,"points":[{"beat":0,"value":0.1}]}),
                false,
            ),
        ] {
            let inert = custom && (pitched_only || !noise_lane);
            let expected = [Warning {
                op: 0,
                layer: HIT,
                param,
                reason: if pitched_only {
                    &["resonator", "custom", "bank"]
                } else {
                    &["noise"]
                },
            }];
            check(dir, change, true, if inert { &expected } else { &[] });
            assert_eq!(
                baseline == stem(dir, param, HIT),
                inert,
                "{param}, custom={custom}, noise lane={noise_lane}"
            );
            cli(dir, &["undo", "p"], true);
        }
    }
}

#[test]
fn final_lane_or_gesture_masks_the_fixed_value_unless_removed() {
    for (writer, install, remove) in [
        (
            "lane",
            lane(KEYS, "tone", 0.3),
            json!({"op":"remove_lane","layer":KEYS,"param":"tone"}),
        ),
        (
            "gesture",
            json!({"op":"gesture","layer":KEYS,"gesture":{"id":"brightness",
                "links":[{"param":"tone","from":0.2,"to":0.4}],
                "points":[{"beat":0,"value":0.5}]}}),
            json!({"op":"remove_gesture","layer":KEYS,"id":"brightness"}),
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, KEYS, "poly", true);
        let tone = set(KEYS, "tone", 0.9);
        // Adding the writer later in the batch still masks the first edit.
        check(
            dir,
            json!([tone, install]),
            true,
            &[Warning {
                op: 0,
                layer: KEYS,
                param: "tone",
                reason: &[writer],
            }],
        );
        let baseline = stem(dir, "masked", KEYS);
        check(
            dir,
            json!([set(KEYS, "pan", 0.), set(KEYS, "tone", 0.7)]),
            true,
            &[Warning {
                op: 1,
                layer: KEYS,
                param: "tone",
                reason: &[writer],
            }],
        );
        assert!(baseline == stem(dir, "still_masked", KEYS), "{writer}");
        check(dir, json!([tone, remove]), true, &[]);
        assert!(baseline != stem(dir, "unmasked", KEYS), "{writer}");
    }
}

#[test]
fn bed_only_ignores_note_filter_lanes_but_bed_with_notes_does_not() {
    for with_note in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, AIR, "round", with_note);
        let setup = json!([
            {"op":"continuous","layer":AIR,"settings":{"color":"pink","seed":1}},
            lane(AIR, "cutoff_hz", 300.),
            lane(AIR, "resonance", 0.)
        ]);
        cli(dir, &["edit", "p", &setup.to_string()], true);
        let before = stem(dir, "before", AIR);
        for (param, value) in [("cutoff_hz", 9000.), ("resonance", 1.)] {
            let expected = [Warning {
                op: 0,
                layer: AIR,
                param,
                reason: &[
                    "no notes",
                    "without notes",
                    "note-free",
                    "bed",
                    "continuous",
                ],
            }];
            check(
                dir,
                lane(AIR, param, value),
                true,
                if with_note { &[] } else { &expected },
            );
            assert_eq!(
                before != stem(dir, param, AIR),
                with_note,
                "{param}, with note={with_note}"
            );
            cli(dir, &["undo", "p"], true);
        }
    }
}

#[test]
fn full_fm_replaces_poly_tone_but_subthreshold_or_falling_fm_does_not() {
    for (index, end, inert) in [
        (1., None, true),
        (2., None, true),
        (0.99, None, false),
        (1., Some(0.5), false),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, KEYS, "poly", true);
        let mut fm = lane(KEYS, "fm_index", index);
        if let Some(end) = end {
            fm["lane"]["points"]
                .as_array_mut()
                .unwrap()
                .push(json!({"beat":0.5,"value":end}));
        }
        cli(dir, &["edit", "p", &fm.to_string()], true);
        let before = stem(dir, "before", KEYS);
        let expected = [Warning {
            op: 0,
            layer: KEYS,
            param: "tone",
            reason: &["fm", "frequency modulation"],
        }];
        check(
            dir,
            set(KEYS, "tone", 0.9),
            true,
            if inert { &expected } else { &[] },
        );
        assert_eq!(
            before == stem(dir, "after", KEYS),
            inert,
            "fm_index={index}, end={end:?}"
        );
    }
}

#[test]
fn noop_unrelated_and_failed_batches_do_not_warn() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, KEYS, "poly", true);
    let writer = lane(KEYS, "tone", 0.3);
    cli(dir, &["edit", "p", &writer.to_string()], true);
    let noop = set(KEYS, "tone", 0.2);
    check(dir, noop.clone(), false, &[]);
    check(dir, json!([noop, set(KEYS, "pan", 0.5)]), true, &[]);

    let project = dir.join("p");
    let undo = dir.join(".p.phyzome-undo");
    let before = fs::read(&project).unwrap();
    let history = fs::read(&undo).unwrap();
    let bad = json!([set(KEYS, "tone", 0.9), set(KEYS, "pan", 10.)]).to_string();
    for command in ["diff", "edit"] {
        let error = cli(dir, &[command, "p", &bad], false);
        assert!(error["error"].as_str().unwrap().contains("pan"), "{error}");
        assert!(error.get("warnings").is_none(), "{error}");
        assert_eq!(fs::read(&project).unwrap(), before);
        assert_eq!(fs::read(&undo).unwrap(), history);
    }
}

#[test]
fn overwritten_patch_does_not_get_credit_for_the_new_voices_default() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, KEYS, "poly", true);
    check(
        dir,
        json!([
            set(KEYS, "drive", 0.95),
            {"op":"set","layer":KEYS,"param":"voice","value":"round"},
            lane(KEYS,"drive",0.1),
            lane(KEYS,"gain",0.5),
            set(KEYS,"gain",0.4),
            set(KEYS,"gain_db",0.)
        ]),
        true,
        &[Warning {
            op: 5,
            layer: KEYS,
            param: "gain_db",
            reason: &["lane"],
        }],
    );
}

#[test]
fn noise_gesture_overrides_fixed_noise_and_later_hits_may_use_noise() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, HIT, "thump", true);
    let gesture = |last| {
        json!({"op":"gesture","layer":HIT,"gesture":{
            "id":"wire","links":[{"param":"noise","from":0,"to":0.7}],
            "points":[{"beat":0,"value":0},{"beat":0.5,"value":last}]
        }})
    };
    let setup = json!([
        {"op":"resonators","layer":HIT,
         "modes":[{"frequency_hz":220,"amplitude":0.3,"decay_ms":120}]},
        {"op":"insert","layer":HIT,"note":{"beat":0.5,"len":0.25,"key":62,"vel":100}},
        gesture(0.)
    ]);
    cli(dir, &["edit", "p", &setup.to_string()], true);
    let before = stem(dir, "before", HIT);
    check(
        dir,
        set(HIT, "tone", 0.9),
        true,
        &[Warning {
            op: 0,
            layer: HIT,
            param: "tone",
            reason: &["noise"],
        }],
    );
    assert!(before == stem(dir, "silent_noise", HIT));
    check(dir, gesture(1.), true, &[]);
    let active = stem(dir, "active_noise", HIT);
    check(dir, set(HIT, "tone", 0.2), true, &[]);
    assert!(active != stem(dir, "active_tone", HIT));
}

#[test]
fn values_op_warnings_equal_the_same_entries_as_separate_set_ops() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, KEYS, "poly", true);
    let writer = lane(KEYS, "tone", 0.3);
    cli(dir, &["edit", "p", &writer.to_string()], true);

    let values_op = json!({"op":"set","layer":KEYS,"values":{"tone":0.9,"pan":0.1}});
    let separate = json!([
        {"op":"set","layer":KEYS,"param":"tone","value":0.9},
        {"op":"set","layer":KEYS,"param":"pan","value":0.1}
    ]);
    let values_reply = cli(dir, &["diff", "p", &values_op.to_string()], true);
    let separate_reply = cli(dir, &["diff", "p", &separate.to_string()], true);
    let values_warnings = warnings(&values_reply);
    assert_eq!(values_warnings.len(), 1, "{values_reply}");
    assert_eq!(values_warnings, warnings(&separate_reply));
}

/// `gain_db` inside `values` targets the same special `gain` (`db:true`)
/// target as the single-param form, both set absolutely and with `by`.
#[test]
fn values_op_warnings_for_gain_db_equal_the_same_entry_as_a_separate_set_op() {
    for by in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, KEYS, "poly", true);
        let writer = lane(KEYS, "gain", 0.5);
        cli(dir, &["edit", "p", &writer.to_string()], true);

        let (values_op, separate) = if by {
            (
                json!({"op":"set","layer":KEYS,"values":{"gain_db":{"by":-3}}}),
                json!([{"op":"set","layer":KEYS,"param":"gain_db","by":-3}]),
            )
        } else {
            (
                json!({"op":"set","layer":KEYS,"values":{"gain_db":-6}}),
                json!([{"op":"set","layer":KEYS,"param":"gain_db","value":-6}]),
            )
        };
        let values_reply = cli(dir, &["diff", "p", &values_op.to_string()], true);
        let separate_reply = cli(dir, &["diff", "p", &separate.to_string()], true);
        let values_warnings = warnings(&values_reply);
        assert_eq!(values_warnings.len(), 1, "{by}: {values_reply}");
        assert!(
            values_warnings[0].contains("gain_db"),
            "{by}: {values_reply}"
        );
        assert_eq!(values_warnings, warnings(&separate_reply), "{by}");
    }
}

/// Several entries in one `values` op, two of them masked by an earlier
/// lane writer and one not, warn exactly as the same entries written as
/// separate `set` ops would.
#[test]
fn values_op_with_several_entries_masks_the_same_ones_as_separate_set_ops() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, KEYS, "poly", true);
    let writers = json!([lane(KEYS, "tone", 0.9), lane(KEYS, "width", 0.8)]);
    cli(dir, &["edit", "p", &writers.to_string()], true);

    let values_op = json!({"op":"set","layer":KEYS,"values":{"tone":0.5,"width":0.5,"gain":0.6}});
    let separate = json!([
        {"op":"set","layer":KEYS,"param":"tone","value":0.5},
        {"op":"set","layer":KEYS,"param":"width","value":0.5},
        {"op":"set","layer":KEYS,"param":"gain","value":0.6}
    ]);
    let values_reply = cli(dir, &["diff", "p", &values_op.to_string()], true);
    let separate_reply = cli(dir, &["diff", "p", &separate.to_string()], true);
    let values_warnings = warnings(&values_reply);
    assert_eq!(values_warnings.len(), 2, "{values_reply}");
    assert!(
        values_warnings.iter().any(|w| w.contains("tone")),
        "{values_reply}"
    );
    assert!(
        values_warnings.iter().any(|w| w.contains("width")),
        "{values_reply}"
    );
    // Each form's own warnings name the right op (one op for `values`, three
    // for the separate ops): compare the entry each names, not which op.
    let without_op = |w: &&str| {
        w.split_once("): ")
            .map_or((*w).into(), |(_, rest)| rest.into())
    };
    let mut a: Vec<String> = values_warnings.iter().map(without_op).collect();
    let mut b: Vec<String> = warnings(&separate_reply).iter().map(without_op).collect();
    a.sort();
    b.sort();
    assert_eq!(a, b);
}

#[test]
fn automation_can_still_use_the_fixed_pan_or_lfo_clock() {
    for (param, held, value) in [("pan", 0.75, 0.750000029), ("lfo_hz", 0.18, 6.)] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let request = json!({"title":"Precision","beats":8,"bpm":120,"seed":42,
            "layers":[{"id":"probe","voice":"poly","gain":2,"tone":0.2,"space":0}]});
        cli(dir, &["new", "p", &request.to_string()], true);
        let mut ops = vec![
            json!({"op":"insert","layer":"probe","note":{"beat":0,"len":6,"key":43,"vel":127}}),
            lane("probe", param, held),
        ];
        if param == "lfo_hz" {
            ops.push(set("probe", "lfo_depth", 1.));
            ops.push(json!({"op":"set","layer":"probe","param":"lfo_target","value":"pitch"}));
        }
        cli(dir, &["edit", "p", &json!(ops).to_string()], true);
        let before = stem(dir, "before", "probe");
        check(dir, set("probe", param, value), true, &[]);
        assert!(before != stem(dir, "after", "probe"), "{param}");
    }
}

#[test]
fn an_lfo_on_a_bed_without_notes_warns() {
    for notes in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        score(dir, AIR, "poly", notes);
        let bed = json!({"op":"continuous","layer":AIR,"settings":{"color":"pink","seed":1}});
        cli(dir, &["edit", "p", &bed.to_string()], true);
        let baseline = stem(dir, "before", AIR);
        for (i, op) in [
            set(AIR, "lfo_depth", 0.8),
            set(AIR, "lfo2_depth", 0.8),
            lane(AIR, "lfo_depth", 0.5),
        ]
        .into_iter()
        .enumerate()
        {
            let param = ["lfo_depth", "lfo2_depth", "lfo_depth"][i];
            let warning = Warning {
                op: 0,
                layer: AIR,
                param,
                reason: &["lfos move notes"],
            };
            let expected = if notes { vec![] } else { vec![warning] };
            check(dir, op, true, &expected);
            let same = stem(dir, &format!("after{i}"), AIR) == baseline;
            assert_eq!(same, !notes, "{param}");
        }
        // Turning it off again is not worth a word.
        check(dir, set(AIR, "lfo2_depth", 0.), true, &[]);
    }
}

#[test]
fn a_return_level_without_its_send_warns() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    score(dir, KEYS, "poly", true);
    for (level, send) in [("delay_level", "delay_send"), ("room_level", "room_send")] {
        let warning = Warning {
            op: 0,
            layer: KEYS,
            param: level,
            reason: &[send],
        };
        check(dir, set(KEYS, level, 2.), true, &[warning]);
        check(
            dir,
            json!([set(KEYS, level, 3.), set(KEYS, send, 0.5)]),
            true,
            &[],
        );
    }
}
