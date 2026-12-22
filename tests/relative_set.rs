mod common;

use serde_json::{Value, json};
use std::{fs, io::ErrorKind, path::Path};

const FILES: [&str; 4] = ["p", ".p.phyzome-undo", ".p.phyzome-redo", ".p.phyzome-feed"];

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    if !ok {
        assert!(out.stdout.is_empty(), "{args:?}: unexpected receipt");
    }
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let score = json!({"title":"Relative","bpm":120,"beats":4,"seed":1,"layers":[
        {"id":"pad","voice":"poly","gain":0.25,"tone":0.25},
        {"id":"silent","voice":"poly","gain":0}
    ]});
    cli(tmp.path(), &["new", "p", &score.to_string()], true);
    tmp
}

fn snapshot(dir: &Path) -> [Option<Vec<u8>>; FILES.len()] {
    FILES.map(|name| match fs::read(dir.join(name)) {
        Ok(bytes) => Some(bytes),
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => panic!("{name}: {err}"),
    })
}

fn reject_both(dir: &Path, input: &str) -> String {
    let before = snapshot(dir);
    let diff = cli(dir, &["diff", "p", input], false);
    assert!(diff.get("warnings").is_none(), "{diff}");
    assert_eq!(snapshot(dir), before, "diff {input}");
    assert_eq!(cli(dir, &["edit", "p", input], false), diff);
    assert_eq!(snapshot(dir), before, "edit {input}");
    diff["error"].as_str().unwrap().into()
}

#[test]
fn rejected_batch_uses_successful_predecessors_and_preserves_history() {
    let tmp = project();
    let dir = tmp.path();
    cli(dir, &["watch", "p"], true);
    let lane = r#"{"op":"lane","layer":"pad","lane":{"param":"tone","points":[{"beat":0,"value":0.125}]}}"#;
    cli(dir, &["edit", "p", lane], true);
    let pan = r#"{"op":"set","layer":"pad","param":"pan","value":0.5}"#;
    cli(dir, &["edit", "p", pan], true);
    cli(dir, &["undo", "p"], true); // Keep populated undo, redo and feed files.
    assert!(snapshot(dir).iter().all(Option::is_some));

    // Op 2 must see op 0 but not op 1; op 3 must see op 2.
    // Op 8 must see op 4's tone, not op 6's rejected locked write.
    let error = reject_both(
        dir,
        r#"[
            {"op":"set","layer":"pad","param":"gain","value":1},
            {"op":"set","layer":"pad","param":"gain_db","by":12},
            {"op":"set","layer":"pad","param":"gain_db","by":6},
            {"op":"set","layer":"pad","param":"gain_db","by":6},
            {"op":"set","layer":"pad","param":"tone","by":0.5},
            {"op":"lock","lock":{"id":"keep","kind":"layer","layer":"pad"}},
            {"op":"set","layer":"pad","param":"tone","by":-0.5},
            {"op":"unlock","id":"keep"},
            {"op":"set","layer":"pad","param":"tone","by":0.375},
            {"op":"set","layer":"pad","param":"tone","by":-0.5},
            {"op":"set","layer":"pad","param":"tone","by":null}
        ]"#,
    );
    let diagnostics: Vec<_> = error
        .lines()
        .map(|line| line.strip_prefix("invalid edit: ").unwrap_or(line))
        .filter(|line| line.starts_with("op "))
        .collect();
    let expected = [
        (1, "gain_db"),
        (3, "gain_db"),
        (6, "lock keep protects layer pad"),
        (8, "tone"),
        (10, "by"),
    ];
    assert_eq!(diagnostics.len(), expected.len(), "{error}");
    for (line, (index, reason)) in diagnostics.iter().zip(expected) {
        let prefix = format!("op {index}");
        assert!(
            (line.starts_with(&format!("{prefix} (set):"))
                || line.starts_with(&format!("{prefix}:")))
                && line.contains(reason),
            "{error}"
        );
    }
}

