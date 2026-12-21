//! `diff FILE JSON --revision`: prints only the project's revision.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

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

/// Every file in `dir` (not recursive) with its bytes, for a before/after
/// comparison that proves a command wrote nothing.
fn listing(dir: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            let bytes = fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect();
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
