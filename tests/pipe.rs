//! A reader that stops reading (`phyzome schema | head -c 100`) is not a
//! failure: the command exits 0 and says nothing. Any other write failure
//! is still reported as "completed, but writing failed".
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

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

// --------------------------------------------------------- `-` and `@file`

/// Every usage form containing `JSON`, fixed here so the coverage test below
/// can compare it against `help`'s own list both ways.
const JSON_FORMS: &[&str] = &[
    "new FILE JSON",
    "recipes [JSON]",
    "suggest FILE JSON",
    "preview FILE OUT.wav JSON",
    "audition FILE OUT.wav JSON",
    "fit JSON",
    "fit FILE JSON",
    "cues FILE [JSON]",
    "deliver FILE OUT.wav JSON",
    "diff FILE JSON",
    "diff FILE JSON --revision",
    "edit FILE JSON [--if-match HASH]",
    "take FILE mix JSON [--if-match HASH]",
    "audio snap SOURCE.wav JSON",
];

/// `edit FILE JSON [--if-match HASH]` and `take FILE mix JSON [--if-match
/// HASH]` each have a guarded and an unguarded shape to exercise; every
/// other form has only one.
fn guarded_variants(form: &str) -> &'static [bool] {
    if form == "edit FILE JSON [--if-match HASH]" || form == "take FILE mix JSON [--if-match HASH]"
    {
        &[false, true]
    } else {
        &[false]
    }
}

#[test]
fn the_json_forms_table_matches_help_exactly() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let out = phyzome(dir).arg("help").output().unwrap();
    let help: Value = serde_json::from_slice(&out.stdout).unwrap();
    let usage = help["usage"].as_str().unwrap();
    let forms: BTreeSet<&str> = usage
        .trim_start_matches("phyzome ")
        .split(" | ")
        .filter(|f| f.contains("JSON"))
        .collect();
    let table: BTreeSet<&str> = JSON_FORMS.iter().copied().collect();
    for f in &forms {
        assert!(
            table.contains(f),
            "usage form {f:?} has no row in JSON_FORMS"
        );
    }
    for f in &table {
        assert!(
            forms.contains(f),
            "{f:?} is not a JSON-taking usage form any more"
        );
    }
}

/// Where `-` or `@PATH` goes, and what else the command line needs.
struct Prepared {
    prefix: Vec<String>,
    json: String,
    suffix: Vec<String>,
}

const EDIT_OP: &str = r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#;

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|x| x.to_string()).collect()
}