#[test]
fn set_requires_exactly_one_non_null_operand_with_a_supported_type() {
    let tmp = project();
    let dir = tmp.path();
    // Keep these as raw JSON so duplicate keys reach the CLI.
    for (param, operands, reason) in [
        ("tone", "", "value"),
        ("tone", r#","value":0.5,"by":0.25"#, "by"),
        ("tone", r#","value":null,"by":0.25"#, "value"),
        ("tone", r#","value":0.5,"by":null"#, "by"),
        ("tone", r#","value":null"#, "value"),
        ("tone", r#","by":null"#, "by"),
        (
            "tone",
            r#","value":0.25,"value":0.5"#,
            "duplicate field `value`",
        ),
        ("tone", r#","by":0.25,"by":0.5"#, "duplicate field `by`"),
        ("tone", r#","by":"0.25""#, "by"),
        ("tone", r#","by":true"#, "by"),
        ("tone", r#","by":[0.25]"#, "by"),
        ("gain_db", r#","by":"silence""#, "by"),
        ("gain", r#","by":0.25"#, "gain"),
        ("pan", r#","by":0.25"#, "pan"),
        ("mute", r#","by":1"#, "mute"),
    ] {
        let op = format!(r#"{{"op":"set","layer":"pad","param":"{param}"{operands}}}"#);
        for input in [op.clone(), format!("[{op}]")] {
            let error = reject_both(dir, &input);
            assert!(error.contains(reason), "{input}: {error}");
        }
    }
}

#[test]
fn preview_and_guarded_edit_use_static_values_and_warn_about_final_lanes() {
    let tmp = project();
    let dir = tmp.path();
    let before = snapshot(dir);
    let silent = r#"{"op":"set","layer":"silent","param":"gain_db","by":20}"#;
    assert_eq!(cli(dir, &["edit", "p", silent], true)["changed"], false);
    assert_eq!(snapshot(dir), before);

    let input = r#"[
        {"op":"set","layer":"pad","param":"gain","value":0.125},
        {"op":"set","layer":"pad","param":"gain_db","by":20},
        {"op":"set","layer":"pad","param":"tone","by":0.125},
        {"op":"set","layer":"pad","param":"tone","by":0.125},
        {"op":"lane","layer":"pad","lane":{"param":"gain","points":[{"beat":0,"value":0.5}]}},
        {"op":"lane","layer":"pad","lane":{"param":"tone","points":[{"beat":0,"value":0.125}]}}
    ]"#;
    let diff = cli(dir, &["diff", "p", input], true);
    assert_eq!(diff["changed"], true);
    assert_eq!(snapshot(dir), before);
    let changes = diff["changes"].as_array().unwrap();
    for (param, after) in [("gain", 1.25), ("tone", 0.5)] {
        assert!(
            changes.contains(&json!({
                "path":format!("/layers/0/{param}"),"before":0.25,"after":after
            })),
            "{diff}"
        );
    }
    let warnings = diff["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 2, "{diff}");
    for prefix in ["op 1 (pad): gain_db", "op 3 (pad): tone"] {
        assert!(
            warnings.iter().any(|w| {
                let text = w.as_str().unwrap();
                text.starts_with(prefix) && text.contains("lane")
            }),
            "{diff}"
        );
    }

    let revision = diff["revision"].as_str().unwrap();
    let args = ["edit", "p", input, "--if-match", revision];
    let applied = cli(dir, &args, true);
    assert_eq!(applied["changed"], true);
    assert_eq!(applied["warnings"], diff["warnings"]);
    let after = snapshot(dir);
    let score: Value = serde_json::from_slice(after[0].as_ref().unwrap()).unwrap();
    assert_eq!(score["layers"][0]["gain"], 1.25);
    assert_eq!(score["layers"][0]["tone"], 0.5);
    let stale = cli(dir, &args, false);
    assert!(
        stale["error"].as_str().unwrap().contains("stale revision"),
        "{stale}"
    );
    assert_eq!(snapshot(dir), after);
    let head = applied["revision"].as_str().unwrap();
    cli(dir, &["undo", "p", "--if-match", head], true);
    assert_eq!(snapshot(dir)[0], before[0]);
}

fn values_project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let score = json!({"title":"Values","bpm":120,"beats":4,"seed":1,"layers":[
        {"id":"pad","voice":"poly","gain":0.25,"tone":0.25},
        {"id":"velvet","voice":"velvet"},
        {"id":"hit","voice":"thump"}
    ]});
    cli(tmp.path(), &["new", "p", &score.to_string()], true);
    tmp
}

/// A value valid for `name` on whichever layer `values_project` gives it
/// (any voice for the layer group, `velvet` for synth, `thump` for drum).
fn sample(name: &str) -> Value {
    match name {
        "gain" => json!(0.5),
        "gain_db" => json!(-3),
        "pan" => json!(0.1),
        "width" => json!(0.5),
        "bass_mono_hz" => json!(80),
        "tone" => json!(0.4),
        "space" => json!(0.3),
        "mute" => json!(true),
        "lfo_hz" => json!(1),
        "lfo_depth" => json!(0.3),
        "lfo_target" => json!("pitch"),
        "lfo_wave" => json!("triangle"),
        "detune_cents" => json!(5),
        "drive" => json!(0.3),
        "attack_ms" => json!(40),
        "release_ms" => json!(300),
        "thickness" => json!(0.5),
        "pwm" => json!(0.5),
        "noise" => json!(0.3),
        "strike" => json!(0.3),
        "damping" => json!(0.3),
        "decay_ms" => json!(100),
        "tune_semitones" => json!(2),
        "body" => json!(0.3),
        "cutoff_hz" => json!(900),
        "resonance" => json!(0.4),
        "pulse_width" => json!(0.4),
        "filter_mode" => json!("band"),
        "osc_wave" => json!("saw"),
        "lfo2_hz" => json!(2),
        "lfo2_depth" => json!(0.3),
        "lfo2_wave" => json!("square"),
        "lfo2_target" => json!("pan"),
        "sweep_semitones" => json!(5),
        "sweep_ms" => json!(90),
        other => panic!("no sample value chosen for {other}"),
    }
}

/// The 35 params `set` accepts besides `voice`, each with the layer that
/// has it, read from the binary (not typed in).
fn eligible_params(dir: &Path) -> Vec<(String, &'static str)> {
    let catalog = cli(dir, &["params"], true);
    [("layer", "pad"), ("synth", "velvet"), ("drum", "hit")]
        .iter()
        .flat_map(|&(group, layer)| {
            catalog["set"][group]
                .as_array()
                .unwrap()
                .iter()
                .map(move |v| (v.as_str().unwrap().to_string(), layer))
        })
        .filter(|(name, _)| name != "voice")
        .collect()
}

#[test]
fn values_op_names_all_35_eligible_params_and_excludes_voice() {
    let tmp = values_project();
    let names = eligible_params(tmp.path());
    assert_eq!(names.len(), 35, "{names:?}");
    assert!(!names.iter().any(|(n, _)| n == "voice"), "{names:?}");
}

#[test]
fn values_op_matches_the_same_params_as_separate_set_ops_byte_for_byte() {
    let tmp = values_project();
    let dir = tmp.path();
    let names = eligible_params(dir);

    for (name, layer) in &names {
        let before = fs::read(dir.join("p")).unwrap();
        let value = sample(name);

        let values_op = json!({"op": "set", "layer": layer, "values": {name.as_str(): value}});
        cli(dir, &["edit", "p", &values_op.to_string()], true);
        let after_values = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{name}: undo");

        let single_op = json!({"op": "set", "layer": layer, "param": name, "value": sample(name)});
        cli(dir, &["edit", "p", &single_op.to_string()], true);
        let after_single = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{name}: undo");

        assert_eq!(after_values, after_single, "{name}");
    }

    // `by`, on the two params that have a relative form. `tone` starts at
    // 0.25 and stays within 0..=1, so a delta of 1 would overflow it.
    for (name, by) in [("gain_db", json!(1)), ("tone", json!(0.1))] {
        let before = fs::read(dir.join("p")).unwrap();
        let values_op = json!({"op": "set", "layer": "pad", "values": {name: {"by": by}}});
        cli(dir, &["edit", "p", &values_op.to_string()], true);
        let after_values = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);

        let single_op = json!({"op": "set", "layer": "pad", "param": name, "by": by});
        cli(dir, &["edit", "p", &single_op.to_string()], true);
        let after_single = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{name} by: undo");

        assert_eq!(after_values, after_single, "{name} by");
    }

    // Several entries together, across layer, synth and relative kinds (on
    // one poly-voiced layer, so both a layer-only and a synth-only param
    // apply at once), against the same changes as separate ops in a batch,
    // in the same order.
    let before = fs::read(dir.join("p")).unwrap();
    let combo_values = json!({"op": "set", "layer": "pad", "values": {
        "pan": 0.2, "tone": {"by": 0.1}, "gain": 0.4, "drive": 0.6
    }});
    cli(dir, &["edit", "p", &combo_values.to_string()], true);
    let after_combo = fs::read(dir.join("p")).unwrap();
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);

    let combo_separate = json!([
        {"op": "set", "layer": "pad", "param": "pan", "value": 0.2},
        {"op": "set", "layer": "pad", "param": "tone", "by": 0.1},
        {"op": "set", "layer": "pad", "param": "gain", "value": 0.4},
        {"op": "set", "layer": "pad", "param": "drive", "value": 0.6}
    ]);
    cli(dir, &["edit", "p", &combo_separate.to_string()], true);
    let after_separate = fs::read(dir.join("p")).unwrap();
    cli(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);

    assert_eq!(after_combo, after_separate);
}

/// A very long or control-character-and-quote-laden entry key: the message
/// clips it (bounded, like every other caller text) and the whole reply
/// stays valid, one-line JSON (the wire encoding escapes what `clip` itself
/// does not strip).
#[test]
fn values_op_clips_a_long_or_control_character_key_to_one_safe_line() {
    let tmp = project();
    let dir = tmp.path();
    for key in ["x".repeat(500), "a\"b\n\tc\u{7}d\\e".repeat(10)] {
        let input = json!({"op":"set","layer":"pad","values":{key.clone(): 1}}).to_string();
        let out = common::phyzome(dir)
            .args(["edit", "p", &input])
            .output()
            .unwrap();
        assert!(!out.status.success(), "{key}");
        assert!(out.stdout.is_empty(), "{key}");
        let text = String::from_utf8(out.stderr.clone()).unwrap();
        assert_eq!(
            text.trim_end_matches('\n').lines().count(),
            1,
            "not one line: {text:?}"
        );
        let reply: Value = serde_json::from_str(&text).unwrap();
        let error = reply["error"].as_str().unwrap();
        // The key appears twice (`values.KEY:` and the unknown-parameter
        // message naming it again), each time clipped: the message does not
        // grow with the key's own length.
        assert!(error.len() < 700, "{error}");
        assert!(error.starts_with("op 0 (set): values."), "{error}");
        assert!(
            !error.contains(&key),
            "a clipped key must not appear whole: {error}"
        );
    }
}

/// `"values": null` is a present field (`present_values`), not an absent
/// one, so it is refused as a malformed `values`, not as the single-param
/// form's own "missing field `param` or `values`".
#[test]
fn values_op_treats_an_explicit_null_as_present_and_malformed() {
    let tmp = project();
    let dir = tmp.path();
    let error = reject_both(dir, r#"{"op":"set","layer":"pad","values":null}"#);
    assert_eq!(error, "op 0 (set): values: expected an object, got null");

    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","param":"tone","value":0.3,"values":null}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): values: param, value and by may not appear beside values"
    );
}

#[test]
fn values_op_refuses_every_malformed_form_and_leaves_the_project_untouched() {
    let tmp = values_project();
    let dir = tmp.path();
    for (input, reason) in [
        (
            r#"{"op":"set","layer":"pad","values":{"voice":"round"}}"#,
            "values.voice:",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{}}"#,
            "values: expected at least one entry",
        ),
        (
            r#"{"op":"set","layer":"pad","values":[1]}"#,
            "values: expected an object",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"tone":null}}"#,
            "values.tone: value: tone expected number, got null",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"tone":0.1,"tone":0.2}}"#,
            "values.tone: duplicate key",
        ),
        (
            r#"{"op":"set","layer":"pad","param":"tone","values":{"gain":0.1}}"#,
            "values: param, value and by may not appear beside values",
        ),
        (
            r#"{"op":"set","layer":"pad","value":0.1,"values":{"gain":0.1}}"#,
            "values: param, value and by may not appear beside values",
        ),
        (
            r#"{"op":"set","layer":"pad","by":0.1,"values":{"gain":0.1}}"#,
            "values: param, value and by may not appear beside values",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"gain":0.5,"gain_db":1}}"#,
            "values.gain_db: gain and gain_db both set the layer's gain",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"gain_db":1,"gain":0.5}}"#,
            "values.gain_db: gain and gain_db both set the layer's gain",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"pan":{"by":0.1}}}"#,
            "values.pan: by: relative set only supports param gain_db or tone, got pan",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"tone":{"by":0.1,"surprise":1}}}"#,
            "values.tone: unknown field `surprise`",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"frobnicate":1}}"#,
            "values.frobnicate: unknown parameter: frobnicate",
        ),
        // Neither `param` nor `values`: a decode failure with the 0.6.1
        // framing (prefix and position), not a runtime refusal like the
        // rest of this loop; pinned whole in tests/batch_errors.rs.
        // An empty entry object: what is expected, not "allows only `by`".
        (
            r#"{"op":"set","layer":"pad","values":{"tone":{}}}"#,
            "values.tone: expected a value, or {\"by\": number}",
        ),
        // A wrong value type, and a non-numeric `by`, each naming the entry.
        (
            r#"{"op":"set","layer":"pad","values":{"tone":"nope"}}"#,
            "values.tone: value: tone expected number, got string \"nope\"",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"tone":{"by":"x"}}}"#,
            "values.tone: by: tone expected a number, got string \"x\"",
        ),
        // A relative change leaving the range, for both relative params.
        (
            r#"{"op":"set","layer":"pad","values":{"tone":{"by":0.9}}}"#,
            "values.tone: by: tone must stay in 0..=1",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"gain_db":{"by":999}}}"#,
            "values.gain_db: by: gain_db expected a number in",
        ),
        // An absolute value out of range, caught by the same validation a
        // separate `set` would hit, and named by its entry.
        (
            r#"{"op":"set","layer":"pad","values":{"pan":5}}"#,
            "layers[0] (pad): values.pan: pan must be in -1..=1, got 5",
        ),
        (
            r#"{"op":"set","layer":"pad","values":{"drive":5}}"#,
            "layers[0] (pad): values.drive: synth.drive must be in 0..=1, got 5",
        ),
        (
            r#"{"op":"set","layer":"hit","values":{"noise":5}}"#,
            "layers[2] (hit): values.noise: drum.noise must be in 0..=1, got 5",
        ),
        // A synth param on a drum layer, and a drum param on a synth layer.
        (
            r#"{"op":"set","layer":"hit","values":{"drive":0.5}}"#,
            "values.drive: drive expected a poly, round or velvet voice; this layer's voice is thump",
        ),
        (
            r#"{"op":"set","layer":"velvet","values":{"noise":0.5}}"#,
            "values.noise: noise expected a thump, rim or tick voice; this layer's voice is velvet",
        ),
        // A duplicated `by` inside one entry, same shape as the plain
        // route's own duplicate-field refusal, naming the entry.
        (
            r#"{"op":"set","layer":"pad","values":{"tone":{"by":0.1,"by":0.2}}}"#,
            "values.tone: duplicate field `by`",
        ),
    ] {
        let error = reject_both(dir, input);
        assert!(error.contains(reason), "{input}: {error}");
        assert!(
            error.starts_with(&format!("op 0 (set): {reason}")),
            "{input}: {error}"
        );
    }

    // A later `values` op failing in a batch leaves the earlier op's
    // effect unused too.
    let batch = r#"[
        {"op":"set","layer":"pad","param":"pan","value":0.9},
        {"op":"set","layer":"pad","values":{"tone":null}}
    ]"#;
    let error = reject_both(dir, batch);
    assert!(
        error.contains("values.tone: value: tone expected number, got null"),
        "{error}"
    );
}

