mod common;

use serde_json::{Value, json};
use std::{ffi::OsString, fs, path::Path};

const PIECE: &str = r#"{"title":"Batch","bpm":120,"beats":4,"layers":[{"id":"bass","voice":"bass"},{"id":"pad","voice":"pad"}]}"#;
const TEMPO: &str = r#"{"op":"tempo","bpm":120}"#;

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(if ok { 0 } else { 1 }), "{stderr}");
    if ok {
        assert!(stderr.is_empty(), "{stderr}");
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        assert!(out.stdout.is_empty(), "{out:?}");
        let reply: Value = serde_json::from_slice(&out.stderr).unwrap();
        let error = reply["error"].as_str().expect("error must remain a string");
        assert_eq!(
            reply,
            json!({"ok":false,"version":env!("CARGO_PKG_VERSION"),"error":error})
        );
        reply
    }
}

fn project() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    run(temp.path(), &["new", "p", PIECE], true);
    temp
}

fn reject_both(dir: &Path, ops: &str) -> String {
    let diff = run(dir, &["diff", "p", ops], false);
    assert_eq!(run(dir, &["edit", "p", ops], false), diff);
    diff["error"].as_str().unwrap().into()
}

fn ordered(error: &str, diagnostics: &[&str]) {
    let mut rest = error;
    for want in diagnostics {
        let (_, tail) = rest
            .split_once(want)
            .unwrap_or_else(|| panic!("missing or out of order: {want}\n{error}"));
        rest = tail;
    }
}

