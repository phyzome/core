mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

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
    let score = json!({"title":"Notes","bpm":120,"beats":16,"seed":1,"layers":[
        {"id":"pad","voice":"poly"},
        {"id":"empty","voice":"poly"}
    ]});
    cli(tmp.path(), &["new", "p", &score.to_string()], true);
    tmp
}

fn reject_both(dir: &Path, input: &str) -> String {
    let before = fs::read(dir.join("p")).unwrap();
    let diff = cli(dir, &["diff", "p", input], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before, "diff {input}");
    assert_eq!(cli(dir, &["edit", "p", input], false), diff);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before, "edit {input}");
    diff["error"].as_str().unwrap().into()
}

fn notes(dir: &Path, layer: &str) -> Value {
    let score = cli(dir, &["inspect", "p"], true);
    score["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == layer)
        .unwrap()["notes"]
        .clone()
}

/// A `notes` op's rows, applied onto an empty and a non-empty layer, give
/// byte-identical files to the same notes appended one at a time by
/// `insert`, single-key rows, a chord row and a mix, in row (and chord-key)
/// order.
#[test]
fn notes_op_matches_the_same_notes_as_insert_byte_for_byte() {
    let tmp = project();
    let dir = tmp.path();
    for layer in ["pad", "empty"] {
        if layer == "pad" {
            cli(
                dir,
                &[
                    "edit",
                    "p",
                    &json!({"op":"insert","layer":"pad","note":{"beat":10,"len":1,"key":20,"vel":50}})
                        .to_string(),
                ],
                true,
            );
        }
        let before = fs::read(dir.join("p")).unwrap();
        let rows_op = json!({"op":"notes","layer":layer,"rows":[
            [0, 1, 60, 90],
            [1, 1, [64, 67, 71], 80],
            [2, 0.5, 72, 60],
        ]});
        cli(dir, &["edit", "p", &rows_op.to_string()], true);
        let after_rows = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{layer}: undo");

        let separate = json!([
            {"op":"insert","layer":layer,"note":{"beat":0,"len":1,"key":60,"vel":90}},
            {"op":"insert","layer":layer,"note":{"beat":1,"len":1,"key":64,"vel":80}},
            {"op":"insert","layer":layer,"note":{"beat":1,"len":1,"key":67,"vel":80}},
            {"op":"insert","layer":layer,"note":{"beat":1,"len":1,"key":71,"vel":80}},
            {"op":"insert","layer":layer,"note":{"beat":2,"len":0.5,"key":72,"vel":60}},
        ]);
        cli(dir, &["edit", "p", &separate.to_string()], true);
        let after_separate = fs::read(dir.join("p")).unwrap();
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{layer}: undo 2");

        assert_eq!(after_rows, after_separate, "{layer}");
    }
}

/// A chord's keys end up in the layer in the array's own order, each note
/// otherwise identical to what `insert` would store.
#[test]
fn chord_keys_are_appended_in_array_order() {
    let tmp = project();
    let dir = tmp.path();
    let op = json!({"op":"notes","layer":"pad","rows":[[3, 2, [71, 60, 67], 100]]});
    cli(dir, &["edit", "p", &op.to_string()], true);
    assert_eq!(
        notes(dir, "pad"),
        json!([
            {"beat":3.,"len":2.,"key":71,"vel":100},
            {"beat":3.,"len":2.,"key":60,"vel":100},
            {"beat":3.,"len":2.,"key":67,"vel":100},
        ])
    );
}

/// Rule 1: exactly 4 positional slots.
#[test]
fn rows_need_exactly_four_slots() {
    let tmp = project();
    let dir = tmp.path();
    for (rows, reason) in [
        (
            json!([[0, 1, 60]]),
            "rows[0]: expected exactly [beat, len, key, vel] (4 entries), got 3 entries",
        ),
        (
            json!([[0, 1, 60, 90, 1]]),
            "rows[0]: expected exactly [beat, len, key, vel] (4 entries), got 5 entries",
        ),
        (
            json!([{"beat":0,"len":1,"key":60,"vel":90}]),
            "rows[0]: expected exactly [beat, len, key, vel] (4 entries), got an object",
        ),
    ] {
        let op = json!({"op":"notes","layer":"pad","rows":rows});
        let error = reject_both(dir, &op.to_string());
        assert_eq!(error, format!("op 0 (notes): {reason}"));
    }
}

/// Rule 2: `key` is an integer 0..=127, or a nonempty array of distinct
/// integers 0..=127 for a chord; `vel` is an integer in insert's range;
/// every slot takes an integer literal only, like `insert`.
#[test]
fn key_and_vel_follow_inserts_own_rules() {
    let tmp = project();
    let dir = tmp.path();
    for (row, reason) in [
        (
            json!([0, 1, "x", 90]),
            "rows[0][2]: key must be an integer in 0..=127, got string \"x\"",
        ),
        (
            json!([0, 1, 128, 90]),
            "rows[0][2]: key must be an integer in 0..=127, got number 128",
        ),
        (
            json!([0, 1, 60.5, 90]),
            "rows[0][2]: key must be an integer in 0..=127, got number 60.5",
        ),
        (
            json!([0, 1, -1, 90]),
            "rows[0][2]: key must be an integer in 0..=127, got number -1",
        ),
        (
            json!([0, 1, [], 90]),
            "rows[0][2]: a chord needs at least one key",
        ),
        (
            json!([0, 1, [60, 60], 90]),
            "rows[0][2][1]: duplicate key 60 in the chord",
        ),
        (
            json!([0, 1, [60, 128], 90]),
            "rows[0][2][1]: key must be an integer in 0..=127, got number 128",
        ),
        (
            json!([0, 1, 60, 0]),
            "rows[0][3]: vel must be an integer in 1..=127, got number 0",
        ),
        (
            json!([0, 1, 60, 128]),
            "rows[0][3]: vel must be an integer in 1..=127, got number 128",
        ),
        (
            json!([0, 1, 60, "x"]),
            "rows[0][3]: vel must be an integer in 1..=127, got string \"x\"",
        ),
        (
            json!([0, 1, 60, 90.5]),
            "rows[0][3]: vel must be an integer in 1..=127, got number 90.5",
        ),
        (
            json!(["x", 1, 60, 90]),
            "rows[0][0]: beat must be a number, got string \"x\"",
        ),
        (
            json!([0, "x", 60, 90]),
            "rows[0][1]: len must be a number, got string \"x\"",
        ),
    ] {
        let op = json!({"op":"notes","layer":"pad","rows":[row]});
        let error = reject_both(dir, &op.to_string());
        assert_eq!(error, format!("op 0 (notes): {reason}"), "{op}");
    }
}

/// Rule 3: 1..=1024 rows.
#[test]
fn rows_count_is_bounded() {
    let tmp = project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[]}).to_string(),
    );
    assert_eq!(error, "op 0 (notes): rows: expected 1..=1024 rows, got 0");

    let row = |i: usize| json!([i as f64 * 0.01, 0.005, 60, 90]);
    let ok_rows: Vec<Value> = (0..1024).map(row).collect();
    cli(
        dir,
        &[
            "edit",
            "p",
            &json!({"op":"notes","layer":"pad","rows":ok_rows}).to_string(),
        ],
        true,
    );
    cli(dir, &["undo", "p"], true);

    let too_many: Vec<Value> = (0..1025).map(row).collect();
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":too_many}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): rows: expected 1..=1024 rows, got 1025"
    );
}

