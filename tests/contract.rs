//! The 0.5 contract (`docs/contract.md`), pinned: the command forms, the
//! top-level keys and JSON types of every command's success output, the error
//! object and the exit status, compared with `tests/contract.snapshot.json`.
//!
//! Everything comes from data this test makes with the binary itself, so it
//! runs in any copy of the source. A deliberate change: run with
//! `PHYZOME_CONTRACT_UPDATE=1`, which rewrites the snapshot, and review the
//! diff. Every form `help` lists must have an invocation here, so a new
//! command cannot slip in unpinned.
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, fs, path::Path, process::Command};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

struct Run {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn run(dir: &Path, args: &[&str], extra: &[(&str, &str)]) -> Run {
    let mut c = Command::new(env!("CARGO_BIN_EXE_phyzome"));
    c.current_dir(dir)
        .env("HOME", dir.join("home"))
        .env("PHYZOME_CACHE_DIR", dir.join("cache"));
    for v in [
        "PHYZOME_CACHE",
        "PHYZOME_CACHE_LOG",
        "PHYZOME_CACHE_MAX_BYTES",
        "PHYZOME_METERS",
    ] {
        c.env_remove(v);
    }
    for (k, v) in extra {
        c.env(k, v);
    }
    let out = c.args(args).output().unwrap();
    Run {
        code: out.status.code(),
        stdout: out.stdout,
        stderr: out.stderr,
    }
}

fn one_json_line(bytes: &[u8], what: &str) -> Value {
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(
        text.ends_with('\n') && text.trim_end().lines().count() == 1,
        "{what}: not one line: {text:?}"
    );
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{what}: {e}: {text}"))
}

/// The top-level keys and their types.
fn shape(v: &Value) -> Value {
    let map: BTreeMap<&String, &str> = v
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, x)| (k, kind(x)))
        .collect();
    json!(map)
}

/// Every key at every depth, with its type: an object becomes an object of
/// its keys' shapes, an array `{"[]": shape of its elements}` (merged over
/// all elements), a scalar its JSON type. A key missing from some elements of
/// an array is marked optional with a trailing `?`; a key whose type differs
/// between elements gets the types joined with `|` (for example
/// `number|null`).
fn deep(v: &Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.iter().map(|(k, x)| (k.clone(), deep(x))).collect()),
        Value::Array(a) => {
            let merged = a.iter().map(deep).reduce(|x, y| merge(&x, &y));
            json!({"[]": merged.unwrap_or(json!("empty"))})
        }
        other => json!(kind(other)),
    }
}

fn merge(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) if !x.contains_key("[]") && !y.contains_key("[]") => {
            let mut out = Map::new();
            let base = |k: &str| k.trim_end_matches('?').to_string();
            let keys: std::collections::BTreeSet<String> =
                x.keys().chain(y.keys()).map(|k| base(k)).collect();
            for k in keys {
                let find =
                    |m: &Map<String, Value>| m.get(&k).or_else(|| m.get(&format!("{k}?"))).cloned();
                let optional = x.contains_key(&format!("{k}?")) || y.contains_key(&format!("{k}?"));
                match (find(x), find(y)) {
                    (Some(p), Some(q)) => {
                        out.insert(if optional { format!("{k}?") } else { k }, merge(&p, &q));
                    }
                    (Some(p), None) | (None, Some(p)) => {
                        out.insert(format!("{k}?"), p);
                    }
                    (None, None) => {}
                }
            }
            Value::Object(out)
        }
        (Value::Object(x), Value::Object(y)) => {
            json!({"[]": merge(&x["[]"], &y["[]"])})
        }
        (Value::String(x), Value::String(y)) if x == y => a.clone(),
        (Value::String(x), Value::String(y)) => {
            let mut parts: Vec<&str> = x.split('|').chain(y.split('|')).collect();
            parts.sort_unstable();
            parts.dedup();
            json!(parts.join("|"))
        }
        // An object or array in one element and a scalar in another.
        _ => json!(format!("{}|{}", short(a), short(b))),
    }
}