/// A fresh project with one note on `pad`, so a form that needs something
/// to render against (`preview`, `audition`, `deliver`) has it.
fn new_project(dir: &Path) {
    let piece = r#"{"title":"Pipe","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#;
    let out = phyzome(dir)
        .args(["new", "p.json", piece])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = phyzome(dir)
        .args([
            "edit",
            "p.json",
            r#"{"op":"insert","layer":"pad","note":{"beat":0,"len":2,"key":60,"vel":80}}"#,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn ok(dir: &Path, args: &[&str]) {
    let out = phyzome(dir).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Builds identical fixture state for `form` and returns where `-`/`@PATH`
/// goes and what the rest of the command line is. Called once per fresh
/// directory, so calling it twice with the same `form` on two fresh,
/// otherwise-untouched directories gives two identical starting states.
fn prepare(dir: &Path, form: &str, guarded: bool) -> Prepared {
    let guard = |dir: &Path, file: &str| {
        let out = phyzome(dir)
            .args(["inspect", file, "--revision"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        v(&["--if-match", reply["revision"].as_str().unwrap()])
    };
    match form {
        "new FILE JSON" => Prepared {
            prefix: v(&["new", "p.json"]),
            json: r#"{"title":"Pipe","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#
                .to_string(),
            suffix: vec![],
        },
        "recipes [JSON]" => Prepared {
            prefix: v(&["recipes"]),
            json: r#"{"id":"soft_anchor"}"#.to_string(),
            suffix: vec![],
        },
        "fit JSON" => Prepared {
            prefix: v(&["fit"]),
            json: r#"{"seconds":2,"markers":[{"id":"x","at":1}]}"#.to_string(),
            suffix: vec![],
        },
        "suggest FILE JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["suggest", "p.json"]),
                json: r#"{"layer":"pad","from":0,"at":2,"range":[48,72]}"#.to_string(),
                suffix: vec![],
            }
        }
        "preview FILE OUT.wav JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["preview", "p.json", "out.wav"]),
                json: r#"{"layer":"pad","start":0,"end":1,"loops":1}"#.to_string(),
                suffix: vec![],
            }
        }
        "audition FILE OUT.wav JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["audition", "p.json", "out.wav"]),
                json: r#"{"start":0,"end":1}"#.to_string(),
                suffix: vec![],
            }
        }
        "fit FILE JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["fit", "p.json"]),
                json: r#"{"seconds":2,"markers":[{"id":"x","at":1}]}"#.to_string(),
                suffix: vec![],
            }
        }
        "cues FILE [JSON]" => {
            new_project(dir);
            Prepared {
                prefix: v(&["cues", "p.json"]),
                json: r#"{"beats_per_bar":4}"#.to_string(),
                suffix: vec![],
            }
        }
        "deliver FILE OUT.wav JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["deliver", "p.json", "out.wav"]),
                json: r#"{"seconds":1}"#.to_string(),
                suffix: vec![],
            }
        }
        "diff FILE JSON" => {
            new_project(dir);
            Prepared {
                prefix: v(&["diff", "p.json"]),
                json: EDIT_OP.to_string(),
                suffix: vec![],
            }
        }
        "diff FILE JSON --revision" => {
            new_project(dir);
            Prepared {
                prefix: v(&["diff", "p.json"]),
                json: EDIT_OP.to_string(),
                suffix: v(&["--revision"]),
            }
        }
        "edit FILE JSON [--if-match HASH]" => {
            new_project(dir);
            let suffix = if guarded {
                guard(dir, "p.json")
            } else {
                vec![]
            };
            Prepared {
                prefix: v(&["edit", "p.json"]),
                json: EDIT_OP.to_string(),
                suffix,
            }
        }
        "take FILE mix JSON [--if-match HASH]" => {
            new_project(dir);
            ok(dir, &["take", "p.json", "save", "a"]);
            ok(dir, &["edit", "p.json", EDIT_OP]);
            ok(dir, &["take", "p.json", "save", "b"]);
            let suffix = if guarded {
                guard(dir, "p.json")
            } else {
                vec![]
            };
            Prepared {
                prefix: v(&["take", "p.json", "mix"]),
                json: r#"{"base":"a","layers":{"pad":"b"}}"#.to_string(),
                suffix,
            }
        }
        "audio snap SOURCE.wav JSON" => {
            new_project(dir);
            ok(dir, &["render", "p.json", "print"]);
            Prepared {
                prefix: v(&["audio", "snap", "print/mix.wav"]),
                json: r#"{"root":0,"scale":"major"}"#.to_string(),
                suffix: vec![],
            }
        }
        _ => unreachable!("{form}"),
    }
}

#[derive(Clone, Copy, Debug)]
enum Route {
    Argument,
    Stdin,
    File,
}

/// `pipe-input.json`, the carrier used for the `@file` route: not an output
/// of any command, excluded from every directory comparison below.
const INPUT_CARRIER: &str = "pipe-input.json";

/// Writes `data` to the spawned child's stdin from a separate thread so a
/// payload bigger than the pipe buffer cannot deadlock against this thread
/// collecting stdout and stderr (the classic two-pipe deadlock: with a
/// single thread, a large write can block waiting for a reader that is
/// itself waiting for this thread to finish writing).
fn spawn_with_stdin(mut cmd: Command, data: Vec<u8>) -> std::process::Output {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    out
}

fn run_route(
    dir: &Path,
    prefix: &[String],
    json: &str,
    suffix: &[String],
    route: Route,
) -> std::process::Output {
    let mut args = prefix.to_vec();
    let mut stdin_data: Option<&str> = None;
    match route {
        Route::Argument => args.push(json.to_string()),
        Route::Stdin => {
            args.push("-".to_string());
            stdin_data = Some(json);
        }
        Route::File => {
            fs::write(dir.join(INPUT_CARRIER), json).unwrap();
            args.push(format!("@{INPUT_CARRIER}"));
        }
    }
    args.extend(suffix.iter().cloned());
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut cmd = phyzome(dir);
    cmd.args(&argv);
    match stdin_data {
        Some(data) => spawn_with_stdin(cmd, data.as_bytes().to_vec()),
        None => cmd.output().unwrap(),
    }
}