/// Rule 4: the project's 16384-note limit, checked after chords expand,
/// naming the layer it would overflow; and that it leaves the file
/// untouched.
#[test]
fn chord_expansion_is_checked_against_the_project_note_limit() {
    let tmp = project();
    let dir = tmp.path();
    let row = |i: usize, n: usize| {
        json!([
            i as f64 * 0.01,
            0.005,
            (0..n).map(|k| (k % 120) as i64).collect::<Vec<_>>(),
            90
        ])
    };
    let rows: Vec<Value> = (0..1024)
        .map(|i| row(i, if i == 1023 { 17 } else { 16 }))
        .collect();
    let before = fs::read(dir.join("p")).unwrap();
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":rows}).to_string(),
    );
    assert!(error.contains("maximum 16384 notes"), "{error}");
    assert!(error.contains("layers[0] (pad)"), "{error}");
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);

    let rows_ok: Vec<Value> = (0..1024).map(|i| row(i, 16)).collect();
    cli(
        dir,
        &[
            "edit",
            "p",
            &json!({"op":"notes","layer":"pad","rows":rows_ok}).to_string(),
        ],
        true,
    );
}

/// Rule 5: every note identical to what `insert` would store, naming the
/// model-layer error by row and chord key (offset past existing notes,
/// and through chord expansion); overlap names the new note and the other
/// side, existing or new.
#[test]
fn model_layer_errors_are_named_by_row_through_offsets_and_chords() {
    let tmp = project();
    let dir = tmp.path();
    cli(
        dir,
        &[
            "edit",
            "p",
            &json!({"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":50,"vel":90}})
                .to_string(),
        ],
        true,
    );
    // Beat past the score's end, offset by the one existing note.
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[1,1,52,90],[20,1,53,90]]}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): rows[1][0]: beat must be in 0..16 (from 0, before the end at beat 16), got 20"
    );
    // Through a chord expansion: beat is shared by every key in the chord,
    // so the problem names the row's own beat slot, not a particular key.
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[
            [1,1,52,90],
            [20,1,[54,56,58],90]
        ]})
        .to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): rows[1][0]: beat must be in 0..16 (from 0, before the end at beat 16), got 20"
    );
    // Overlap with an existing note: named `notes[N]`, the new one first.
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[0.5,1,50,90]]}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): overlapping notes on the same MIDI key: rows[0][2] and notes[0] both hold key 50 at the same tick"
    );
    // Overlap between two new rows: both named by row.
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[5,1,55,90],[5.5,1,55,90]]}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): overlapping notes on the same MIDI key: rows[0][2] and rows[1][2] both hold key 55 at the same tick"
    );
    // Overlap inside one chord's own keys does not apply (distinct keys);
    // overlap between a chord key and another row's key does, naming the
    // chord key's own place.
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[6,1,[58,59],90],[6.5,1,59,90]]}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): overlapping notes on the same MIDI key: rows[0][2][1] and rows[1][2] both hold key 59 at the same tick"
    );
}

