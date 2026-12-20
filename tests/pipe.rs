//! A reader that stops reading (`phyzome schema | head -c 100`) is not a
//! failure: the command exits 0 and says nothing. Any other write failure
//! is still reported as "completed, but writing failed".
use std::{fs, process::Command};

fn phyzome(dir: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_phyzome"));
    c.current_dir(dir).env("PHYZOME_CACHE", "off");
    c
}

/// Run with stdout a pipe whose read end is already closed, so the first
/// write fails with EPIPE, every time.
fn into_closed_pipe(mut cmd: Command) -> std::process::Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    cmd.stdout(writer).output().unwrap()
}

#[test]
fn a_closed_pipe_is_a_quiet_success_for_a_read_only_command() {
    let temp = tempfile::tempdir().unwrap();
    let mut cmd = phyzome(temp.path());
    cmd.arg("schema");
    let out = into_closed_pipe(cmd);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn a_closed_pipe_after_a_change_leaves_it_complete_and_undoable() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let new = phyzome(dir)
        .args([
            "new",
            "p.json",
            r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"a","voice":"poly"}]}"#,
        ])
        .output()
        .unwrap();
    assert!(new.status.success());
    let before = fs::read(dir.join("p.json")).unwrap();
    let mut cmd = phyzome(dir);
    cmd.args([
        "edit",
        "p.json",
        r#"{"op":"set","layer":"a","param":"tone","value":0.3}"#,
    ]);
    let out = into_closed_pipe(cmd);
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let after = fs::read(dir.join("p.json")).unwrap();
    assert_ne!(after, before, "the edit was made");
    let undo = phyzome(dir).args(["undo", "p.json"]).output().unwrap();
    assert!(undo.status.success());
    assert_eq!(fs::read(dir.join("p.json")).unwrap(), before, "and undoes");
}

#[test]
fn a_closed_pipe_after_a_tempo_map_change_keeps_its_mapped_frames_and_undo() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let new = phyzome(dir)
        .args([
            "new",
            "p.json",
            r#"{"title":"Mapped","bpm":120,"beats":8,"layers":[{"id":"hit","voice":"pluck","space":0}]}"#,
        ])
        .output()
        .unwrap();
    assert!(
        new.status.success(),
        "{}",
        String::from_utf8_lossy(&new.stderr)
    );
    let before = fs::read(dir.join("p.json")).unwrap();
    let mut cmd = phyzome(dir);
    cmd.args([
        "edit",
        "p.json",
        r#"[{"op":"insert","layer":"hit","note":{"beat":3.5,"len":1,"key":60,"vel":98}},{"op":"tempo","bpm":120,"tempo_map":[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]}]"#,
    ]);
    let out = into_closed_pipe(cmd);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let after = fs::read(dir.join("p.json")).unwrap();
    assert_ne!(after, before, "the mapped edit was made");

    // Printing the mapped cue sheet into a closed pipe is also a quiet success.
    let mut cue_cmd = phyzome(dir);
    cue_cmd.args(["cues", "p.json"]);
    let out = into_closed_pipe(cue_cmd);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read(dir.join("p.json")).unwrap(),
        after,
        "cues is read only"
    );

    let cue_output = phyzome(dir).args(["cues", "p.json"]).output().unwrap();
    assert!(cue_output.status.success());
    assert!(cue_output.stderr.is_empty());
    let cues: serde_json::Value = serde_json::from_slice(&cue_output.stdout).unwrap();
    assert_eq!(cues["score"]["frames"], 114_542);
    assert_eq!(cues["print"]["frames"], 306_542);
    assert_eq!(cues["layers"][0]["notes"][0]["frame"], 60_346);

    let undo = phyzome(dir).args(["undo", "p.json"]).output().unwrap();
    assert!(undo.status.success());
    assert!(undo.stderr.is_empty());
    assert_eq!(fs::read(dir.join("p.json")).unwrap(), before, "and undoes");
}

#[cfg(target_os = "linux")]
#[test]
fn any_other_write_failure_is_still_reported_as_completed() {
    let temp = tempfile::tempdir().unwrap();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let out = phyzome(temp.path())
        .arg("--version")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(v["completed"], true);
    assert_eq!(v["ok"], false);
}
