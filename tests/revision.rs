//! `diff FILE JSON --revision`: prints only the project's revision.
mod common;

use serde_json::{Value, json};
use std::{ffi::OsString, fs, path::Path};

fn new_project(dir: &Path, file: &str) {
    let piece =
        json!({"title":"Revision","bpm":120,"beats":4,"layers":[{"id":"pad","voice":"poly"}]});
    let out = common::phyzome(dir)
        .args(["new", file, &piece.to_string()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// (exit code, stdout, stderr).
fn run(dir: &Path, args: &[&str]) -> (i32, Vec<u8>, Vec<u8>) {
    let out = common::phyzome(dir).args(args).output().unwrap();
    (out.status.code().unwrap(), out.stdout, out.stderr)
}

fn full_revision(dir: &Path, file: &str, ops: &str) -> String {
    let (code, stdout, stderr) = run(dir, &["diff", file, ops]);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
    let v: Value = serde_json::from_slice(&stdout).unwrap();
    v["revision"].as_str().unwrap().to_string()
}

/// Every entry under `dir`, recursively, each with its bytes if it is a
/// file (empty for a directory), for a before/after comparison that proves
/// a command wrote nothing anywhere under it, including in a new directory.
fn listing(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    fn walk(dir: &Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.push((path.clone(), vec![]));
                walk(&path, out);
            } else {
                let bytes = fs::read(&path).unwrap();
                out.push((path, bytes));
            }
        }
    }
    let mut entries = vec![];
    walk(dir, &mut entries);
    entries.sort();
    entries
}

#[test]
fn prints_exactly_the_revision_and_a_newline() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new_project(dir, "p.json");
    let changing = r#"{"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}}"#;
    let no_change = r#"{"op":"set","layer":"pad","param":"mute","value":false}"#;
    let array = r#"[{"op":"insert","layer":"pad","note":{"beat":1,"len":1,"key":62,"vel":80}},{"op":"set","layer":"pad","param":"mute","value":false}]"#;
    for ops in [changing, no_change, array] {
        let expected = full_revision(dir, "p.json", ops);
        assert_eq!(expected.len(), 64, "{expected}");
        assert!(
            expected
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "{expected}"
        );
        let (code, stdout, stderr) = run(dir, &["diff", "p.json", ops, "--revision"]);
        assert_eq!(code, 0, "{ops}: {}", String::from_utf8_lossy(&stderr));
        assert!(
            stderr.is_empty(),
            "{ops}: stderr {:?}",
            String::from_utf8_lossy(&stderr)
        );
        assert_eq!(stdout, format!("{expected}\n").into_bytes(), "{ops}");
    }
}