/// Every entry under `dir`, recursively, by its path relative to `dir`, each
/// regular file with its exact bytes (a directory, or a FIFO fixture a
/// refusal test created, gets none: opening a FIFO to read it would block
/// forever with no writer; a file this process cannot read, a fixture for
/// that kind of refusal test, gets none either, rather than panicking —
/// still enough to prove nothing was written where nothing could have
/// been); excludes the `@file` route's own input carrier, which is not an
/// output of any command. Nothing is normalized here: see `Allowed` for the
/// declared fields a real difference may fall on without failing the
/// three-way test.
fn snapshot_files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path.strip_prefix(base).unwrap().to_path_buf();
            if rel == Path::new(INPUT_CARRIER) {
                continue;
            }
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                walk(base, &path, out);
            } else if file_type.is_file() {
                out.insert(rel, fs::read(&path).unwrap_or_default());
            } else {
                out.insert(rel, vec![]);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Every leaf of a JSON value, by its path, as text; an object or array
/// becomes its children's paths, a scalar its own.
fn flatten_value(v: &Value) -> BTreeMap<String, String> {
    fn walk(v: &Value, path: String, out: &mut BTreeMap<String, String>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    walk(x, format!("{path}/{k}"), out);
                }
            }
            Value::Array(a) => {
                for (i, x) in a.iter().enumerate() {
                    walk(x, format!("{path}/{i}"), out);
                }
            }
            other => {
                out.insert(path, other.to_string());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(v, String::new(), &mut out);
    out
}

/// Every field of a command's stdout, by `flatten_value`. Not JSON (the bare
/// revision line, or an error body that failed to parse) is one field at
/// `""`. A path inside `dir` is normalised to `$DIR`, the only way two
/// identical runs in different temporary directories could otherwise
/// disagree.
fn reply_fields(stdout: &[u8], dir: &Path) -> BTreeMap<String, String> {
    let text = String::from_utf8_lossy(stdout).replace(&dir.display().to_string(), "$DIR");
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => flatten_value(&v),
        Err(_) => BTreeMap::from([(String::new(), text)]),
    }
}

/// Every field path where the two maps disagree (including one holding it
/// and the other not).
fn differing_paths(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> BTreeSet<String> {
    a.keys()
        .chain(b.keys())
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

/// Every field that differs between two directory snapshots, qualified by
/// the file it is in (`"file:/json/pointer"`) when both sides of that one
/// file parse as JSON; a file present on only one side, or one whose bytes
/// are not JSON on either side (a WAV, for instance), is reported by its own
/// path alone, with no pointer, since there is then no finer way to say what
/// differs — and no risk of a lossy text conversion of binary bytes masking
/// a real difference, which comparing as JSON values directly avoids.
fn differing_file_fields(
    a: &BTreeMap<PathBuf, Vec<u8>>,
    b: &BTreeMap<PathBuf, Vec<u8>>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let names: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();
    for path in names {
        let name = path.display().to_string();
        match (a.get(path), b.get(path)) {
            (Some(x), Some(y)) if x == y => {}
            (Some(x), Some(y)) => {
                match (
                    serde_json::from_slice::<Value>(x),
                    serde_json::from_slice::<Value>(y),
                ) {
                    (Ok(vx), Ok(vy)) => {
                        for field in differing_paths(&flatten_value(&vx), &flatten_value(&vy)) {
                            out.insert(format!("{name}:{field}"));
                        }
                    }
                    _ => {
                        out.insert(name);
                    }
                }
            }
            _ => {
                out.insert(name);
            }
        }
    }
    out
}

struct Recorded {
    status: Option<i32>,
    stderr: Vec<u8>,
    fields: BTreeMap<String, String>,
    files: BTreeMap<PathBuf, Vec<u8>>,
}

/// Does not assert success: a status divergence between routes is the
/// three-way test's own concern, not this helper's.
fn record(form: &str, guarded: bool, route: Route) -> Recorded {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let prepared = prepare(dir, form, guarded);
    let out = run_route(
        dir,
        &prepared.prefix,
        &prepared.json,
        &prepared.suffix,
        route,
    );
    Recorded {
        status: out.status.code(),
        stderr: out.stderr.clone(),
        fields: reply_fields(&out.stdout, dir),
        files: snapshot_files(dir),
    }
}

/// Exactly which reply fields and file fields two runs of the same form,
/// from identical fresh states, are allowed to disagree on — declared here,
/// ahead of any run, from reading the code that produces each one, never
/// from what one control run happened to show. A control run that tied by
/// chance (the same wall-clock second, or the same file-system timestamp
/// resolution, as the other) would make an empirically-derived list flip
/// between passing and failing the very next time it runs; naming the field
/// instead cannot.
struct Allowed {
    /// Reply field paths, `reply_fields`'s own format.
    fields: &'static [&'static str],
    /// `"file:/json/pointer"`, `differing_file_fields`'s own format.
    files: &'static [&'static str],
}