#[test]
fn mixed_errors_use_only_successful_predecessors_and_never_commit() {
    let temp = project();
    let dir = temp.path();
    run(
        dir,
        &[
            "edit",
            "p",
            r#"[
                {"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}},
                {"op":"lock","lock":{"id":"keep","kind":"layer","layer":"pad"}}
            ]"#,
        ],
        true,
    );
    run(dir, &["take", "p", "save", "baseline"], true);
    run(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"bass","param":"gain","value":0.2}"#,
        ],
        true,
    );
    run(dir, &["undo", "p"], true); // Populate redo while keeping a live take.

    let snapshot = || {
        [
            "p",
            ".p.phyzome-undo",
            ".p.phyzome-redo",
            ".p.phyzome-feed",
            ".p.phyzome-takes/baseline.json",
            ".p.phyzome-takes/.active-v1",
        ]
        .map(|name| fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")))
    };
    let watch = run(dir, &["watch", "p"], true);
    let poll = || {
        run(
            dir,
            &["watch", "p", "--since", watch["cursor"].as_str().unwrap()],
            true,
        )
    };
    let takes = run(dir, &["take", "p", "list"], true);
    assert_eq!(takes["active_take"], "baseline");
    let before = snapshot();

    // 1 needs 0. 3 must not see the invalid note pushed by 2. 7 must
    // still see the pad note after 5's failed removal and 6's valid unlock.
    let error = reject_both(
        dir,
        r#"[
            {"op":"insert","layer":"bass","note":{"beat":0,"len":1,"key":45,"vel":80}},
            {"op":"modify","layer":"bass","index":0,"note":{"beat":0,"len":1,"key":46,"vel":80}},
            {"op":"insert","layer":"bass","note":{"beat":4,"len":1,"key":47,"vel":80}},
            {"op":"remove","layer":"bass","index":1},
            {"op":"set","layer":"bass","param":"tone","value":0.25,"surprise":true},
            {"op":"remove","layer":"pad","index":0},
            {"op":"unlock","id":"keep"},
            {"op":"remove","layer":"pad","index":0},
            {"op":"set","layer":"bass","param":"tone"}
        ]"#,
    );
    ordered(
        &error,
        &[
            "op 2 (insert):",
            "beat must be in 0..4",
            "op 3 (remove): index: unknown note index 1: the layer has 1 notes",
            "op 4 (set): unknown field `surprise`",
            "op 5 (remove): lock keep protects layer pad",
            "op 8 (set): missing field `value`",
        ],
    );
    for index in [0, 1, 6, 7] {
        assert!(!error.contains(&format!("op {index} (")), "{error}");
    }
    assert_eq!(snapshot(), before);
    let idle = poll();
    assert_eq!(idle["events"], json!([]));
    assert_eq!(idle["resync"], false);
    assert_eq!(idle["cursor"], watch["cursor"]);
    assert_eq!(idle["revision"], watch["revision"]);
    assert_eq!(run(dir, &["take", "p", "list"], true), takes);

    let corrected = r#"[
        {"op":"insert","layer":"bass","note":{"beat":0,"len":1,"key":45,"vel":80}},
        {"op":"modify","layer":"bass","index":0,"note":{"beat":0,"len":1,"key":46,"vel":80}},
        {"op":"insert","layer":"bass","note":{"beat":2,"len":1,"key":47,"vel":80}},
        {"op":"set","layer":"bass","param":"tone","value":0.25},
        {"op":"unlock","id":"keep"},
        {"op":"remove","layer":"pad","index":0}
    ]"#;
    let preview = run(dir, &["diff", "p", corrected], true);
    assert_eq!(preview["changed"], true);
    assert_eq!(preview["revision"], watch["revision"]);
    assert_eq!(snapshot(), before);
    let applied = run(
        dir,
        &[
            "edit",
            "p",
            corrected,
            "--if-match",
            preview["revision"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(applied["changed"], true);
    let score = run(dir, &["inspect", "p"], true);
    assert_eq!(
        score["layers"][0]["notes"],
        json!([{"beat":0.,"len":1.,"key":46,"vel":80},{"beat":2.,"len":1.,"key":47,"vel":80}])
    );
    assert_eq!(score["layers"][0]["tone"], 0.25);
    assert_eq!(score["layers"][1]["notes"], json!([]));
    run(
        dir,
        &[
            "undo",
            "p",
            "--if-match",
            applied["revision"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), before[0]);
    assert_eq!(run(dir, &["take", "p", "list"], true), takes);
    let replay = poll();
    let events = replay["events"].as_array().unwrap();
    assert_eq!(events.len(), 2, "{replay}");
    assert_eq!(events[0]["command"], "edit");
    assert_eq!(events[1]["command"], "undo");
    assert_eq!(replay["revision"], watch["revision"]);
}

#[test]
fn duplicate_fields_are_not_erased_when_batch_ops_are_split() {
    let temp = project();
    let error = reject_both(
        temp.path(),
        r#"[
            {"op":"tempo","bpm":100,"bpm":120},
            {"op":"insert","layer":"bass","note":{"beat":0,"len":1,"key":45,"vel":80,"vel":90}},
            {"op":"remove","layer":"bass","index":0}
        ]"#,
    );
    ordered(
        &error,
        &[
            "op 0 (tempo): duplicate field `bpm`",
            "op 1 (insert):",
            "duplicate field `vel`",
            "op 2 (remove): index: unknown note index 0: the layer has no notes",
        ],
    );
}

/// A `notes` op later in a batch, with its last row invalid: the batch
/// commits nothing, including the earlier valid op, and the error names
/// the failing row.
#[test]
fn a_notes_op_with_an_invalid_last_row_leaves_the_whole_batch_uncommitted() {
    let temp = project();
    let dir = temp.path();
    let before = fs::read(dir.join("p")).unwrap();
    let error = reject_both(
        dir,
        r#"[
            {"op":"set","layer":"bass","param":"tone","value":0.4},
            {"op":"notes","layer":"bass","rows":[
                [0,1,45,80],
                [1,1,47,80],
                [2,1,200,80]
            ]}
        ]"#,
    );
    assert_eq!(
        error,
        "op 1 (notes): rows[2][2]: key must be an integer in 0..=127, got number 200"
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);

    // An unknown layer, and a layer locked for notes, behave as `insert`.
    let error = reject_both(dir, r#"{"op":"notes","layer":"nope","rows":[[0,1,45,80]]}"#);
    assert_eq!(
        error,
        "op 0 (notes): layer: unknown layer: nope; the layers are bass, pad"
    );

    run(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"lock","lock":{"id":"keep","kind":"notes","layer":"bass"}}"#,
        ],
        true,
    );
    let error = reject_both(dir, r#"{"op":"notes","layer":"bass","rows":[[0,1,45,80]]}"#);
    assert!(error.contains("lock keep protects layer bass"), "{error}");
}

#[test]
fn malformed_batch_reports_whole_input_location_not_partial_diagnostics() {
    let temp = project();
    let error = reject_both(temp.path(), "[\n{\"op\":\"tempo\",\"bpm\":\"fast\"},\n]");
    assert!(
        error.starts_with("invalid edit: JSON syntax error:"),
        "{error}"
    );
    assert!(
        error.contains("trailing comma at line 3 column 1"),
        "{error}"
    );
    assert!(error.contains("<<HERE"), "{error}");
    assert!(!error.contains("op 0 ("), "{error}");
}

#[test]
fn single_operation_errors_keep_their_existing_format() {
    let temp = project();
    let dir = temp.path();
    let semantic = r#"{"op":"remove","layer":"bass","index":0}"#;
    let decode = r#"{"op":"insert","layer":"bass","note":{"beat":0,"len":1,"key":45}}"#;
    for (op, expected) in [
        (
            semantic,
            "op 0 (remove): index: unknown note index 0: the layer has no notes",
        ),
        (
            decode,
            "invalid edit: op 0 (insert): note: missing field `vel`; required: beat, len, key, vel",
        ),
    ] {
        for input in [op.to_string(), format!("[{op}]")] {
            let error = reject_both(dir, &input);
            if op == semantic {
                assert_eq!(error, expected);
            } else {
                assert!(error.starts_with(expected), "{error}");
                let location = if input.starts_with('[') {
                    "line 1, column "
                } else {
                    "line 0, column 0"
                };
                assert!(error.contains(location), "{error}");
            }
        }
    }
}

#[test]
fn batch_count_and_input_byte_limits_are_preserved() {
    let temp = project();
    let dir = temp.path();
    let batch = |n| format!("[{}]", vec![TEMPO; n].join(","));
    assert_eq!(reject_both(dir, "[]"), "expected 1..=256 edits, got 0");
    assert_eq!(
        reject_both(dir, &batch(257)),
        "expected 1..=256 edits, got 257"
    );
    for cmd in ["diff", "edit"] {
        assert_eq!(run(dir, &[cmd, "p", &batch(256)], true)["changed"], false);

        // Bypass exec's per-argument size limit on Linux, not the CLI parser.
        // These calls run inside the test process. While another test thread
        // starts a child, that child briefly shares this directory's lock
        // until it execs, so a lock refusal here is retried.
        let call = |input: &str| {
            common::retry_while_locked(|| {
                phyzome::cli::run(
                    [
                        OsString::from(cmd),
                        dir.join("p").into_os_string(),
                        OsString::from(input),
                    ]
                    .into_iter(),
                )
            })
        };
        let at_limit = format!("{TEMPO}{}", " ".repeat(128 * 1024 - TEMPO.len()));
        assert!(call(&at_limit).is_ok());
        match call(&(at_limit + " ")) {
            Err(e) => assert_eq!(
                e.error,
                "edit exceeds 128 KiB (131072 bytes), got 131073 bytes"
            ),
            Ok(_) => panic!("{cmd} accepted more than 128 KiB"),
        }
    }
}

#[test]
fn lock_retry_gives_up_after_the_cap_names_tries_exceeded() {
    let calls = std::cell::Cell::new(0u32);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        common::retry_while_locked(|| -> Result<(), phyzome::cli::Failure> {
            calls.set(calls.get() + 1);
            Err("cannot lock output parent: x".to_string().into())
        })
    }));
    let panic = match result {
        Ok(_) => panic!("a lock that is never released must panic, not hang"),
        Err(panic) => panic,
    };
    let message = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_default();
    assert!(
        message.contains("cannot lock output parent") && message.contains("200 tries"),
        "{message}"
    );
    assert_eq!(calls.get(), common::LOCK_RETRIES);
}

