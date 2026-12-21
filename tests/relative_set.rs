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