const NOTHING_ALLOWED: Allowed = Allowed {
    fields: &[],
    files: &[],
};

/// `preview`'s wall-clock measurements of how long this run's own synthesis
/// took, and everything derived from them (`src/audio/preview.rs`'s
/// `offline_ms`/`warm_ms`; `src/audio/preview/capture.rs`'s `timing()`,
/// every field there but `blocks`, `period_ms`, `last_block_frames` and
/// `basis`, which come from the request or the grid, not the clock).
///
/// The reply also has a per-edit log, each entry with its own wall-clock
/// fields (`block_ready_ms`, `received_ms`, `input_to_apply_ms`,
/// `input_to_block_ready_ms`, in `capture.rs`). None of those are declared
/// below: this fixture's request sends no edits, so that log is always
/// empty and none of its fields exist to differ on. A fixture that does
/// send edits must declare its own wall-clock fields of that log here first.
const PREVIEW: Allowed = Allowed {
    fields: &[
        "/preparation/offline_ms",
        "/preparation/warm_ms",
        "/timing/elapsed_ms",
        "/timing/processing_ms",
        "/timing/processing_mean_ms",
        "/timing/processing_p99_ms",
        "/timing/processing_max_ms",
        "/timing/mean_headroom_percent",
        "/timing/worst_headroom_percent",
        "/timing/processing_misses",
        "/timing/wall_deadline_misses",
        "/timing/worst_start_delay_ms",
        "/timing/minimum_wall_slack_ms",
        "/timing/worst_wall_headroom_percent",
    ],
    files: &[],
};

/// `deliver`'s `.out.wav.phyzome-delivery` receipt (`src/store/delivery.rs`'s
/// `Receipt`/`Stamp`): every field that identifies this exact destination
/// path and this exact file instance, not its content — the destination's
/// own digest, the device and inode, and the modification/change times in
/// both seconds and nanoseconds. Not `digest` (the delivered bytes' own
/// hash) or `wav/len` (their length): both describe the content, and a real
/// difference there must still fail.
const DELIVER: Allowed = Allowed {
    fields: &[],
    files: &[
        ".out.wav.phyzome-delivery:/phyzome_delivery_v1",
        ".out.wav.phyzome-delivery:/wav/dev",
        ".out.wav.phyzome-delivery:/wav/ino",
        ".out.wav.phyzome-delivery:/wav/mtime",
        ".out.wav.phyzome-delivery:/wav/mtime_nsec",
        ".out.wav.phyzome-delivery:/wav/ctime",
        ".out.wav.phyzome-delivery:/wav/ctime_nsec",
    ],
};

fn allowed_differences(form: &str) -> Allowed {
    match form {
        "preview FILE OUT.wav JSON" => PREVIEW,
        "deliver FILE OUT.wav JSON" => DELIVER,
        _ => NOTHING_ALLOWED,
    }
}

/// Whether `entry` (`"file:/json/pointer"`) is a field actually present,
/// parsed as JSON, in that file in either snapshot — so a stale entry in
/// `Allowed` is caught, not silently ignored.
fn file_field_present(
    a: &BTreeMap<PathBuf, Vec<u8>>,
    b: &BTreeMap<PathBuf, Vec<u8>>,
    entry: &str,
) -> bool {
    let (file, field) = entry.split_once(':').unwrap();
    [a, b].into_iter().any(|files| {
        files.get(Path::new(file)).is_some_and(|bytes| {
            serde_json::from_slice::<Value>(bytes)
                .is_ok_and(|v| flatten_value(&v).contains_key(field))
        })
    })
}