#[test]
fn harmony_is_standalone_even_with_a_valid_companion() {
    let temp = project();
    let dir = temp.path();
    let harmony = r#"{"op":"harmony","layer":"pad","index":0,"id":"part","root":0,"scale":"major","interval":3,"min_midi":48,"max_midi":84,"gain":0.5,"pan":0}"#;
    for batch in [
        format!("[{harmony},{TEMPO}]"),
        format!("[{TEMPO},{harmony}]"),
    ] {
        assert_eq!(
            reject_both(dir, &batch),
            "harmony must be a standalone edit"
        );
    }
    for input in [harmony.to_string(), format!("[{harmony}]")] {
        assert_eq!(
            reject_both(dir, &input),
            "op 0 (harmony): harmony requires an existing audio layer and clip index"
        );
    }
}

/// The allowed-values list every `missing field `param`` (or `` `param` or
/// `values` ``) sentence ends with: every eligible param, in schema order.
const SET_PARAM_ALLOWED: &str = "\"gain\", \"gain_db\", \"pan\", \"width\", \"bass_mono_hz\", \
    \"tone\", \"space\", \"mute\", \"voice\", \"lfo_hz\", \"lfo_depth\", \"lfo_target\", \
    \"lfo_wave\", \"detune_cents\", \"drive\", \"attack_ms\", \"release_ms\", \"thickness\", \
    \"pwm\", \"cutoff_hz\", \"resonance\", \"pulse_width\", \"filter_mode\", \"osc_wave\", \"lfo2_hz\", \"lfo2_depth\", \"lfo2_wave\", \"lfo2_target\", \"noise\", \"strike\", \"damping\", \"decay_ms\", \"tune_semitones\", \"body\", \"sweep_semitones\", \"sweep_ms\", \"delay_send\", \"room_send\", \"chorus_send\", \"delay_ms\", \"delay_feedback\", \"delay_hz\", \"room_decay\", \"room_damping\", \"eq_db\", \"eq_hz\", \"eq_q\", \"comp_mix\", \"threshold_db\", \"ratio\", \"comp_attack_ms\", \"comp_release_ms\", \"makeup_db\", \"color\", \"pitch_semitones\", \"noise_lowpass_hz\", \"noise_highpass_hz\", \"mod_ratio\", \"am_depth\", \"ring_mix\", \"fm_index\", \"crush\", \"fold\", \"hard_clip\", \"ping_pong\", \"delay_sync_beats\", \"noise_resonance\", \"low_pass_hz\", \"high_pass_hz\", \"pass_resonance\", \"dry\", \"delay_level\", \"room_level\", \"lfo_sync_beats\", \"vowel_sound\", \"vowel_mix\"";