fn short(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Object(m) if m.contains_key("[]") => "array".into(),
        _ => "object".into(),
    }
}

/// Catalogs that describe the binary and grow with it: only their top-level
/// keys are pinned (docs/contract.md says so).
const CATALOGS: [&str; 3] = ["params", "musician", "schema"];

/// Every difference between two snapshots, as `path: committed -> now`.
fn differences(committed: &Value, now: &Value, path: &str, out: &mut Vec<String>) {
    match (committed, now) {
        (Value::Object(a), Value::Object(b)) => {
            for k in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
                let here = format!("{path}/{k}");
                match (a.get(k), b.get(k)) {
                    (Some(x), Some(y)) => differences(x, y, &here, out),
                    (Some(_), None) => out.push(format!("{here}: removed")),
                    (None, Some(_)) => out.push(format!("{here}: added")),
                    (None, None) => {}
                }
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                differences(x, y, &format!("{path}/{i}"), out);
            }
        }
        // A list that grew or shrank (the command list, the usage forms):
        // name each item that went or came, not the two whole lists.
        (Value::Array(a), Value::Array(b)) => {
            for x in a.iter().filter(|x| !b.contains(x)) {
                out.push(format!("{path}: removed {x}"));
            }
            for y in b.iter().filter(|y| !a.contains(y)) {
                out.push(format!("{path}: added {y}"));
            }
            if a.iter().all(|x| b.contains(x)) && b.iter().all(|y| a.contains(y)) {
                out.push(format!("{path}: {} items -> {}", a.len(), b.len()));
            }
        }
        (x, y) if x != y => out.push(format!("{path}: {x} -> {y}")),
        _ => {}
    }
}