#[test]
fn a_malformed_values_op_is_explained_like_a_malformed_single_set() {
    let tmp = values_project();
    let dir = tmp.path();
    let input = r#"{"op":"set","layer":"pad","values":{"tone":0.5},"surprise":true}"#;
    let error = reject_both(dir, input);
    assert!(error.starts_with("invalid edit: "), "{error}");
    assert!(error.contains("unknown field `surprise`"), "{error}");
}

/// The exact `values` text for an unknown entry name, pinned so it cannot
/// drift back toward the plain form's wording: no `param:` prefix (that
/// field does not exist here) and no `voice` in the allowed list (the
/// entry above already refuses `voice` on its own, so offering it here
/// would be a trap).
#[test]
fn values_op_unknown_parameter_excludes_param_prefix_and_voice() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","values":{"frobnicate":1}}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): values.frobnicate: unknown parameter: frobnicate; allowed: gain, gain_db, \
         pan, width, bass_mono_hz, tone, space, mute, lfo_hz, lfo_depth, lfo_target, lfo_wave, \
         detune_cents, drive, attack_ms, release_ms, thickness, pwm, cutoff_hz, resonance, pulse_width, filter_mode, osc_wave, lfo2_hz, lfo2_depth, lfo2_wave, lfo2_target (poly, round, velvet) and \
         noise, strike, damping, decay_ms, tune_semitones, body, sweep_semitones, sweep_ms (thump, rim, tick), \
         or a send, insert or other name under set.lane in `phyzome params`"
    );
    assert!(!error.contains("param:"), "{error}");
    assert!(!error.contains("voice"), "{error}");

    // The entry that *is* about `voice` stays its own refusal, unchanged
    // by the fix above.
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","values":{"voice":"round"}}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): values.voice: voice resets the patch; use a standalone set op"
    );
}

