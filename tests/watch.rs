mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
    let result = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(result.status.success(), ok, "{args:?}: {result:?}");
    serde_json::from_slice(if ok { &result.stdout } else { &result.stderr }).unwrap()
}

fn setup(dir: &Path) -> String {
    setup_layers(
        dir,
        json!([{"id":"pad","voice":"pad"},{"id":"bass","voice":"bass"}]),
    )
}

fn setup_layers(dir: &Path, layers: Value) -> String {
    let project = json!({"title":"Reconnect","beats":4,"bpm":120,"layers":layers});
    run(dir, &["new", "p", &project.to_string()], true);
    let original = fs::read(dir.join("p")).unwrap();
    let first = run(dir, &["watch", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    first["cursor"].as_str().unwrap().into()
}

fn poll(dir: &Path, cursor: &str) -> Value {
    run(dir, &["watch", "p", "--since", cursor], true)
}

#[test]
fn reconnect_replays_commits_not_commands() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = setup(dir);
    let ok = |args: &[&str]| run(dir, args, true);
    let edit = r#"[{"op":"set","layer":"pad","param":"gain","value":0.27},{"op":"set","layer":"pad","param":"tone","value":0.21}]"#;
    ok(&["take", "p", "save", "original"]);
    run(
        dir,
        &["edit", "p", edit, "--if-match", &"0".repeat(64)],
        false,
    );
    ok(&["edit", "p", edit]);
    assert_eq!(ok(&["edit", "p", edit])["changed"], false);
    ok(&["take", "p", "save", "other"]);
    ok(&["undo", "p"]);
    ok(&["redo", "p"]);
    ok(&["take", "p", "restore", "original"]);
    ok(&["take", "p", "mix", r#"{"layers":{"pad":"other"}}"#]);
    ok(&["edit", "p", r#"{"op":"tempo","bpm":130}"#]);
    let reply = poll(dir, &start);
    assert_eq!(reply, poll(dir, &start));
    let events = reply["events"].as_array().unwrap();
    assert_eq!(events.len(), 6);
    let mut cursors = std::collections::HashSet::new();
    for (i, cmd) in ["edit", "undo", "redo", "take restore", "take mix", "edit"]
        .iter()
        .enumerate()
    {
        assert_eq!(events[i]["command"], *cmd);
        assert!(cursors.insert(events[i]["cursor"].as_str().unwrap()));
        if i > 0 {
            assert_eq!(events[i - 1]["revision"], events[i]["previous_revision"]);
        }
        assert_eq!(
            events[i]["affected_layers"],
            if i == 5 {
                json!(["bass", "pad"])
            } else {
                json!(["pad"])
            }
        );
    }
}

#[test]
fn retention_is_bounded_and_gaps_are_explicit() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let ids: Vec<_> = (0..16).map(|i| format!("l{i:031}")).collect();
    let layers = ids
        .iter()
        .map(|id| json!({"id":id,"voice":"pad"}))
        .collect();
    let start = setup_layers(dir, Value::Array(layers));
    let mut oldest = start.clone();
    for i in 0..65 {
        let edit = json!({"op":"tempo","bpm":130+i%2});
        run(dir, &["edit", "p", &edit.to_string()], true);
        if i >= 63 {
            let reply = poll(dir, &oldest);
            let events = reply["events"].as_array().unwrap();
            assert_eq!(events.len(), 64);
            for event in events {
                assert_eq!(event["affected_layers"], json!(ids));
            }
            oldest = events[0]["cursor"].as_str().unwrap().into();
        }
    }
    let gap = poll(dir, &start);
    assert_eq!(gap["resync"], true);
    assert_eq!(gap["events"], json!([]));
    let cursor = gap["cursor"].as_str().unwrap();
    assert_eq!(poll(dir, cursor)["resync"], false);
    let mut p: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    p["title"] = json!("Replaced");
    fs::write(dir.join("p"), p.to_string()).unwrap();
    assert_eq!(poll(dir, cursor)["resync"], true);
}

const TEMPO: &[&str] = &["edit", "p", r#"{"op":"tempo","bpm":130}"#];

#[test]
fn missing_feed_requires_resync_with_or_without_pending_intent() {
    for pending in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let start = setup(dir);
        run(dir, TEMPO, true);
        let cursor = if pending {
            start
        } else {
            poll(dir, &start)["cursor"].as_str().unwrap().to_owned()
        };
        fs::rename(dir.join(".p.phyzome-feed"), dir.join("detached")).unwrap();
        let gap = poll(dir, &cursor);
        assert_eq!(gap["resync"], true);
        assert_eq!(gap["events"], json!([]));
        assert_ne!(gap["cursor"], cursor);
        assert_eq!(poll(dir, gap["cursor"].as_str().unwrap())["resync"], false);
    }
}

fn assert_watch_and_edit_rejected(dir: &Path) {
    let original = fs::read(dir.join("p")).unwrap();
    run(dir, &["watch", "p"], false);
    run(dir, TEMPO, false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn watch_and_edit_reject_symlink_and_directory_feeds() {
    for link in [true, false] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        setup(dir);
        let feed = dir.join(".p.phyzome-feed");
        let target = dir.join("valid-feed");
        fs::rename(&feed, &target).unwrap();
        let original = fs::read(&target).unwrap();
        if link {
            std::os::unix::fs::symlink(&target, &feed).unwrap();
        } else {
            fs::create_dir(&feed).unwrap();
        }
        assert_watch_and_edit_rejected(dir);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert_eq!(feed.is_symlink(), link);
        assert_eq!(feed.is_dir(), !link);
    }
}

#[test]
fn watch_and_edit_respect_held_writer_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = setup(dir);
    let lock = fs::File::open(dir).unwrap();
    lock.try_lock().unwrap();
    assert_watch_and_edit_rejected(dir);
    drop(lock);
    assert_eq!(poll(dir, &start)["cursor"], start);
}

#[test]
fn identical_external_target_cannot_confirm_pending_intent() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = setup(dir);
    run(dir, &["edit", "p", r#"{"op":"tempo","bpm":130}"#], true);
    // Same pending record and target bytes, but not the staged file.
    fs::copy(dir.join("p"), dir.join("replacement")).unwrap();
    fs::rename(dir.join("replacement"), dir.join("p")).unwrap();
    let gap = poll(dir, &start);
    assert_eq!(gap["resync"], true);
    assert_eq!(gap["events"], json!([]));
}

#[test]
fn unpublished_intent_and_corruption_do_not_emit_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = setup(dir);
    let original = fs::read(dir.join("p")).unwrap();
    let edit = ["edit", "p", r#"{"op":"tempo","bpm":130}"#];
    run(dir, &edit, true);
    // Recreate disk state after the write-ahead files but before project rename.
    fs::write(dir.join("p"), &original).unwrap();
    assert_eq!(poll(dir, &start)["cursor"], start);
    fs::write(dir.join(".p.phyzome-feed"), b"damaged").unwrap();
    run(dir, &edit, false);
    run(dir, &["watch", "p"], false);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
}

#[test]
fn tempo_map_step_and_ramp_edits_affect_every_layer_and_undo_restores() {
    // Watch reports committed revisions and layer dependencies, not frame
    // positions or print extents. A tempo map is a global dependency: both a
    // step and a ramp must mark every layer affected, and undo must show the
    // previous mapped state as a fresh commit even though no audio is rendered.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let start = setup(dir);
    let baseline = poll(dir, &start);
    assert_eq!(baseline["events"], json!([]));
    let step = run(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"tempo","bpm":120,"tempo_map":[{"beat":2,"bpm":90}]}"#,
        ],
        true,
    );
    let after_step = fs::read(dir.join("p")).unwrap();
    let ramp = run(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"tempo","bpm":120,"tempo_map":[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]}"#,
        ],
        true,
    );
    let after_ramp = fs::read(dir.join("p")).unwrap();
    assert_ne!(after_ramp, after_step);
    let undone = run(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), after_step);
    assert_eq!(undone["revision"], step["revision"]);

    let reply = poll(dir, &start);
    assert_eq!(reply["resync"], false);
    assert_eq!(reply["revision"], step["revision"]);
    let events = reply["events"].as_array().unwrap();
    assert_eq!(events.len(), 3);
    assert_eq!(reply["cursor"], events[2]["cursor"]);
    assert_eq!(events[0]["command"], "edit");
    assert_eq!(events[0]["previous_revision"], baseline["revision"]);
    assert_eq!(events[0]["revision"], step["revision"]);
    assert_eq!(events[0]["affected_layers"], json!(["bass", "pad"]));
    assert_eq!(events[1]["command"], "edit");
    assert_eq!(events[1]["previous_revision"], step["revision"]);
    assert_eq!(events[1]["revision"], ramp["revision"]);
    assert_eq!(events[1]["affected_layers"], json!(["bass", "pad"]));
    assert_eq!(events[2]["command"], "undo");
    assert_eq!(events[2]["previous_revision"], ramp["revision"]);
    assert_eq!(events[2]["revision"], step["revision"]);
    assert_eq!(events[2]["affected_layers"], json!(["bass", "pad"]));
}