#[test]
fn invalid_ops_and_a_missing_file_fail_exactly_as_the_full_form_does() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new_project(dir, "p.json");
    let cases: &[(&str, &str)] = &[
        ("p.json", r#"{"op":"set","layer":"pad","param":"tone"}"#), // missing field
        (
            "p.json",
            r#"{"op":"set","layer":"missing","param":"tone","value":0.3}"#,
        ), // unknown layer
        ("p.json", "not json at all"),                              // bad JSON
        (
            "missing.json",
            r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
        ), // missing file
    ];
    for &(file, ops) in cases {
        let (full_code, full_out, full_err) = run(dir, &["diff", file, ops]);
        assert_ne!(full_code, 0, "{ops}: full form unexpectedly succeeded");
        assert!(full_out.is_empty(), "{ops}: full form wrote stdout");
        let (rev_code, rev_out, rev_err) = run(dir, &["diff", file, ops, "--revision"]);
        assert_eq!(rev_code, full_code, "{ops}");
        assert!(rev_out.is_empty(), "{ops}: --revision wrote stdout");
        assert_eq!(rev_err, full_err, "{ops}: error text differs");
    }

    // An edit refused because its layer is locked.
    let lock = r#"{"op":"lock","lock":{"id":"keep","kind":"layer","layer":"pad"}}"#;
    let (code, _, stderr) = run(dir, &["edit", "p.json", lock]);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
    let locked_ops = r#"{"op":"set","layer":"pad","param":"tone","value":0.5}"#;
    let (full_code, full_out, full_err) = run(dir, &["diff", "p.json", locked_ops]);
    assert_ne!(
        full_code, 0,
        "locked layer: full form unexpectedly succeeded"
    );
    assert!(full_out.is_empty());
    let (rev_code, rev_out, rev_err) = run(dir, &["diff", "p.json", locked_ops, "--revision"]);
    assert_eq!(rev_code, full_code);
    assert!(rev_out.is_empty());
    assert_eq!(rev_err, full_err, "locked layer: error text differs");

    // Oversized input: called in-process (`phyzome::cli::run`), as
    // `tests/batch_errors.rs` already does, to bypass the OS argv limit
    // rather than go through this file's own `run` (a child process).
    let base = r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#;
    let oversized = format!("{base}{}", " ".repeat(128 * 1024 - base.len() + 1));
    let file_path = dir.join("p.json").into_os_string().into_string().unwrap();
    // Retried while locked, for a lock another test's child process briefly
    // shares before it execs; capped the same way as the identical retry in
    // `tests/batch_errors.rs` (same try count, same sleep, same message), so
    // a lock that is never released fails this test instead of hanging it.
    const LOCK_RETRIES: u32 = 200;
    let in_process = |args: &[&str]| {
        for try_ in 1..=LOCK_RETRIES {
            match phyzome::cli::run(args.iter().map(OsString::from)) {
                Err(e) if e.error.starts_with("cannot lock output parent") => {
                    if try_ == LOCK_RETRIES {
                        panic!(
                            "cannot lock output parent: still locked after {LOCK_RETRIES} tries"
                        );
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                other => return other,
            }
        }
        unreachable!()
    };
    let full = match in_process(&["diff", &file_path, &oversized]) {
        Err(e) => e,
        Ok(_) => panic!("oversized: full form unexpectedly succeeded"),
    };
    let revision = match in_process(&["diff", &file_path, &oversized, "--revision"]) {
        Err(e) => e,
        Ok(_) => panic!("oversized: --revision form unexpectedly succeeded"),
    };
    assert_eq!(revision.error, full.error, "oversized: error text differs");
    assert_eq!(revision.usage, full.usage);
}

#[test]
fn a_file_name_that_looks_like_a_revision_field_is_not_mistaken_for_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let tricky = format!("x\"revision\":\"{}\"y.json", "0".repeat(64));
    new_project(dir, &tricky);
    let ops = r#"{"op":"set","layer":"pad","param":"tone","value":0.33}"#;
    let expected = full_revision(dir, &tricky, ops);
    assert_ne!(expected, "0".repeat(64));
    let (code, stdout, stderr) = run(dir, &["diff", &tricky, ops, "--revision"]);
    assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
    assert_eq!(stdout, format!("{expected}\n").into_bytes());
}

#[test]
fn guards_an_edit_against_an_intervening_change() {
    let ops = r#"{"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}}"#;
    let other = r#"{"op":"insert","layer":"pad","note":{"beat":1,"len":1,"key":64,"vel":80}}"#;

    // Without an intervening edit, the guarded edit succeeds.
    {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        new_project(dir, "p.json");
        let before = fs::read(dir.join("p.json")).unwrap();
        let (code, stdout, stderr) = run(dir, &["diff", "p.json", ops, "--revision"]);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
        let revision = String::from_utf8(stdout).unwrap();
        let revision = revision.trim_end();
        let (code, _, stderr) = run(dir, &["edit", "p.json", ops, "--if-match", revision]);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
        assert_ne!(fs::read(dir.join("p.json")).unwrap(), before);
    }

    // Take the revision, let another edit intervene, then the guarded edit
    // using the stale revision is refused and changes nothing.
    {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        new_project(dir, "p.json");
        let (code, stdout, stderr) = run(dir, &["diff", "p.json", ops, "--revision"]);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
        let revision = String::from_utf8(stdout).unwrap();
        let revision = revision.trim_end();
        let (code, _, stderr) = run(dir, &["edit", "p.json", other]);
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&stderr));
        let after_intervention = fs::read(dir.join("p.json")).unwrap();
        let (code, stdout, stderr) = run(dir, &["edit", "p.json", ops, "--if-match", revision]);
        assert_ne!(code, 0);
        assert!(stdout.is_empty());
        let text = String::from_utf8_lossy(&stderr);
        assert!(text.contains("stale revision"), "{text}");
        assert_eq!(fs::read(dir.join("p.json")).unwrap(), after_intervention);
    }
}

#[test]
fn writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    new_project(dir, "p.json");
    let cases = [
        r#"{"op":"insert","layer":"pad","note":{"beat":0,"len":1,"key":60,"vel":80}}"#,
        r#"{"op":"set","layer":"pad","param":"mute","value":false}"#,
        r#"{"op":"set","layer":"missing","param":"tone","value":0.3}"#,
    ];
    for ops in cases {
        let before = listing(dir);
        let (_, _, _) = run(dir, &["diff", "p.json", ops, "--revision"]);
        let after = listing(dir);
        assert_eq!(before, after, "{ops}");
    }
}