/// The plain `param` route's unknown-parameter text, pinned character for
/// character: it keeps `param:` and `voice`, because `param` is the field
/// it names and `voice` is a parameter it actually accepts, unlike
/// `values` above.
#[test]
fn plain_set_unknown_parameter_message_is_pinned() {
    let tmp = project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","param":"frobnicate","value":1}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): param: unknown parameter: frobnicate; allowed: gain, gain_db, pan, width, \
         bass_mono_hz, tone, space, mute, voice, lfo_hz, lfo_depth, lfo_target, lfo_wave, \
         detune_cents, drive, attack_ms, release_ms, thickness, pwm, cutoff_hz, resonance, pulse_width, filter_mode, osc_wave, lfo2_hz, lfo2_depth, lfo2_wave, lfo2_target (poly, round, velvet) and \
         noise, strike, damping, decay_ms, tune_semitones, body, sweep_semitones, sweep_ms (thump, rim, tick), \
         or a send, insert or other name under set.lane in `phyzome params`"
    );
}

/// A range failure inside `values` names both its layer and its entry,
/// the same two facts the plain route and the rest of `values` each name
/// on their own, instead of only the entry.
#[test]
fn values_op_range_failure_names_its_layer_and_entry() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(dir, r#"{"op":"set","layer":"pad","values":{"pan":5}}"#);
    assert_eq!(
        error,
        "op 0 (set): layers[0] (pad): values.pan: pan must be in -1..=1, got 5"
    );
    let error = reject_both(dir, r#"{"op":"set","layer":"hit","values":{"noise":5}}"#);
    assert_eq!(
        error,
        "op 0 (set): layers[2] (hit): values.noise: drum.noise must be in 0..=1, got 5"
    );
}

/// An empty entry name must still be visible in the refusal, unlike the
/// bare interpolation that used to leave nothing between `values.` and
/// the following `:`, or between `unknown parameter: ` and `;`.
#[test]
fn values_op_empty_entry_name_is_visible() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(dir, r#"{"op":"set","layer":"pad","values":{"":1}}"#);
    assert_eq!(
        error,
        "op 0 (set): values.\"\": unknown parameter: \"\"; allowed: gain, gain_db, pan, width, \
         bass_mono_hz, tone, space, mute, lfo_hz, lfo_depth, lfo_target, lfo_wave, detune_cents, \
         drive, attack_ms, release_ms, thickness, pwm, cutoff_hz, resonance, pulse_width, filter_mode, osc_wave, lfo2_hz, lfo2_depth, lfo2_wave, lfo2_target (poly, round, velvet) and noise, strike, \
         damping, decay_ms, tune_semitones, body, sweep_semitones, sweep_ms (thump, rim, tick), \
         or a send, insert or other name under set.lane in `phyzome params`"
    );

    // Two empty entries is a duplicate key, also named visibly.
    let error = reject_both(dir, r#"{"op":"set","layer":"pad","values":{"":1,"":2}}"#);
    assert_eq!(error, "op 0 (set): values.\"\": duplicate key");
}

/// `by` repeated inside one entry must be refused, naming the entry, the
/// same way a repeated `by` on the plain route is: `serde_json`'s own map
/// silently keeps the last of a repeated key, so the entry's value needs
/// the same key-preserving reading the outer `values` object already gets,
/// or the duplicate is gone before it can be checked.
#[test]
fn values_op_refuses_a_duplicated_by_inside_an_entry() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","values":{"tone":{"by":0.1,"by":0.2}}}"#,
    );
    assert_eq!(error, "op 0 (set): values.tone: duplicate field `by`");
}