/// From two identical fresh starting states, run the argument form twice: a
/// control proving the declared `allowed` list is neither hiding an unknown
/// non-determinism (everything that actually differs between the two is in
/// it) nor stale (everything declared is actually present to differ on).
fn check_allowed_differences(form: &str, guarded: bool, allowed: &Allowed) {
    let a = record(form, guarded, Route::Argument);
    let b = record(form, guarded, Route::Argument);
    for (label, r) in [("a", &a), ("b", &b)] {
        assert_eq!(
            r.status,
            Some(0),
            "{form} (guarded={guarded}): control run {label} failed: {}",
            String::from_utf8_lossy(&r.stderr)
        );
    }
    let field_diff = differing_paths(&a.fields, &b.fields);
    let unknown: Vec<&String> = field_diff
        .iter()
        .filter(|f| !allowed.fields.contains(&f.as_str()))
        .collect();
    assert!(
        unknown.is_empty(),
        "{form} (guarded={guarded}): two argument-form runs from identical fresh states \
         disagree on undeclared reply field(s) {unknown:?}; add each to `Allowed` with a \
         reason, or this is a real non-determinism"
    );
    for &f in allowed.fields {
        assert!(
            a.fields.contains_key(f) || b.fields.contains_key(f),
            "{form} (guarded={guarded}): declared field {f:?} is not present in the reply; \
             stale entry in `Allowed`"
        );
    }
    let file_diff = differing_file_fields(&a.files, &b.files);
    let unknown_files: Vec<&String> = file_diff
        .iter()
        .filter(|f| !allowed.files.contains(&f.as_str()))
        .collect();
    assert!(
        unknown_files.is_empty(),
        "{form} (guarded={guarded}): two argument-form runs from identical fresh states \
         disagree on undeclared file field(s) {unknown_files:?}; add each to `Allowed` with \
         a reason, or this is a real non-determinism"
    );
    for &f in allowed.files {
        assert!(
            file_field_present(&a.files, &b.files, f),
            "{form} (guarded={guarded}): declared file field {f:?} is not present; stale \
             entry in `Allowed`"
        );
    }
}

#[test]
fn stdin_and_file_are_equivalent_to_the_argument_for_every_json_form() {
    for &form in JSON_FORMS {
        for &guarded in guarded_variants(form) {
            let allowed = allowed_differences(form);
            check_allowed_differences(form, guarded, &allowed);
            let arg = record(form, guarded, Route::Argument);
            assert_eq!(
                arg.status,
                Some(0),
                "{form} (guarded={guarded}) via Argument: {}",
                String::from_utf8_lossy(&arg.stderr)
            );
            for (name, route) in [("-", Route::Stdin), ("@file", Route::File)] {
                let other = record(form, guarded, route);
                let label = format!("{form} (guarded={guarded}) via {name}");
                assert_eq!(
                    other.status,
                    arg.status,
                    "{label}: exit status differs from the argument form: {}",
                    String::from_utf8_lossy(&other.stderr)
                );
                assert!(other.stderr.is_empty(), "{label}: stderr");
                let diff = differing_paths(&arg.fields, &other.fields);
                let unexpected: Vec<&String> = diff
                    .iter()
                    .filter(|f| !allowed.fields.contains(&f.as_str()))
                    .collect();
                assert!(
                    unexpected.is_empty(),
                    "{label}: unexpected reply differences {unexpected:?} (arg={:?} other={:?})",
                    unexpected
                        .iter()
                        .map(|k| &arg.fields[*k])
                        .collect::<Vec<_>>(),
                    unexpected
                        .iter()
                        .map(|k| &other.fields[*k])
                        .collect::<Vec<_>>()
                );
                let file_diff = differing_file_fields(&arg.files, &other.files);
                let unexpected_files: Vec<&String> = file_diff
                    .iter()
                    .filter(|f| !allowed.files.contains(&f.as_str()))
                    .collect();
                assert!(
                    unexpected_files.is_empty(),
                    "{label}: unexpected file differences {unexpected_files:?}"
                );
            }
        }
    }
}