/// (usage form, arguments). Order matters: later ones use earlier files.
fn invocations() -> Vec<(&'static str, Vec<String>)> {
    let masked = r#"[{"op":"lane","layer":"pad","lane":{"param":"tone","points":[{"beat":0,"value":0.4}]}},{"op":"set","layer":"pad","param":"tone","value":0.9}]"#;
    let piece = r#"{"title":"Contract","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"},{"id":"kick","voice":"thump"}]}"#;
    let notes = r#"[{"op":"pattern","pattern":{"layer":"pad","start":0,"end":4,"step":2,"chord":[57,60,64],"gate":1,"vel":70}},{"op":"pattern","pattern":{"layer":"kick","start":0,"end":4,"step":1,"key":33,"vel":100}}]"#;
    let s = |x: &str| x.to_string();
    let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        ("--version", v(&["--version"])),
        ("help", v(&["help"])),
        ("skill", v(&["skill"])),
        ("skill targets", v(&["skill", "targets"])),
        (
            "skill install AGENT|--dir DIR [--create-home] [--force] [--dry-run]",
            v(&["skill", "install", "--dir", "skills"]),
        ),
        (
            "skill uninstall AGENT|--dir DIR [--dry-run]",
            v(&["skill", "uninstall", "--dir", "skills"]),
        ),
        ("guide [TOPIC]", v(&["guide"])),
        ("guide [TOPIC]", v(&["guide", "contract"])),
        ("licences", v(&["licences"])),
        ("params", v(&["params"])),
        ("params --voice VOICE", v(&["params", "--voice", "pad"])),
        ("musician", v(&["musician"])),
        ("schema [NAME]", v(&["schema"])),
        ("schema [NAME]", v(&["schema", "new"])),
        ("schema edit OP", v(&["schema", "edit", "set"])),
        ("new FILE JSON", vec![s("new"), s("song.json"), s(piece)]),
        (
            "edit FILE JSON [--if-match HASH]",
            vec![s("edit"), s("song.json"), s(notes)],
        ),
        ("recipes [JSON]", v(&["recipes"])),
        ("recipes [JSON]", v(&["recipes", r#"{"id":"soft_anchor"}"#])),
        ("render FILE DIR", v(&["render", "song.json", "print"])),
        (
            "audio pitch SOURCE.wav",
            v(&["audio", "pitch", "print/mix.wav"]),
        ),
        (
            "audio slices SOURCE.wav",
            v(&["audio", "slices", "print/mix.wav"]),
        ),
        (
            "audio snap SOURCE.wav JSON",
            v(&[
                "audio",
                "snap",
                "print/mix.wav",
                r#"{"root":0,"scale":"major"}"#,
            ]),
        ),
        (
            "audio probe SOURCE.wav",
            v(&["audio", "probe", "print/mix.wav"]),
        ),
        (
            "audio import PROJECT.json SOURCE.wav",
            v(&["audio", "import", "song.json", "print/mix.wav"]),
        ),
        ("diagnose FILE [MIX.wav]", v(&["diagnose", "song.json"])),
        (
            "diagnose FILE [MIX.wav]",
            v(&["diagnose", "song.json", "print/mix.wav"]),
        ),
        (
            "suggest FILE JSON",
            v(&[
                "suggest",
                "song.json",
                r#"{"layer":"pad","from":0,"at":2,"range":[48,72]}"#,
            ]),
        ),
        (
            "preview FILE OUT.wav JSON",
            v(&[
                "preview",
                "song.json",
                "preview.wav",
                r#"{"layer":"pad","start":0,"end":1,"loops":1}"#,
            ]),
        ),
        (
            "audition FILE OUT.wav JSON",
            v(&["audition", "song.json", "a.wav", r#"{"start":0,"end":2}"#]),
        ),
        (
            "fit JSON",
            v(&["fit", r#"{"seconds":2,"markers":[{"id":"x","at":1}]}"#]),
        ),
        (
            "fit FILE JSON",
            v(&[
                "fit",
                "song.json",
                r#"{"seconds":2,"markers":[{"id":"x","at":1}]}"#,
            ]),
        ),
        ("cues FILE [JSON]", v(&["cues", "song.json"])),
        (
            "cues FILE [JSON]",
            v(&["cues", "song.json", r#"{"beats_per_bar":3}"#]),
        ),
        (
            "deliver FILE OUT.wav JSON",
            v(&["deliver", "song.json", "d.wav", r#"{"seconds":2}"#]),
        ),
        ("inspect FILE [--revision]", v(&["inspect", "song.json"])),
        ("summary FILE", v(&["summary", "song.json"])),
        ("watch FILE [--since CURSOR]", v(&["watch", "song.json"])),
        (
            "transport FILE prepare OUT.wav",
            v(&["transport", "song.json", "prepare", "cached.wav"]),
        ),
        (
            "transport FILE play|pause|position|seek RENDER_ID TOKEN TICK_US [FRAME]",
            v(&["transport", "song.json", "play", "RENDER_ID", "TOKEN", "0"]),
        ),
        ("levels FILE", v(&["levels", "song.json"])),
        (
            "inspect FILE [--revision]",
            v(&["inspect", "song.json", "--revision"]),
        ),
        (
            "diff FILE JSON",
            v(&[
                "diff",
                "song.json",
                r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
            ]),
        ),
        (
            "diff FILE JSON --revision",
            v(&[
                "diff",
                "song.json",
                r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
                "--revision",
            ]),
        ),
        (
            "take FILE save NAME [--if-match HASH]",
            v(&["take", "song.json", "save", "a"]),
        ),
        (
            "edit FILE JSON [--if-match HASH]",
            v(&[
                "edit",
                "song.json",
                r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
            ]),
        ),
        (
            "take FILE save NAME [--if-match HASH]",
            v(&["take", "song.json", "save", "b"]),
        ),
        ("take FILE list", v(&["take", "song.json", "list"])),
        ("undo FILE [--if-match HASH]", v(&["undo", "song.json"])),
        ("redo FILE [--if-match HASH]", v(&["redo", "song.json"])),
        (
            "take FILE restore NAME [--if-match HASH]",
            v(&["take", "song.json", "restore", "a"]),
        ),
        (
            "take FILE mix JSON [--if-match HASH]",
            v(&[
                "take",
                "song.json",
                "mix",
                r#"{"base":"a","layers":{"pad":"b"}}"#,
            ]),
        ),
        ("midi FILE MIDI", v(&["midi", "song.json", "song.mid"])),
        ("import MIDI FILE", v(&["import", "song.mid", "back.json"])),
        ("cache status|clear", v(&["cache", "status"])),
        ("cache status|clear", v(&["cache", "clear"])),
        // A print that falls to exact silence after its first window (a gain
        // lane to zero at beat 6, three seconds): the silent windows' levels
        // are null, so the snapshot pins them as `number|null`.
        (
            "new FILE JSON",
            vec![
                s("new"),
                s("quiet.json"),
                s(r#"{"title":"Quiet","bpm":120,"bars":6,"layers":[{"id":"pad","voice":"poly"}]}"#),
            ],
        ),
        (
            "edit FILE JSON [--if-match HASH]",
            vec![
                s("edit"),
                s("quiet.json"),
                s(
                    r#"[{"op":"insert","layer":"pad","note":{"beat":0,"len":2,"key":60,"vel":80}},{"op":"lane","layer":"pad","lane":{"param":"gain","points":[{"beat":0,"value":1,"curve":"hold"},{"beat":6,"value":0}]}}]"#,
                ),
            ],
        ),
        ("render FILE DIR", v(&["render", "quiet.json", "quiet"])),
        (
            "diagnose FILE [MIX.wav]",
            v(&["diagnose", "quiet.json", "quiet/mix.wav"]),
        ),
        // Three loud kicks on the same beats: the render needs a common trim,
        // so the snapshot pins `loudest_before_trim` and its number form.
        (
            "new FILE JSON",
            vec![
                s("new"),
                s("loud.json"),
                s(
                    r#"{"title":"Loud","bpm":120,"bars":1,"layers":[{"id":"a","voice":"thump","gain":2},{"id":"b","voice":"thump","gain":2},{"id":"c","voice":"thump","gain":2}]}"#,
                ),
            ],
        ),
        (
            "edit FILE JSON [--if-match HASH]",
            vec![
                s("edit"),
                s("loud.json"),
                s(
                    r#"[{"op":"pattern","pattern":{"layer":"a","start":0,"end":4,"step":1,"key":33,"vel":127}},{"op":"pattern","pattern":{"layer":"b","start":0,"end":4,"step":1,"key":33,"vel":127}},{"op":"pattern","pattern":{"layer":"c","start":0,"end":4,"step":1,"key":33,"vel":127}}]"#,
                ),
            ],
        ),
        ("render FILE DIR", v(&["render", "loud.json", "loud"])),
        // A soloed audition: `layer_peaks_dbfs` as an object.
        (
            "audition FILE OUT.wav JSON",
            v(&[
                "audition",
                "loud.json",
                "solo.wav",
                r#"{"start":0,"end":2,"solo":["a"]}"#,
            ]),
        ),
        // This loud print exceeds the default true-peak ceiling at unity.
        // Opt into limiting so the successful receipt still pins markers.
        (
            "deliver FILE OUT.wav JSON",
            v(&[
                "deliver",
                "loud.json",
                "marked.wav",
                r#"{"seconds":2,"limiter":true,"markers":[{"id":"x","at":0,"land":"note"}]}"#,
            ]),
        ),
        ("diff FILE JSON", v(&["diff", "song.json", masked])),
        (
            "edit FILE JSON [--if-match HASH]",
            v(&["edit", "song.json", masked]),
        ),
    ]
}

/// (usage form, arguments, isolated?): forms whose pinned behaviour is a
/// refusal rather than a success, because a development build must never
/// replace itself or reach the network. The test runs the isolated entries
/// (the `upgrade` ones) with an install address on a closed loopback port.
fn refusals() -> Vec<(&'static str, Vec<String>, bool)> {
    let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    vec![
        ("upgrade", v(&["upgrade"]), true),
        ("upgrade --check", v(&["upgrade", "--check"]), true),
        ("upgrade VERSION", v(&["upgrade", "9.9.9"]), true),
    ]
}

#[test]
fn watch_polls_once_and_distinguishes_undo_from_no_change() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let success = |args: &[&str]| {
        let r = run(dir, args, &[]);
        assert_eq!(r.code, Some(0), "{}", String::from_utf8_lossy(&r.stderr));
        assert!(r.stderr.is_empty());
        one_json_line(&r.stdout, args[0])
    };
    let piece = r#"{"title":"Poll","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#;
    success(&["new", "song.json", piece]);
    let initial = success(&["watch", "song.json"]);
    let cursor = initial["cursor"].as_str().unwrap();
    let poll = |since: &str| success(&["watch", "song.json", "--since", since]);
    assert_eq!(initial["command"], "watch");
    assert_eq!(initial["watch_version"], 1);
    assert_eq!(initial["resync"], true);
    assert_eq!(initial["events"], json!([]));
    assert_eq!(poll(&"f".repeat(64)), initial);

    let edit = r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#;
    let edited = success(&["edit", "song.json", edit]);
    success(&["undo", "song.json"]);
    let changes = poll(cursor);
    assert_eq!(changes["resync"], false);
    assert_eq!(changes["revision"], initial["revision"]);
    assert_ne!(changes["cursor"], initial["cursor"]);
    let events = &changes["events"];
    assert_eq!(
        events,
        &json!([
            {"command":"edit","affected_layers":["pad"],"cursor":events[0]["cursor"],
             "previous_revision":initial["revision"],"revision":edited["revision"]},
            {"command":"undo","affected_layers":["pad"],"cursor":changes["cursor"],
             "previous_revision":edited["revision"],"revision":initial["revision"]}
        ])
    );
    let middle = events[0]["cursor"].as_str().unwrap();
    assert_eq!(poll(middle)["events"], json!([events[1]]));
    let idle = poll(changes["cursor"].as_str().unwrap());
    assert_eq!(idle["resync"], false);
    assert_eq!(idle["events"], json!([]));
    assert_eq!(idle["cursor"], changes["cursor"]);

    for args in [
        &["watch", "song.json", "--since"][..],
        &["watch", "song.json", "--since", "bad"],
        &["watch", "song.json", "--from", cursor],
    ] {
        let r = run(dir, args, &[]);
        assert_eq!(r.code, Some(1));
        assert!(r.stdout.is_empty());
        assert_eq!(one_json_line(&r.stderr, "watch")["ok"], false);
    }
}

#[test]
fn the_contract_holds_and_matches_its_snapshot() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir_all(dir.join("home")).unwrap();
    fs::create_dir_all(dir.join("skills")).unwrap();
    fs::create_dir_all(dir.join("cache")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.join("cache"), fs::Permissions::from_mode(0o700)).unwrap();
    }

    // The forms, from the binary.
    let help = run(dir, &["help"], &[]);
    let help = one_json_line(&help.stdout, "help");
    let usage = help["usage"].as_str().unwrap();
    let forms: Vec<&str> = usage.trim_start_matches("phyzome ").split(" | ").collect();
    let calls = invocations();
    let refusals = refusals();
    let covered: std::collections::BTreeSet<&str> = calls
        .iter()
        .map(|(f, _)| *f)
        .chain(refusals.iter().map(|(f, _, _)| *f))
        .collect();
    for f in &forms {
        assert!(
            covered.contains(f),
            "usage form {f:?} has no invocation in tests/contract.rs"
        );
    }
    for f in &covered {
        assert!(forms.contains(f), "{f:?} is not a usage form any more");
    }

    let mut outputs = Map::new();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    let mut prepared = Value::Null;
    for (form, args) in &calls {
        let argv: Vec<&str> = args
            .iter()
            .map(|arg| match arg.as_str() {
                "RENDER_ID" => prepared["render_id"].as_str().unwrap(),
                "TOKEN" => prepared["token"].as_str().unwrap(),
                other => other,
            })
            .collect();
        let r = run(dir, &argv, &[]);
        if *form == "transport FILE prepare OUT.wav" {
            prepared = one_json_line(&r.stdout, form);
        }
        let label = format!(
            "{form} :: {}",
            args[..args.len().min(3)]
                .join(" ")
                .chars()
                .take(60)
                .collect::<String>()
        );
        assert_eq!(
            r.code,
            Some(0),
            "{label}: {}",
            String::from_utf8_lossy(&r.stderr)
        );
        assert!(
            r.stderr.is_empty(),
            "{label}: stderr {:?}",
            String::from_utf8_lossy(&r.stderr)
        );
        let entry = if matches!(args[0].as_str(), "skill" | "licences") && args.len() == 1
            || args[0] == "guide" && args.len() == 2
        {
            let text = String::from_utf8(r.stdout).unwrap();
            assert!(
                text.starts_with('#') || text.starts_with("---\n"),
                "{label}: Markdown"
            );
            json!({"exit": 0, "stdout": "markdown"})
        } else if *form == "diff FILE JSON --revision" {
            let text = String::from_utf8(r.stdout).unwrap();
            assert!(
                text.len() == 65
                    && text.ends_with('\n')
                    && text[..64]
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "{label}: not 64 lowercase hex digits and a newline: {text:?}"
            );
            json!({"exit": 0, "stdout": "text"})
        } else {
            let v = one_json_line(&r.stdout, &label);
            if args[0] == "inspect" && args.len() == 2 {
                // The exception: exactly the project, format version 1.
                assert_eq!(v["version"], json!(1), "{label}");
                assert_eq!(
                    fs::read(dir.join(&args[1]))
                        .ok()
                        .map(|b| serde_json::from_slice::<Value>(&b).unwrap()),
                    Some(v.clone())
                );
            } else {
                assert_eq!(v["ok"], json!(true), "{label}");
                assert!(v["command"].is_string(), "{label}");
                assert_eq!(v["version"], json!(VERSION), "{label}");
            }
            let keys = if CATALOGS.contains(&args[0].as_str()) {
                shape(&v)
            } else {
                deep(&v)
            };
            json!({"exit": 0, "stdout": "json", "keys": keys})
        };
        // The form and every argument but file names and JSON: distinct for
        // each invocation, which the assertion keeps true.
        let words: Vec<&str> = args
            .iter()
            .map(String::as_str)
            .filter(|a| !a.ends_with(".json") && !a.starts_with('{') && !a.starts_with('['))
            .collect();
        let nth = *seen.entry(*form).and_modify(|n| *n += 1).or_insert(0);
        let key = format!("{form} | {} | #{nth}", words.join(" "));
        assert!(
            outputs.insert(key.clone(), entry).is_none(),
            "two invocations share the label {key:?}"
        );
    }

    // The forms pinned as refusals. Each isolated one (`upgrade`) gets an
    // install address on a loopback port that was closed just before it
    // runs, the installer's skill step off (`PHYZOME_INSTALL_SKILL=0`), and
    // no proxy for that address, so a request is refused on this machine and
    // never leaves it. Another process could take the port in the moment
    // between closing it and the command running; the address is still
    // loopback. The home directory is already a temporary one (`run`). The
    // build under test is hashed before and after, so a run that replaced it
    // fails the test.
    let binary = Path::new(env!("CARGO_BIN_EXE_phyzome"));
    let digest_before = blake3::hash(&fs::read(binary).unwrap());
    for (form, args, isolated) in &refusals {
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let install_base = format!("http://127.0.0.1:{port}");
        let extra: Vec<(&str, &str)> = if *isolated {
            vec![
                ("PHYZOME_INSTALL_BASE", install_base.as_str()),
                ("PHYZOME_INSTALL_SKILL", "0"),
                ("NO_PROXY", "127.0.0.1"),
                ("no_proxy", "127.0.0.1"),
            ]
        } else {
            vec![]
        };
        let r = run(dir, &argv, &extra);
        let label = format!("{form} :: {}", args.join(" "));
        assert_eq!(r.code, Some(1), "{label}");
        assert!(r.stdout.is_empty(), "{label}: stdout");
        let v = one_json_line(&r.stderr, &label);
        assert_eq!(v["ok"], json!(false), "{label}");
        assert_eq!(v["version"], json!(VERSION), "{label}");
        assert!(v["error"].is_string(), "{label}");
        assert!(
            v.get("usage").is_none(),
            "{label}: a usage key means no dispatch arm refused it"
        );
        let words: Vec<&str> = args
            .iter()
            .map(String::as_str)
            .filter(|a| !a.ends_with(".json") && !a.starts_with('{') && !a.starts_with('['))
            .collect();
        let nth = *seen.entry(*form).and_modify(|n| *n += 1).or_insert(0);
        let key = format!("{form} | {} | #{nth}", words.join(" "));
        assert!(
            outputs
                .insert(
                    key.clone(),
                    json!({"exit": 1, "stderr": "json", "keys": shape(&v)})
                )
                .is_none(),
            "two invocations share the label {key:?}"
        );
    }
    let digest_after = blake3::hash(&fs::read(binary).unwrap());
    assert_eq!(
        digest_before, digest_after,
        "the build under test was replaced while the refusals ran"
    );

    // Opt-in stderr lines carry the version too.
    let r = run(
        dir,
        &["render", "song.json", "print2"],
        &[("PHYZOME_METERS", "1"), ("PHYZOME_CACHE_LOG", "1")],
    );
    assert_eq!(r.code, Some(0));
    let text = String::from_utf8(r.stderr).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{text}");
    for l in &lines {
        assert_eq!(l["version"], json!(VERSION), "{l}");
    }
    let stderr_lines =
        json!({"PHYZOME_METERS": shape(&lines[0]), "PHYZOME_CACHE_LOG": shape(&lines[1])});

    // Errors: one object on stderr, exit 1, nothing on stdout.
    let mut errors = Map::new();
    let failing: Vec<(&str, Vec<&str>)> = vec![
        ("no command", vec![]),
        ("unknown command", vec!["frobnicate"]),
        ("wrong arguments", vec!["render", "song.json"]),
        ("help with an argument", vec!["help", "x"]),
        ("a refused request", vec!["new", "song.json", "{}"]),
        ("a missing file", vec!["inspect", "missing.json"]),
        ("an unknown topic", vec!["guide", "missing"]),
        ("an unknown schema name", vec!["schema", "missing"]),
        (
            "a skill target without a home",
            vec!["skill", "install", "claude"],
        ),
    ];
    for (label, argv) in failing {
        let r = run(dir, &argv, &[]);
        assert_eq!(r.code, Some(1), "{label}");
        assert!(r.stdout.is_empty(), "{label}: stdout");
        let v = one_json_line(&r.stderr, label);
        assert_eq!(v["ok"], json!(false), "{label}");
        assert_eq!(v["version"], json!(VERSION), "{label}");
        assert!(v["error"].is_string(), "{label}");
        let usage_error = matches!(
            label,
            "no command" | "unknown command" | "wrong arguments" | "help with an argument"
        );
        if usage_error {
            // The pointer to the instructions, for an agent that guessed.
            assert!(
                v["help"].as_str().unwrap().contains("phyzome skill"),
                "{label}"
            );
            assert!(
                v["error"].as_str().unwrap().contains("phyzome skill"),
                "{label}"
            );
            assert_eq!(v["usage"], json!(usage), "{label}");
        }
        errors.insert(label.into(), json!({"exit": 1, "keys": shape(&v)}));
    }
    // The help pointer in every spelling.
    for spelling in ["help", "--help", "-h"] {
        let r = run(dir, &[spelling], &[]);
        assert_eq!(r.code, Some(0));
        let v = one_json_line(&r.stdout, spelling);
        assert!(
            v["help"]
                .as_str()
                .unwrap()
                .contains("`phyzome skill`, which prints the full working instructions")
        );
    }

    let snapshot = json!({
        "version_line": "0.6",
        "commands": help["commands"],
        "usage_forms": forms,
        "outputs": outputs,
        "stderr_lines": stderr_lines,
        "errors": errors,
    });
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contract.snapshot.json");
    let pretty = serde_json::to_string_pretty(&snapshot).unwrap() + "\n";
    if std::env::var("PHYZOME_CONTRACT_UPDATE").is_ok_and(|v| v == "1") {
        fs::write(&path, &pretty).unwrap();
        eprintln!("wrote {}", path.display());
        return;
    }
    let committed: Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap_or_default()).unwrap_or(Value::Null);
    let mut diff = vec![];
    differences(&committed, &snapshot, "", &mut diff);
    if !diff.is_empty() {
        let fresh = path.with_extension("new.json");
        let _ = fs::write(&fresh, &pretty);
        panic!(
            "the contract changed ({} differences; PHYZOME_CONTRACT_UPDATE=1 accepts a deliberate change, then review the diff of {}):\n{}",
            diff.len(),
            path.display(),
            diff.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
        );
    }
}

/// The comparison catches each kind of change the contract forbids: shown
/// by mutating a copy of the committed snapshot.
#[test]
fn the_snapshot_comparison_catches_every_kind_of_change() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contract.snapshot.json");
    let committed: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    let diff = |mutated: &Value| {
        let mut out = vec![];
        differences(&committed, mutated, "", &mut out);
        out
    };
    assert!(diff(&committed).is_empty());
    // Find the render output's entry.
    let render = committed["outputs"]
        .as_object()
        .unwrap()
        .keys()
        .find(|k| k.starts_with("render FILE DIR"))
        .unwrap()
        .clone();
    let mut removed = committed.clone();
    removed["outputs"][&render]["keys"]
        .as_object_mut()
        .unwrap()
        .remove("mix");
    assert!(
        diff(&removed)
            .iter()
            .any(|d| d.ends_with("/keys/mix: removed")),
        "{:?}",
        diff(&removed)
    );
    let mut retyped = committed.clone();
    retyped["outputs"][&render]["keys"]["frames"] = json!("string");
    assert!(
        diff(&retyped)
            .iter()
            .any(|d| d.contains("/keys/frames: \"number\" -> \"string\""))
    );
    let mut nested = committed.clone();
    nested["outputs"][&render]["keys"]["stems"]["[]"]
        .as_object_mut()
        .unwrap()
        .remove("file");
    assert!(
        diff(&nested)
            .iter()
            .any(|d| d.ends_with("/stems/[]/file: removed"))
    );
    let mut renamed = committed.clone();
    let commands = renamed["commands"].as_array_mut().unwrap();
    let i = commands.iter().position(|c| c == "render").unwrap();
    commands[i] = json!("print");
    assert!(
        diff(&renamed)
            .iter()
            .any(|d| d.contains("\"render\" -> \"print\""))
    );
    let mut exit = committed.clone();
    let first_error = exit["errors"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    exit["errors"][&first_error]["exit"] = json!(2);
    assert!(diff(&exit).iter().any(|d| d.ends_with("/exit: 1 -> 2")));
    let mut dropped = committed.clone();
    dropped["commands"]
        .as_array_mut()
        .unwrap()
        .retain(|c| c != "render");
    assert_eq!(diff(&dropped), ["/commands: removed \"render\""]);
    let mut added = committed.clone();
    added["outputs"][&render]["keys"]["extra"] = json!("number");
    assert!(
        diff(&added)
            .iter()
            .any(|d| d.ends_with("/keys/extra: added"))
    );
}
