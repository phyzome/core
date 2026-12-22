//! Until now `set` with `values` and the `notes` op were built and tested on
//! their own, apart from `schema edit OP`, `diff FILE JSON --revision`, and
//! reading JSON from `-` or `@PATH`. This file tests them working together.
mod common;

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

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

fn project(layers: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let layers: Vec<Value> = layers
        .iter()
        .map(|&(id, voice)| json!({"id": id, "voice": voice}))
        .collect();
    let score = json!({"title":"Together","bpm":120,"beats":16,"seed":1,"layers":layers});
    cli(tmp.path(), &["new", "p", &score.to_string()], true);
    tmp
}

fn revision(dir: &Path) -> String {
    cli(dir, &["inspect", "p", "--revision"], true)["revision"]
        .as_str()
        .unwrap()
        .to_string()
}

// ------------------------------------------------------- whole-directory snapshots

/// `PHYZOME_CACHE_DIR`'s own name (`common::phyzome` points it inside the
/// project directory) and the `@file` route's own input carrier
/// (`run_route`'s `Route::File` arm writes it itself): neither is an
/// output of any command under test, so both are left out of every
/// directory comparison below.
const CACHE_DIR: &str = ".phyzome-cache";
const INPUT_CARRIER: &str = "in.json";

/// Every file under `dir`, recursively, by its path relative to `dir`,
/// with its exact bytes, so a file written under any name — not only the
/// ones a test happens to expect — is noticed.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(base).unwrap();
            if rel == Path::new(CACHE_DIR) || rel == Path::new(INPUT_CARRIER) {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(rel.to_path_buf(), fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

// ------------------------------------------------------- schema edit OP

/// The worked `new` example from the schema's own `inputs`: the project
/// the worked `edit` batch (also in `inputs`) is valid against, op by op,
/// in order.
fn new_example_project(dir: &Path, all: &Value) {
    let new_json = all["inputs"]["new"]["schema"]["examples"][0].to_string();
    cli(dir, &["new", "p", &new_json], true);
}

/// Every example of `schema edit OP` applies, as an `edit`, to a fresh copy
/// of the worked `new` example carried only as far as that example's own
/// position in the worked `edit` batch — the "suitable project" the
/// example is documented against, not an arbitrary one. Found by exact
/// value, as `schema edit OP` itself builds its `examples` from the
/// batch's own occurrences.
fn assert_examples_apply(all: &Value, op: &str) {
    let batch = all["inputs"]["edit"]["schema"]["examples"][0]
        .as_array()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let reply = cli(dir, &["schema", "edit", op], true);
    assert_eq!(reply["op"], op);
    let examples = reply["schema"]["examples"]
        .as_array()
        .unwrap_or_else(|| panic!("schema edit {op}: no examples"));
    assert!(!examples.is_empty(), "schema edit {op}: no examples");
    for ex in examples {
        let position = batch
            .iter()
            .position(|o| o == ex)
            .unwrap_or_else(|| panic!("schema edit {op}: example {ex} is not in the batch"));
        let prefix = json!(batch[..=position]).to_string();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        new_example_project(dir, all);
        let out = common::phyzome(dir)
            .args(["edit", "p", &prefix])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "schema edit {op}: example {ex} refused at its own position in the batch: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// `schema edit notes`: the reply's `op` is `notes`, its schema declares
/// `rows` as a list of four-slot positional rows closed with exactly two
/// key-slot branches (a single key, or a chord), it has an example with a
/// chord row, every example applies, and the reply is much smaller than
/// the whole `schema edit`.
#[test]
fn schema_edit_notes_declares_positional_rows_with_a_chord_example() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let full = cli(dir, &["schema", "edit", "full"], true);
    let notes = cli(dir, &["schema", "edit", "notes"], true);
    assert_eq!(notes["op"], "notes");

    let doc = &notes["schema"];
    let branch = &doc["$defs"]["edit_op"]["oneOf"][0];
    let rows_items = &branch["properties"]["rows"]["items"];
    let target = rows_items["$ref"]
        .as_str()
        .unwrap()
        .trim_start_matches("#/$defs/");
    let row = &doc["$defs"][target];
    let prefix = row["prefixItems"].as_array().unwrap();
    assert_eq!(prefix.len(), 4, "{row}: not exactly four positional slots");
    assert_eq!(row["items"], json!(false), "{row}: more than four allowed");

    let key_slot = &prefix[2];
    let key_branches = key_slot["oneOf"].as_array().unwrap();
    assert_eq!(
        key_branches.len(),
        2,
        "{key_slot}: not exactly two key-slot branches"
    );
    assert!(
        key_branches.iter().any(|b| b["type"] == "integer"),
        "{key_slot}: no single-key branch"
    );
    assert!(
        key_branches
            .iter()
            .any(|b| b["type"] == "array" && b["uniqueItems"] == true),
        "{key_slot}: no chord branch with uniqueItems"
    );

    let examples = doc["examples"].as_array().unwrap();
    assert!(!examples.is_empty(), "{doc}: no examples");
    assert!(
        examples.iter().any(|ex| ex["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row[2].is_array())),
        "{examples:?}: no example has a chord row"
    );

    let all = cli(dir, &["schema"], true);
    assert_examples_apply(&all, "notes");

    let notes_len = serde_json::to_string(&notes).unwrap().len();
    let full_len = serde_json::to_string(&full).unwrap().len();
    assert!(
        notes_len < full_len / 4,
        "schema edit notes ({notes_len} bytes) is not much smaller than schema edit ({full_len} bytes)"
    );
}

/// `schema edit set`: its schema's `values` branch has exactly the 35
/// eligible parameters (counted from `params`, not written in here) and
/// excludes `voice`; one of its examples uses `values`; every example
/// applies.
#[test]
fn schema_edit_set_declares_the_values_branch_with_every_eligible_param() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let full = cli(dir, &["schema", "edit", "full"], true);
    let set = cli(dir, &["schema", "edit", "set"], true);
    assert_eq!(set["op"], "set");

    let params = cli(dir, &["params"], true);
    let eligible: Vec<String> = ["layer", "synth", "drum"]
        .iter()
        .flat_map(|group| {
            params["set"][group]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
        })
        .filter(|name| name != "voice")
        .collect();
    assert_eq!(eligible.len(), 35, "{eligible:?}");
    let lanes = params["set"]["lane"].as_array().unwrap();
    let mut eligible = eligible;
    eligible.extend(lanes.iter().map(|v| v.as_str().unwrap().to_string()));

    let doc = &set["schema"];
    let branches = doc["$defs"]["edit_op"]["oneOf"][0]["oneOf"]
        .as_array()
        .unwrap();
    let values_branch = branches
        .iter()
        .find(|b| b["properties"].get("values").is_some())
        .unwrap_or_else(|| panic!("{branches:?}: no values branch"));
    let values_props = values_branch["properties"]["values"]["properties"]
        .as_object()
        .unwrap();
    let got: std::collections::BTreeSet<&str> = values_props.keys().map(String::as_str).collect();
    let wanted: std::collections::BTreeSet<&str> = eligible.iter().map(String::as_str).collect();
    assert_eq!(got, wanted, "the values branch's own keys");
    assert!(
        !got.contains("voice"),
        "{got:?}: voice must not be eligible"
    );

    let examples = doc["examples"].as_array().unwrap();
    assert!(
        examples.iter().any(|ex| ex.get("values").is_some()),
        "{examples:?}: no example uses values"
    );

    let all = cli(dir, &["schema"], true);
    assert_examples_apply(&all, "set");

    let set_len = serde_json::to_string(&set).unwrap().len();
    let full_len = serde_json::to_string(&full).unwrap().len();
    assert!(set_len < full_len, "{set_len} >= {full_len}");
}

// ------------------------------------------------------- `-` and `@PATH`

enum Route {
    Argument,
    Stdin,
    File,
}

/// Writes `json` to the spawned child's stdin from a separate thread, so a
/// payload bigger than the pipe buffer cannot deadlock against this
/// thread collecting stdout and stderr — copied faithfully from
/// `tests/pipe.rs`'s own `spawn_with_stdin`, which explains why.
fn run_route(dir: &Path, prefix: &[&str], json: &str, suffix: &[&str], route: Route) -> Output {
    let mut args: Vec<String> = prefix.iter().map(|s| s.to_string()).collect();
    let mut cmd = common::phyzome(dir);
    match route {
        Route::Argument => {
            args.push(json.to_string());
            args.extend(suffix.iter().map(|s| s.to_string()));
            cmd.args(&args).output().unwrap()
        }
        Route::Stdin => {
            args.push("-".to_string());
            args.extend(suffix.iter().map(|s| s.to_string()));
            let mut child = cmd
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let data = json.as_bytes().to_vec();
            let writer = std::thread::spawn(move || {
                let _ = stdin.write_all(&data);
            });
            let out = child.wait_with_output().unwrap();
            writer.join().unwrap();
            out
        }
        Route::File => {
            fs::write(dir.join(INPUT_CARRIER), json).unwrap();
            args.push(format!("@{INPUT_CARRIER}"));
            args.extend(suffix.iter().map(|s| s.to_string()));
            cmd.args(&args).output().unwrap()
        }
    }
}

/// From three identical fresh projects, the same `edit` op applied as an
/// argument, through `-` and through `@PATH` gives the same exit status,
/// the same reply (an edit reply carries no wall-clock field to exempt),
/// and a byte-identical project directory (every file under it, not a
/// named few).
fn assert_routes_agree(op: &str) {
    let mut replies = vec![];
    let mut snapshots = vec![];
    let mut statuses = vec![];
    for route in [Route::Argument, Route::Stdin, Route::File] {
        let tmp = project(&[("pad", "poly")]);
        let dir = tmp.path();
        let out = run_route(dir, &["edit", "p"], op, &[], route);
        statuses.push(out.status.code());
        assert!(out.stderr.is_empty(), "{op}: {:?}", out.stderr);
        replies.push(serde_json::from_slice::<Value>(&out.stdout).unwrap());
        snapshots.push(snapshot(dir));
    }
    assert_eq!(statuses[0], statuses[1], "{op}: stdin status");
    assert_eq!(statuses[0], statuses[2], "{op}: file status");
    assert_eq!(replies[0], replies[1], "{op}: stdin reply");
    assert_eq!(replies[0], replies[2], "{op}: file reply");
    assert_eq!(snapshots[0], snapshots[1], "{op}: stdin files");
    assert_eq!(snapshots[0], snapshots[2], "{op}: file files");
}

#[test]
fn a_values_op_through_argument_stdin_and_file_gives_the_same_result() {
    assert_routes_agree(r#"{"op":"set","layer":"pad","values":{"pan":0.3,"gain":0.6}}"#);
}

/// The chord is written out of order (`[67,60,64]`, not ascending), so a
/// source that sorted a chord's keys before storing them could not pass
/// this unnoticed: the routes must still agree (a sort would at least be
/// consistent across routes), and the stored keys must come back in the
/// written order, not sorted.
#[test]
fn a_notes_op_with_a_chord_through_argument_stdin_and_file_gives_the_same_result() {
    let op = r#"{"op":"notes","layer":"pad","rows":[[0,1,[67,60,64],80],[1,1,62,70]]}"#;
    assert_routes_agree(op);

    let tmp = project(&[("pad", "poly")]);
    let dir = tmp.path();
    cli(dir, &["edit", "p", op], true);
    let notes = cli(dir, &["inspect", "p"], true)["layers"][0]["notes"].clone();
    let keys: Vec<i64> = notes
        .as_array()
        .unwrap()
        .iter()
        .take(3)
        .map(|n| n["key"].as_i64().unwrap())
        .collect();
    assert_eq!(keys, vec![67, 60, 64], "{notes}: chord keys were reordered");
}

/// Each listed op is refused through the argument, `-` and `@PATH` forms,
/// each in its own fresh project (so a cache warmed by an earlier route
/// cannot mask a cold-only difference, the way the three-route success
/// tests above already run), with the exact error text given, and leaves
/// that project's whole directory exactly as it was.
fn assert_refused_identically_across_routes(op: &str, expect: &str) {
    let mut texts = vec![];
    for route in [Route::Argument, Route::Stdin, Route::File] {
        let tmp = project(&[("pad", "poly")]);
        let dir = tmp.path();
        let before = snapshot(dir);
        let out = run_route(dir, &["edit", "p"], op, &[], route);
        assert_eq!(out.status.code(), Some(1), "{op}");
        assert!(out.stdout.is_empty(), "{op}: unexpected receipt");
        let err: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(err["error"], expect, "{op}");
        texts.push(err["error"].as_str().unwrap().to_string());
        assert_eq!(snapshot(dir), before, "{op}: route wrote something");
    }
    assert_eq!(texts[0], texts[1], "{op}: stdin text differs from argument");
    assert_eq!(texts[0], texts[2], "{op}: file text differs from argument");
}

#[test]
fn a_refused_values_and_notes_op_gives_the_same_error_through_every_route() {
    assert_refused_identically_across_routes(
        r#"{"op":"set","layer":"pad","values":{"pan":5}}"#,
        "op 0 (set): layers[0] (pad): values.pan: pan must be in -1..=1, got 5",
    );
    assert_refused_identically_across_routes(
        r#"{"op":"notes","layer":"pad","rows":[[0,1,60,80,1]]}"#,
        "op 0 (notes): rows[0]: expected exactly [beat, len, key, vel] (4 entries), got 5 entries",
    );
}

// ------------------------------------------------------- the 1024-row cap

/// A `notes` op with exactly 1024 rows (the most allowed), each row
/// distinct and non-overlapping (reusing one key, spaced far enough
/// apart, as `tests/notes_rows.rs`'s own cap test does), gives an
/// identical reply and a byte-identical project directory through the
/// argument, `-` and `@PATH` forms. 1025 rows, one entry over the cap, is
/// refused with the same text through all three, nothing written. Neither
/// request is anywhere near the unrelated 128 KiB input-size limit
/// (checked below, so this exercises the row-count check alone).
#[test]
fn a_notes_op_at_and_over_the_1024_row_cap_is_identical_through_every_route() {
    let row = |i: usize| json!([i as f64 * 0.01, 0.005, 60, 90]);

    let at_cap: Vec<Value> = (0..1024).map(row).collect();
    let op = json!({"op": "notes", "layer": "pad", "rows": at_cap}).to_string();
    assert!(
        op.len() < 128 * 1024,
        "{} bytes: already past the unrelated 128 KiB input limit",
        op.len()
    );
    assert_routes_agree(&op);

    let over_cap: Vec<Value> = (0..1025).map(row).collect();
    let over = json!({"op": "notes", "layer": "pad", "rows": over_cap}).to_string();
    assert!(
        over.len() < 128 * 1024,
        "{} bytes: already past the unrelated 128 KiB input limit",
        over.len()
    );
    assert_refused_identically_across_routes(
        &over,
        "op 0 (notes): rows: expected 1..=1024 rows, got 1025",
    );
}

// ------------------------------------------------------- diff --revision

/// `diff FILE JSON --revision` on a batch using both `values` and `notes`
/// prints exactly the revision the full `diff` reply names, and the same
/// line through `-` and `@PATH`; none of the three writes anything
/// anywhere under the project directory. A stale revision (the project's
/// own, from before an unrelated intervening edit) is refused for this
/// same mixed batch and leaves the project untouched; the revision the
/// project now actually has then applies it, leaving the project with
/// the notes (chord included, in the order written — not sorted) and the
/// values.
#[test]
fn diff_revision_on_a_mixed_batch_guards_an_edit_that_applies_both() {
    let tmp = project(&[("pad", "poly")]);
    let dir = tmp.path();
    let before_tone = cli(dir, &["inspect", "p"], true)["layers"][0]["tone"]
        .as_f64()
        .unwrap();
    let stale = revision(dir);
    let batch = json!([
        {"op":"set","layer":"pad","values":{"pan":0.2,"tone":{"by":0.1}}},
        {"op":"notes","layer":"pad","rows":[[0,1,60,80],[1,1,[67,60,64],75]]}
    ])
    .to_string();

    let before = snapshot(dir);
    let full = cli(dir, &["diff", "p", &batch], true);
    let expected = full["revision"].as_str().unwrap().to_string();
    assert_eq!(snapshot(dir), before, "diff wrote");

    let out = common::phyzome(dir)
        .args(["diff", "p", &batch, "--revision"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, format!("{expected}\n").into_bytes());
    assert_eq!(snapshot(dir), before, "diff --revision wrote");

    let via_stdin = run_route(dir, &["diff", "p"], &batch, &["--revision"], Route::Stdin);
    assert!(via_stdin.status.success());
    assert_eq!(via_stdin.stdout, format!("{expected}\n").into_bytes());
    assert_eq!(snapshot(dir), before, "diff - --revision wrote");

    let via_file = run_route(dir, &["diff", "p"], &batch, &["--revision"], Route::File);
    assert!(via_file.status.success());
    assert_eq!(via_file.stdout, format!("{expected}\n").into_bytes());
    assert_eq!(snapshot(dir), before, "diff @file --revision wrote");

    // A stale revision, for this same mixed batch, is refused and leaves
    // the project untouched.
    cli(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"pad","param":"width","value":0.5}"#,
        ],
        true,
    );
    let before_stale = snapshot(dir);
    let refused = cli(dir, &["edit", "p", &batch, "--if-match", &stale], false);
    assert_eq!(
        refused["error"],
        "stale revision: inspect the project before retrying"
    );
    assert_eq!(
        snapshot(dir),
        before_stale,
        "a refused guard must write nothing"
    );

    let fresh = revision(dir);
    let applied = cli(dir, &["edit", "p", &batch, "--if-match", &fresh], true);
    assert_eq!(applied["changed"], true);
    let project: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let layer = project["layers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == "pad")
        .unwrap();
    assert_eq!(layer["pan"], json!(0.2));
    assert!(
        (layer["tone"].as_f64().unwrap() - (before_tone + 0.1)).abs() < 1e-9,
        "{layer}"
    );
    assert_eq!(
        layer["notes"],
        json!([
            {"beat": 0., "len": 1., "key": 60, "vel": 80},
            {"beat": 1., "len": 1., "key": 67, "vel": 75},
            {"beat": 1., "len": 1., "key": 60, "vel": 75},
            {"beat": 1., "len": 1., "key": 64, "vel": 75},
        ]),
        "{layer}"
    );
}

// ------------------------------------------------------- `-` with `--if-match`

/// `edit FILE - --if-match HASH` for a `values` op: applies with the
/// revision the project currently has, exactly as the argument form does
/// (the same reply, the same project directory), and is refused with a
/// stale one exactly as the argument form is (the same error, the
/// project untouched). The guarded mechanism itself is already proven
/// generically for an ordinary edit (`tests/pipe.rs`,
/// `tests/revision.rs:172-211`); this is the same guard, through `-`,
/// for the new `values` form specifically.
#[test]
fn a_values_op_through_stdin_with_if_match_matches_the_argument_form() {
    let op = r#"{"op":"set","layer":"pad","values":{"pan":0.15,"gain":0.5}}"#;

    let arg_tmp = project(&[("pad", "poly")]);
    let arg_dir = arg_tmp.path();
    let arg_hash = revision(arg_dir);
    let arg_out = run_route(
        arg_dir,
        &["edit", "p"],
        op,
        &["--if-match", &arg_hash],
        Route::Argument,
    );
    assert!(
        arg_out.status.success(),
        "{}",
        String::from_utf8_lossy(&arg_out.stderr)
    );

    let stdin_tmp = project(&[("pad", "poly")]);
    let stdin_dir = stdin_tmp.path();
    let stdin_hash = revision(stdin_dir);
    let stdin_out = run_route(
        stdin_dir,
        &["edit", "p"],
        op,
        &["--if-match", &stdin_hash],
        Route::Stdin,
    );
    assert!(
        stdin_out.status.success(),
        "{}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&arg_out.stdout).unwrap(),
        serde_json::from_slice::<Value>(&stdin_out.stdout).unwrap(),
        "reply differs between argument and -"
    );
    assert_eq!(
        snapshot(arg_dir),
        snapshot(stdin_dir),
        "files differ between argument and -"
    );

    // A stale hash: the project's own revision from before an unrelated
    // intervening edit, on each route's own fresh project.
    let other_edit = r#"{"op":"set","layer":"pad","param":"width","value":0.5}"#;

    let arg_tmp2 = project(&[("pad", "poly")]);
    let arg_dir2 = arg_tmp2.path();
    let stale_arg = revision(arg_dir2);
    cli(arg_dir2, &["edit", "p", other_edit], true);
    let before_arg = snapshot(arg_dir2);
    let arg_stale = run_route(
        arg_dir2,
        &["edit", "p"],
        op,
        &["--if-match", &stale_arg],
        Route::Argument,
    );
    assert_eq!(arg_stale.status.code(), Some(1));
    let arg_err: Value = serde_json::from_slice(&arg_stale.stderr).unwrap();
    assert_eq!(
        arg_err["error"],
        "stale revision: inspect the project before retrying"
    );
    assert_eq!(snapshot(arg_dir2), before_arg);

    let stdin_tmp2 = project(&[("pad", "poly")]);
    let stdin_dir2 = stdin_tmp2.path();
    let stale_stdin = revision(stdin_dir2);
    cli(stdin_dir2, &["edit", "p", other_edit], true);
    let before_stdin = snapshot(stdin_dir2);
    let stdin_stale = run_route(
        stdin_dir2,
        &["edit", "p"],
        op,
        &["--if-match", &stale_stdin],
        Route::Stdin,
    );
    assert_eq!(stdin_stale.status.code(), Some(1));
    let stdin_err: Value = serde_json::from_slice(&stdin_stale.stderr).unwrap();
    assert_eq!(
        stdin_err["error"], arg_err["error"],
        "- gives a different stale-revision message than the argument form"
    );
    assert_eq!(snapshot(stdin_dir2), before_stdin);
}

// ------------------------------------------------------- old and new ops together

/// A batch mixing a single-param `set`, `insert`, a `values` `set`, `notes`
/// (two rows, the second a chord written out of order — `[67,60,64]`, not
/// ascending — whose notes a later `modify` and `remove` then address by
/// index) is byte-identical to the same changes made only with 0.6.1
/// forms (separate `set`s and `insert`s, inserted in that same written
/// order) from the same starting bytes. Because the chord is not already
/// in sorted order, a source that sorted a chord's keys before storing
/// them would make `modify`/`remove` land on different notes than the
/// 0.6.1 fixture does, and the final bytes would differ — not just
/// coincidentally agree. The same batch with its last op invalid leaves
/// the project unchanged and names that op's position.
#[test]
fn a_batch_mixing_old_and_new_ops_matches_061_forms_byte_for_byte() {
    let new_forms = project(&[("pad", "poly")]);
    let old_forms = project(&[("pad", "poly")]);
    assert_eq!(
        fs::read(new_forms.path().join("p")).unwrap(),
        fs::read(old_forms.path().join("p")).unwrap(),
        "fixtures must start identical"
    );

    let batch_new = json!([
        {"op":"set","layer":"pad","param":"tone","value":0.3},
        {"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}},
        {"op":"set","layer":"pad","values":{"pan":0.2,"gain":0.4}},
        {"op":"notes","layer":"pad","rows":[[1,1,62,70],[2,1,[67,60,64],75]]},
        {"op":"modify","layer":"pad","index":2,"note":{"beat":2,"len":1,"key":65,"vel":75}},
        {"op":"remove","layer":"pad","index":4}
    ]);
    cli(
        new_forms.path(),
        &["edit", "p", &batch_new.to_string()],
        true,
    );

    let batch_old = json!([
        {"op":"set","layer":"pad","param":"tone","value":0.3},
        {"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}},
        {"op":"set","layer":"pad","param":"pan","value":0.2},
        {"op":"set","layer":"pad","param":"gain","value":0.4},
        {"op":"insert","layer":"pad","note":{"beat":1,"len":1,"key":62,"vel":70}},
        {"op":"insert","layer":"pad","note":{"beat":2,"len":1,"key":67,"vel":75}},
        {"op":"insert","layer":"pad","note":{"beat":2,"len":1,"key":60,"vel":75}},
        {"op":"insert","layer":"pad","note":{"beat":2,"len":1,"key":64,"vel":75}},
        {"op":"modify","layer":"pad","index":2,"note":{"beat":2,"len":1,"key":65,"vel":75}},
        {"op":"remove","layer":"pad","index":4}
    ]);
    cli(
        old_forms.path(),
        &["edit", "p", &batch_old.to_string()],
        true,
    );

    assert_eq!(
        fs::read(new_forms.path().join("p")).unwrap(),
        fs::read(old_forms.path().join("p")).unwrap(),
        "mixed batch must match the same changes made only with 0.6.1 forms"
    );

    // The same batch, its last op (`remove`) now invalid, leaves the
    // project untouched and names op 5, the last position.
    let tmp = project(&[("pad", "poly")]);
    let dir = tmp.path();
    let before = fs::read(dir.join("p")).unwrap();
    let mut invalid = batch_new.as_array().unwrap().clone();
    let last = invalid.len() - 1;
    invalid[last] = json!({"op": "remove", "layer": "pad", "index": 99});
    let error = cli(dir, &["edit", "p", &json!(invalid).to_string()], false);
    let message = error["error"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("op {last}")),
        "{message}: does not name op {last}"
    );
    assert!(message.contains("unknown note index"), "{message}");
    assert_eq!(fs::read(dir.join("p")).unwrap(), before, "{message}");
}

// ------------------------------------------------------- params --voice V

/// Every `set`-op row of `params --voice voice`'s own `controls` (its
/// own voice-filtered list — not the unfiltered top-level
/// `set.layer`/`set.synth`/`set.drum` arrays, which are not filtered by
/// voice at all) is accepted as a key of `values` on `layer`, using that
/// row's own range midpoint or first `choices` entry; `voice` itself is
/// skipped. Returns how many rows were tried, having first checked that
/// count against the reply's own eligible-row count, so the caller knows
/// every row was actually exercised, not just one.
fn apply_every_set_row_as_values(dir: &Path, voice: &str, layer: &str) -> usize {
    let reply = cli(dir, &["params", "--voice", voice], true);
    assert_eq!(reply["voice"], voice);
    let controls = reply["controls"].as_array().unwrap();
    let rows: Vec<&Value> = controls
        .iter()
        .filter(|r| r["op"] == "set" && r["id"] != "voice")
        .collect();
    let expected = rows.len();
    let mut tried = 0;
    for row in rows {
        let name = row["id"].as_str().unwrap();
        let value = match row.get("choices").and_then(Value::as_array) {
            Some(choices) => choices[0].clone(),
            None => {
                let min = row["min"].as_f64().unwrap();
                let max = row["max"].as_f64().unwrap();
                json!(min + (max - min) / 2.)
            }
        };
        let op = json!({"op": "set", "layer": layer, "values": {name: value}});
        let applied = cli(dir, &["edit", "p", &op.to_string()], true);
        if applied["changed"] == true {
            cli(dir, &["undo", "p"], true);
        }
        tried += 1;
    }
    assert_eq!(tried, expected, "{voice}: did not try every set row");
    tried
}

/// Every eligible `set` parameter of a synth voice (`velvet`) and of a
/// drum voice (`thump`) is accepted as a `values` key on a layer of that
/// voice; a drum-only parameter is refused on the synth-voiced layer, and
/// a synth-only parameter is refused on the drum-voiced layer, each
/// naming exactly `values.PARAM` and the reason.
#[test]
fn params_voice_params_are_accepted_as_values_keys_on_that_voice() {
    let tmp = project(&[("synthy", "velvet"), ("drummy", "thump")]);
    let dir = tmp.path();

    let synth_tried = apply_every_set_row_as_values(dir, "velvet", "synthy");
    assert!(
        synth_tried > 5,
        "{synth_tried}: too few rows tried for velvet"
    );
    let drum_tried = apply_every_set_row_as_values(dir, "thump", "drummy");
    assert!(drum_tried > 5, "{drum_tried}: too few rows tried for thump");

    // A drum-only parameter, refused on the synth-voiced layer.
    let foreign_on_synth = json!({"op": "set", "layer": "synthy", "values": {"noise": 0.3}});
    let out = common::phyzome(dir)
        .args(["edit", "p", &foreign_on_synth.to_string()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(
        err["error"],
        "op 0 (set): values.noise: noise expected a thump, rim or tick voice; \
         this layer's voice is velvet"
    );

    // A synth-only parameter, refused on the drum-voiced layer.
    let foreign_on_drum = json!({"op": "set", "layer": "drummy", "values": {"drive": 0.3}});
    let out = common::phyzome(dir)
        .args(["edit", "p", &foreign_on_drum.to_string()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(
        err["error"],
        "op 0 (set): values.drive: drive expected a poly, round or velvet voice; \
         this layer's voice is thump"
    );
}