/// A duplicated key inside an entry that is not `by` is still caught by
/// the existing unknown-field refusal, naming the first occurrence, same
/// as before the entry's value gained key-preserving reading.
#[test]
fn values_op_duplicated_unknown_field_inside_an_entry_still_names_it() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","values":{"tone":{"nope":1,"nope":2}}}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): values.tone: unknown field `nope`; an entry object allows only `by`"
    );
}

/// An out-of-range entry is still named exactly as before, even after
/// earlier entries in the same op have already changed the layer: the
/// per-entry check that runs between entries covers only the layer's own
/// controls now, not its notes, but every control refusal names the same
/// entry with the same sentence it always did.
#[test]
fn values_op_out_of_range_entry_is_still_named_after_earlier_entries() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"pad","values":{"gain":0.5,"pan":0.1,"tone":5}}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): layers[0] (pad): values.tone: tone must be in 0..=1, got 5"
    );
}

/// The `values` route's wrong-voice refusal carries no inner `param:`:
/// that field belongs to the plain form and does not exist inside
/// `values`, the same reasoning the unknown-parameter refusal already
/// applies to drop it.
#[test]
fn values_op_wrong_voice_message_has_no_inner_param_prefix() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(dir, r#"{"op":"set","layer":"hit","values":{"drive":0.5}}"#);
    assert_eq!(
        error,
        "op 0 (set): values.drive: drive expected a poly, round or velvet voice; this layer's voice is thump"
    );
}

/// The plain `param` route's wrong-voice text, pinned character for
/// character: `param:` names the field this form actually has, so it
/// stays, unlike the `values` route above.
#[test]
fn plain_set_wrong_voice_message_is_pinned() {
    let tmp = values_project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        r#"{"op":"set","layer":"hit","param":"drive","value":0.5}"#,
    );
    assert_eq!(
        error,
        "op 0 (set): param: drive expected a poly, round or velvet voice; this layer's voice is thump"
    );
}