#[test]
fn a_trailing_newline_is_accepted_through_stdin_and_file_for_every_form() {
    for &form in JSON_FORMS {
        for &guarded in guarded_variants(form) {
            for route in [Route::Stdin, Route::File] {
                let temp = tempfile::tempdir().unwrap();
                let dir = temp.path();
                let prepared = prepare(dir, form, guarded);
                let json = format!("{}\n", prepared.json);
                let out = run_route(dir, &prepared.prefix, &json, &prepared.suffix, route);
                assert_eq!(
                    out.status.code(),
                    Some(0),
                    "{form} (guarded={guarded}) via {route:?} with a trailing newline: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        }
    }
}

#[test]
fn non_json_positions_are_not_special_cased() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let piece = r#"{"title":"Pipe","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#;

    ok(dir, &["new", "-", piece]);
    assert!(
        dir.join("-").is_file(),
        "FILE \"-\" was not created literally"
    );

    ok(dir, &["new", "@x.json", piece]);
    assert!(
        dir.join("@x.json").is_file(),
        "FILE \"@x.json\" was not created literally"
    );

    let out = phyzome(dir).args(["inspect", "-"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        v["title"], "Pipe",
        "inspect - did not read the file named -"
    );
}

#[test]
fn a_live_preview_request_cannot_also_come_from_standard_input() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    let live = r#"{"layer":"pad","start":0,"end":1,"loops":1,"live":true}"#;
    let prefix = v(&["preview", "p.json", "out.wav"]);

    let before = snapshot_files(dir);
    let out = run_route(dir, &prefix, live, &[], Route::Stdin);
    assert_eq!(
        out.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.stdout.is_empty());
    let via_stdin: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(via_stdin["ok"], false);
    let message = via_stdin["error"].as_str().unwrap();
    assert!(message.contains("standard input"), "{message}");
    assert!(
        message.contains("argument") || message.contains("@file"),
        "{message}"
    );
    assert_eq!(snapshot_files(dir), before, "nothing should be written");

    // Not specially refused as an argument or through `@file`: both reach
    // `preview` itself and fail identically (there is no dedicated stdin
    // pipe here for the live session itself to read from, a separate,
    // pre-existing requirement unaffected by any of this).
    let via_argument = run_route(dir, &prefix, live, &[], Route::Argument);
    let via_file = run_route(dir, &prefix, live, &[], Route::File);
    assert_eq!(via_argument.status.code(), via_file.status.code());
    let argument_err: Value = serde_json::from_slice(&via_argument.stderr).unwrap();
    let file_err: Value = serde_json::from_slice(&via_file.stderr).unwrap();
    assert_eq!(argument_err["error"], file_err["error"]);
    assert_ne!(argument_err["error"], via_stdin["error"]);
}

fn assert_refused_without_writing(
    dir: &Path,
    prefix: &[&str],
    json_arg: &str,
    stdin: Option<&[u8]>,
    name_substring: &str,
) {
    let before = snapshot_files(dir);
    let mut args: Vec<&str> = prefix.to_vec();
    args.push(json_arg);
    let mut cmd = phyzome(dir);
    cmd.args(&args);
    let out = match stdin {
        Some(data) => spawn_with_stdin(cmd, data.to_vec()),
        None => cmd.output().unwrap(),
    };
    assert_eq!(
        out.status.code(),
        Some(1),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "{args:?}: stdout {:?}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(v["ok"], false, "{args:?}");
    assert!(v.get("usage").is_none(), "{args:?}: has a usage key");
    let message = v["error"].as_str().unwrap();
    assert!(
        message.contains(name_substring),
        "{args:?}: {message:?} missing {name_substring:?}"
    );
    assert_eq!(
        snapshot_files(dir),
        before,
        "{args:?}: something changed on disk"
    );
}

#[test]
fn every_refusal_names_its_source_and_writes_nothing_for_edit_and_new() {
    for prefix in [&["edit", "p.json"][..], &["new", "nf.json"][..]] {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        new_project(dir);

        assert_refused_without_writing(dir, prefix, "@missing.json", None, "missing.json");

        fs::create_dir(dir.join("adir")).unwrap();
        assert_refused_without_writing(dir, prefix, "@adir", None, "adir");

        assert_refused_without_writing(dir, prefix, "@/dev/null", None, "/dev/null");

        let fifo_path = dir.join("afifo");
        let status = Command::new("mkfifo").arg(&fifo_path).status().unwrap();
        assert!(status.success());
        assert_refused_without_writing(dir, prefix, "@afifo", None, "afifo");

        assert_refused_without_writing(dir, prefix, "@", None, "needs a path");

        assert_refused_without_writing(dir, prefix, "-", Some(b""), "standard input");
        fs::write(dir.join("empty.json"), b"").unwrap();
        assert_refused_without_writing(dir, prefix, "@empty.json", None, "empty.json");

        assert_refused_without_writing(dir, prefix, "-", Some(&[0xff, 0xfe]), "standard input");
        fs::write(dir.join("binary.json"), [0xff_u8, 0xfe]).unwrap();
        assert_refused_without_writing(dir, prefix, "@binary.json", None, "binary.json");

        let oversized = " ".repeat(128 * 1024 + 2);
        assert_refused_without_writing(
            dir,
            prefix,
            "-",
            Some(oversized.as_bytes()),
            "standard input",
        );
        fs::write(dir.join("big.json"), &oversized).unwrap();
        assert_refused_without_writing(dir, prefix, "@big.json", None, "big.json");
    }
}

#[test]
fn the_128_kib_boundary_is_identical_through_stdin_and_file_for_edit_and_diff() {
    const BOUND: usize = 128 * 1024;
    let base = EDIT_OP;
    for cmd in ["edit", "diff"] {
        for route in [Route::Stdin, Route::File] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            new_project(dir);
            let prefix = v(&[cmd, "p.json"]);

            let at_limit = format!("{base}{}", " ".repeat(BOUND - base.len()));
            let out = run_route(dir, &prefix, &at_limit, &[], route);
            assert_eq!(
                out.status.code(),
                Some(0),
                "{cmd} via {route:?} at exactly MAX_INPUT: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            let before = snapshot_files(dir);
            let one_over = format!("{base}{}", " ".repeat(BOUND - base.len() + 1));
            let out = run_route(dir, &prefix, &one_over, &[], route);
            assert_eq!(
                out.status.code(),
                Some(1),
                "{cmd} via {route:?} at MAX_INPUT + 1"
            );
            let v: Value = serde_json::from_slice(&out.stderr).unwrap();
            assert!(
                v["error"].as_str().unwrap().contains("exceeds 128 KiB"),
                "{cmd} via {route:?} at MAX_INPUT + 1: {v}"
            );
            assert_eq!(snapshot_files(dir), before);

            let two_over = format!("{base}{}", " ".repeat(BOUND - base.len() + 2));
            let out = run_route(dir, &prefix, &two_over, &[], route);
            assert_eq!(
                out.status.code(),
                Some(1),
                "{cmd} via {route:?} at MAX_INPUT + 2"
            );
            let v: Value = serde_json::from_slice(&out.stderr).unwrap();
            assert!(
                !v["error"].as_str().unwrap().contains("exceeds 128 KiB"),
                "{cmd} via {route:?} at MAX_INPUT + 2 reached the command, not the helper: {v}"
            );
            assert_eq!(snapshot_files(dir), before);
        }
    }
}

/// Every `@PATH` refusal names the path exactly once (counted, not merely
/// found), so a hostile long path cannot make a hostile long message twice
/// over.
#[test]
fn an_at_path_refusal_names_the_path_exactly_once() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::create_dir(dir.join("adir")).unwrap();
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let fifo_path = dir.join("afifo");
    let status = Command::new("mkfifo").arg(&fifo_path).status().unwrap();
    assert!(status.success());

    for (arg, name) in [
        ("@missing.json", "missing.json"),
        ("@adir", "adir"),
        ("@/dev/null", "/dev/null"),
        ("@afifo", "afifo"),
        ("@big.json", "big.json"),
    ] {
        let out = phyzome(dir).args(["edit", "p.json", arg]).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "{arg}");
        let v: Value = serde_json::from_slice(&out.stderr).unwrap();
        let message = v["error"].as_str().unwrap();
        assert_eq!(
            message.matches(name).count(),
            1,
            "{arg}: {message:?} names {name:?} other than exactly once"
        );
    }
}

/// A path about 5000 characters long that does not exist gives one short
/// line, not an error proportional to the path's own length.
#[test]
fn a_very_long_missing_at_path_gives_a_short_one_line_message() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    let long = "x".repeat(5000);
    let out = phyzome(dir)
        .args(["edit", "p.json", &format!("@{long}")])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = v["error"].as_str().unwrap();
    assert!(!message.contains('\n'), "{message:?}: more than one line");
    assert!(
        message.len() < 200,
        "{message:?}: {} bytes, not bounded well under the path's own 5000",
        message.len()
    );
}