/// Rule 5 continued: the whole op is validated once; an invalid row,
/// including the last, leaves the project untouched (and does not push the
/// rows before it).
#[test]
fn an_invalid_row_including_the_last_leaves_the_project_untouched() {
    let tmp = project();
    let dir = tmp.path();
    let before = fs::read(dir.join("p")).unwrap();
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[0,1,60,90],[1,1,61,90],[2,1,200,90]]})
            .to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): rows[2][2]: key must be an integer in 0..=127, got number 200"
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);
    assert_eq!(notes(dir, "pad"), json!([]));
}

/// Rule 6 and 7: `notes` on an unknown or locked layer behaves as `insert`,
/// with the usual `op N (notes): ` prefix (including inside a batch).
#[test]
fn unknown_and_locked_layers_behave_as_insert() {
    let tmp = project();
    let dir = tmp.path();
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"nope","rows":[[0,1,60,90]]}).to_string(),
    );
    assert_eq!(
        error,
        "op 0 (notes): layer: unknown layer: nope; the layers are pad, empty"
    );

    cli(
        dir,
        &[
            "edit",
            "p",
            &json!({"op":"lock","lock":{"id":"keep","kind":"notes","layer":"pad"}}).to_string(),
        ],
        true,
    );
    let error = reject_both(
        dir,
        &json!({"op":"notes","layer":"pad","rows":[[0,1,60,90]]}).to_string(),
    );
    assert!(error.contains("lock keep protects layer pad"), "{error}");

    // Inside a batch, after a valid op: the position is still named, and
    // nothing in the batch, including the first op, commits.
    let before = fs::read(dir.join("p")).unwrap();
    let batch = json!([
        {"op":"set","layer":"pad","param":"tone","value":0.4},
        {"op":"notes","layer":"nope","rows":[[0,1,60,90]]}
    ]);
    let error = reject_both(dir, &batch.to_string());
    assert_eq!(
        error,
        "op 1 (notes): layer: unknown layer: nope; the layers are pad, empty"
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);
}