/// All seven ways a `set` is malformed that `tests/relative_set.rs` and
/// `tests/schema.rs` do not already cover, each read exactly as the 0.6.1
/// release did, whole string, taken from its code path
/// (`git show 7c3aced:...`): 1, 2 and 3 with `` `param` `` reading
/// `` `param` or `values` ``, since that field has a second way to be given
/// now; 4 through 7 unchanged. Three more show the fix holds past the
/// three named cases: case 1 as the first op of a batch, `by` alone (not
/// `param` or `values` either), and a valid `values` op, to show the
/// untagged branch is still chosen when it should be.
#[test]
fn malformed_set_reads_as_0_6_1_except_param_or_values_naming_both() {
    let temp = project();
    let dir = temp.path();
    let file = || fs::read(dir.join("p")).unwrap();
    let before = file();

    // 1: a single op, neither `param` nor `values`.
    assert_eq!(
        reject_both(dir, r#"{"op":"set","layer":"pad"}"#),
        format!(
            "invalid edit: op 0 (set): missing field `param` or `values`; allowed values: {SET_PARAM_ALLOWED} (at line 0, column 0)"
        )
    );
    assert_eq!(file(), before, "case 1 must leave the project untouched");
    // 2: the same, as the later op of a batch.
    assert_eq!(
        reject_both(
            dir,
            r#"[{"op":"set","layer":"pad","param":"tone","value":0.4},{"op":"set","layer":"pad"}]"#
        ),
        format!(
            "invalid edit: op 1 (set): missing field `param` or `values`; allowed values: {SET_PARAM_ALLOWED} (at line 1, column 81)"
        )
    );
    assert_eq!(file(), before, "case 2 must leave the project untouched");
    // 3: `value` alone does not count as `param`.
    assert_eq!(
        reject_both(dir, r#"{"op":"set","layer":"pad","value":0.4}"#),
        format!(
            "invalid edit: op 0 (set): missing field `param` or `values`; allowed values: {SET_PARAM_ALLOWED} (at line 0, column 0)"
        )
    );
    assert_eq!(file(), before, "case 3 must leave the project untouched");
    // 4: an unknown `param`.
    assert_eq!(
        reject_both(
            dir,
            r#"{"op":"set","layer":"pad","param":"bogus","value":1}"#
        ),
        "op 0 (set): param: unknown parameter: bogus; allowed: gain, gain_db, pan, width, \
         bass_mono_hz, tone, space, mute, voice, lfo_hz, lfo_depth, lfo_target, lfo_wave, \
         detune_cents, drive, attack_ms, release_ms, thickness, pwm, cutoff_hz, resonance, pulse_width, filter_mode, osc_wave, lfo2_hz, lfo2_depth, lfo2_wave, lfo2_target (poly, round, velvet) and \
         noise, strike, damping, decay_ms, tune_semitones, body, sweep_semitones, sweep_ms (thump, rim, tick), \
         or a send, insert or other name under set.lane in `phyzome params`"
    );
    assert_eq!(file(), before, "case 4 must leave the project untouched");
    // 5: a missing `layer`.
    assert_eq!(
        reject_both(dir, r#"{"op":"set","param":"tone","value":0.4}"#),
        "invalid edit: op 0 (set): missing field `layer`; required: op, layer, param \
         (at line 0, column 0)"
    );
    assert_eq!(file(), before, "case 5 must leave the project untouched");
    // 6: a wrong `value` type.
    assert_eq!(
        reject_both(
            dir,
            r#"{"op":"set","layer":"pad","param":"tone","value":"x"}"#
        ),
        "op 0 (set): value: tone expected number, got string \"x\""
    );
    assert_eq!(file(), before, "case 6 must leave the project untouched");
    // 7: an unknown field; `values` is not among the allowed fields here,
    // since beside `param` it is not allowed.
    assert_eq!(
        reject_both(
            dir,
            r#"{"op":"set","layer":"pad","param":"tone","value":0.4,"extra":1}"#
        ),
        "invalid edit: op 0 (set): unknown field `extra`; allowed fields: by, layer, op, \
         param, value (at line 0, column 0)"
    );
    assert_eq!(file(), before, "case 7 must leave the project untouched");

    // Case 1 as the first op of a batch: the position is the first op's
    // own, not the second op's.
    assert_eq!(
        reject_both(
            dir,
            r#"[{"op":"set","layer":"pad"},{"op":"set","layer":"pad","param":"tone","value":0.4}]"#
        ),
        format!(
            "invalid edit: op 0 (set): missing field `param` or `values`; allowed values: {SET_PARAM_ALLOWED} (at line 1, column 27)"
        )
    );
    assert_eq!(
        file(),
        before,
        "case 1 as the first op of a batch must leave the project untouched"
    );
    // Neither `param` nor `values`, with `by` alone: still both named.
    assert_eq!(
        reject_both(dir, r#"{"op":"set","layer":"pad","by":0.1}"#),
        format!(
            "invalid edit: op 0 (set): missing field `param` or `values`; allowed values: {SET_PARAM_ALLOWED} (at line 0, column 0)"
        )
    );
    assert_eq!(
        file(),
        before,
        "neither param nor values, with by alone, must leave the project untouched"
    );
    // A valid `values` op: the untagged branch is still chosen; `diff`
    // reports it without writing, `edit` writes it.
    let valid = r#"{"op":"set","layer":"pad","values":{"tone":0.4}}"#;
    assert_eq!(run(dir, &["diff", "p", valid], true)["changed"], true);
    assert_eq!(file(), before, "diff of a valid values op must not write");
    assert_eq!(run(dir, &["edit", "p", valid], true)["changed"], true);
    assert_ne!(file(), before, "edit of a valid values op must write");
}