/// A symbolic link to a valid JSON file, and a file with more than one hard
/// link, are each refused, and the message says so.
#[test]
fn a_symlink_and_a_hard_link_are_both_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("real.json"), EDIT_OP).unwrap();

    symlink(dir.join("real.json"), dir.join("link.json")).unwrap();
    let out = phyzome(dir)
        .args(["edit", "p.json", "@link.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = v["error"].as_str().unwrap();
    assert_eq!(
        message.matches("link.json").count(),
        1,
        "{message:?}: names link.json other than exactly once"
    );
    let (name, reason) = message.split_once(": ").unwrap();
    assert_eq!(name, "link.json");
    // A live symbolic link is refused on purpose and is named as a link,
    // not with the generic "not a regular file" wording that would also
    // be true of a directory and names neither (see `tests/json_arg_messages.rs`).
    assert_eq!(reason, "is a symbolic link");

    fs::hard_link(dir.join("real.json"), dir.join("hardlinked.json")).unwrap();
    let out = phyzome(dir)
        .args(["edit", "p.json", "@hardlinked.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = v["error"].as_str().unwrap();
    assert_eq!(
        message.matches("hardlinked.json").count(),
        1,
        "{message:?}: names hardlinked.json other than exactly once"
    );
    let (name, reason) = message.split_once(": ").unwrap();
    assert_eq!(name, "hardlinked.json");
    assert_eq!(reason, "expected a regular file with one link");
}

/// A file this process cannot read is refused with the operating system's
/// own reason (not the generic "expected a regular file" of a wrong type),
/// the path named exactly once, nothing written. Skipped, with a printed
/// line rather than a failure, if this process can read a `0o000` file
/// regardless, as a privileged user can.
#[test]
fn an_unreadable_file_is_refused_with_the_operating_systems_reason() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    let secret = dir.join("secret.json");
    fs::write(&secret, EDIT_OP).unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();

    if fs::File::open(&secret).is_ok() {
        println!(
            "an_unreadable_file_is_refused_with_the_operating_systems_reason: skipped, this \
             process can read a 0o000 file regardless (running as root?)"
        );
        return;
    }

    let before = snapshot_files(dir);
    let out = phyzome(dir)
        .args(["edit", "p.json", "@secret.json"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    let message = v["error"].as_str().unwrap();
    assert_eq!(
        message.matches("secret.json").count(),
        1,
        "{message:?}: names secret.json other than exactly once"
    );
    assert!(
        !message.contains("expected a regular file"),
        "{message:?}: should be the operating system's own reason, not the type refusal"
    );
    assert_eq!(snapshot_files(dir), before);
}

/// A file over the bound and standard input of the same length give the
/// same message, apart from which names the source.
#[test]
fn an_oversized_file_and_standard_input_give_the_same_message_apart_from_the_source() {
    const BOUND: usize = 128 * 1024;
    let two_over = format!("{EDIT_OP}{}", " ".repeat(BOUND - EDIT_OP.len() + 2));
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    let prefix = v(&["edit", "p.json"]);

    let via_stdin = run_route(dir, &prefix, &two_over, &[], Route::Stdin);
    let stdin_err: Value = serde_json::from_slice(&via_stdin.stderr).unwrap();
    let stdin_message = stdin_err["error"].as_str().unwrap();
    let (stdin_name, stdin_rest) = stdin_message.split_once(": ").unwrap();
    assert_eq!(stdin_name, "standard input");

    let via_file = run_route(dir, &prefix, &two_over, &[], Route::File);
    let file_err: Value = serde_json::from_slice(&via_file.stderr).unwrap();
    let file_message = file_err["error"].as_str().unwrap();
    let (file_name, file_rest) = file_message.split_once(": ").unwrap();
    assert_eq!(file_name, INPUT_CARRIER);

    assert_eq!(
        stdin_rest, file_rest,
        "messages differ beyond the source's own name: {stdin_message:?} vs {file_message:?}"
    );
}
