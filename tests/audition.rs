//! `audition` through the real CLI: any range of the print, with solo and
//! mute, is the same frames as `render`'s mix and stems, byte for byte.
mod common;

use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

const BPM: f64 = 113.7;

/// The test ensemble's seven layers, three notes each in two beats, at a tempo
/// whose beat is not a whole number of frames.
fn score(dir: &Path) {
    let mut p = common::project("ensemble");
    p.beats = 2.;
    p.bpm = BPM;
    for layer in &mut p.layers {
        layer.notes.truncate(3);
        for (i, note) in layer.notes.iter_mut().enumerate() {
            note.beat = i as f64 * 0.5 + 0.0371;
            note.len = 0.4;
        }
        layer.automation.clear();
    }
    fs::write(dir.join("p"), serde_json::to_vec(&p).unwrap()).unwrap();
}

fn ids() -> Vec<String> {
    ["kick", "bass", "snare", "hat", "pad", "pluck", "lead"]
        .map(String::from)
        .to_vec()
}

fn run(dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Result<(Value, Vec<u8>), Value> {
    let mut cmd = common::phyzome(dir);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.args(args).output().unwrap();
    if out.status.success() {
        Ok((serde_json::from_slice(&out.stdout).unwrap(), out.stderr))
    } else {
        assert!(out.stdout.is_empty());
        Err(serde_json::from_slice(&out.stderr).unwrap())
    }
}

fn audition(dir: &Path, env: &[(&str, &str)], out: &str, req: &Value) -> (Value, Vec<u8>) {
    let (report, stderr) = run(dir, env, &["audition", "p", out, &req.to_string()])
        .unwrap_or_else(|e| panic!("{req}: {e}"));
    (report, stderr)
}

/// The sample data of a 48 kHz stereo 24-bit PCM WAV, parsed here.
fn data(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    let u16_at = |i: usize| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    assert_eq!((u16_at(20), u16_at(22), u32_at(24)), (1, 2, 48_000));
    assert_eq!((u16_at(32), u16_at(34)), (6, 24));
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(u32_at(40) as usize, bytes.len() - 44);
    assert_eq!(u32_at(4) as usize, bytes.len() - 8);
    bytes[44..].to_vec()
}

fn words(data: &[u8]) -> Vec<i32> {
    data.chunks(3)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8 >> 8)
        .collect()
}

fn bytes(words: &[i32]) -> Vec<u8> {
    let mut out = vec![];
    for w in words {
        assert!((-(1 << 23)..1 << 23).contains(w));
        out.extend_from_slice(&w.to_le_bytes()[..3]);
    }
    out
}

/// The renderer's rounding of a beat position to a frame, written out again.
fn frame(beats: f64) -> usize {
    (beats * (60. * 48_000. / BPM)).round() as usize
}

struct Print {
    mix: Vec<u8>,
    stems: BTreeMap<String, Vec<u8>>,
}

fn print(dir: &Path, name: &str) -> Print {
    run(dir, &[], &["render", "p", name]).unwrap();
    Print {
        mix: data(&dir.join(name).join("mix.wav")),
        stems: ids()
            .into_iter()
            .map(|id| {
                let wav = data(&dir.join(name).join(format!("stems/{id}.wav")));
                (id, wav)
            })
            .collect(),
    }
}

impl Print {
    /// The integer sum of the selected stems over frames `[start, end)`.
    fn sum(&self, layers: &[&str], start: usize, end: usize) -> Vec<u8> {
        let mut total = vec![0i32; (end - start) * 2];
        for id in layers {
            let stem = words(&self.stems[*id][start * 6..end * 6]);
            for (t, w) in total.iter_mut().zip(stem) {
                *t += w;
            }
        }
        bytes(&total)
    }
}

#[test]
fn every_range_and_selection_is_the_printed_frames() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let printed = print(dir, "print");
    let total = printed.mix.len() / 6;
    assert_eq!(total, frame(2.) + 4 * 48_000);
    let all = ids();
    let cases = [
        (json!({}), 0, total),
        (json!({"start": 0, "end": 0.5}), 0, frame(0.5)),
        (
            json!({"start": 0.3333, "end": 1.7777}),
            frame(0.3333),
            frame(1.7777),
        ),
        (json!({"start": 1.25}), frame(1.25), total),
        (json!({"start": 2}), frame(2.), total),
        (json!({"end": 2}), 0, frame(2.)),
        (json!({"start": 0.9, "end": 1.0}), frame(0.9), frame(1.)),
        (json!({"start": 1.999, "end": 2}), frame(1.999), frame(2.)),
    ];
    for (i, (req, start, end)) in cases.into_iter().enumerate() {
        let name = format!("a{i}.wav");
        let (report, stderr) = audition(dir, &[], &name, &req);
        assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
        assert_eq!(report["ok"], true);
        assert_eq!(report["command"], "audition");
        assert_eq!(
            (
                &report["start_frame"],
                &report["end_frame"],
                &report["frames"]
            ),
            (&json!(start), &json!(end), &json!(end - start)),
            "{req}"
        );
        assert_eq!(report["seconds"], json!((end - start) as f64 / 48_000.));
        assert_eq!(report["print_frames"], total);
        assert_eq!(report["includes_tail"], end > frame(2.));
        assert_eq!(report["common_trim_db"], 0.);
        assert_eq!(report["layers"], json!(all));
        assert_eq!(report["synthesized"], json!([]));
        assert_eq!(report["reused"], json!(all));
        assert_eq!(
            report["end"].as_f64(),
            req.get("end").and_then(Value::as_f64)
        );
        let got = data(&dir.join(&name));
        assert!(
            got == printed.mix[start * 6..end * 6],
            "{req}: not the printed frames"
        );
    }

    let selections = [
        (json!({"solo": ["bass"]}), vec!["bass"]),
        (
            json!({"solo": all}),
            all.iter().map(String::as_str).collect(),
        ),
        (
            json!({"mute": ["kick", "hat"], "start": 0.5, "end": 1.5}),
            vec!["bass", "snare", "pad", "pluck", "lead"],
        ),
        (
            json!({"solo": ["lead", "pad"], "start": 1}),
            vec!["pad", "lead"],
        ),
        (
            json!({"solo": ["kick", "bass", "pad"], "mute": ["snare"], "end": 0.75}),
            vec!["kick", "bass", "pad"],
        ),
    ];
    for (i, (req, layers)) in selections.into_iter().enumerate() {
        let name = format!("s{i}.wav");
        let (report, _) = audition(dir, &[], &name, &req);
        assert_eq!(report["layers"], json!(layers));
        let start = report["start_frame"].as_u64().unwrap() as usize;
        let end = report["end_frame"].as_u64().unwrap() as usize;
        let got = data(&dir.join(&name));
        assert!(got == printed.sum(&layers, start, end), "{req}");
        if layers.len() == 1 {
            assert!(got == printed.stems[layers[0]][start * 6..end * 6]);
        }
        if layers.len() == all.len() {
            assert!(got == printed.mix[start * 6..end * 6]);
        }
    }
}

#[test]
fn cache_modes_and_edits_keep_the_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let req = json!({"start": 0.5, "end": 1.5, "mute": ["pluck"]});
    // Cold: every layer synthesized, and the log is the only stderr line.
    let (cold, stderr) = audition(dir, &[("PHYZOME_CACHE_LOG", "1")], "cold.wav", &req);
    assert_eq!(
        cold["synthesized"],
        json!(ids()),
        "muted layers still count"
    );
    assert_eq!(cold["reused"], json!([]));
    let log: Value = serde_json::from_slice(&stderr).unwrap();
    assert_eq!(log["phyzome_cache"]["synthesized"], json!(ids()));
    let cold_bytes = fs::read(dir.join("cold.wav")).unwrap();
    let printed = print(dir, "print");
    let (start, end) = (frame(0.5), frame(1.5));
    let layers = ["kick", "bass", "snare", "hat", "pad", "lead"];
    assert!(data(&dir.join("cold.wav")) == printed.sum(&layers, start, end));

    for (i, env) in [
        vec![],
        vec![("PHYZOME_CACHE", "off")],
        vec![("PHYZOME_CACHE", "verify")],
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("m{i}.wav");
        let (report, stderr) = audition(dir, &env, &name, &req);
        assert!(stderr.is_empty());
        assert_eq!(fs::read(dir.join(&name)).unwrap(), cold_bytes, "{env:?}");
        let off = env.first().is_some_and(|e| e.1 == "off");
        assert_eq!(
            report["synthesized"],
            json!(if off { ids() } else { vec![] })
        );
    }

    // Only the edited layer is synthesized; the result is a fresh print's.
    let gain = json!({"op":"set","layer":"bass","param":"gain","value":0.5}).to_string();
    run(dir, &[], &["edit", "p", &gain]).unwrap();
    let (edited, _) = audition(dir, &[], "edited.wav", &req);
    assert_eq!(edited["synthesized"], json!(["bass"]));
    assert_eq!(edited["reused"].as_array().unwrap().len(), 6);
    let reprinted = print(dir, "reprint");
    assert!(data(&dir.join("edited.wav")) == reprinted.sum(&layers, start, end));
    assert!(data(&dir.join("edited.wav")) != data(&dir.join("cold.wav")));

    // A layer muted in the score is silent, as in the print, and selectable.
    let mute = json!({"op":"set","layer":"pad","param":"mute","value":true}).to_string();
    run(dir, &[], &["edit", "p", &mute]).unwrap();
    let (muted, _) = audition(dir, &[], "pad.wav", &json!({"solo": ["pad"]}));
    assert_eq!(muted["silent"], json!(["pad"]));
    assert_eq!(muted["layers"], json!(["pad"]));
    assert!(data(&dir.join("pad.wav")).iter().all(|&b| b == 0));
}

#[test]
fn refusals_write_nothing_and_leave_the_project_alone() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    // A journal to protect, and an export to stay out of.
    let gain = json!({"op":"set","layer":"bass","param":"gain","value":0.5}).to_string();
    run(dir, &[], &["edit", "p", &gain]).unwrap();
    run(dir, &[], &["render", "p", "print"]).unwrap();
    fs::write(dir.join("taken.wav"), b"keep").unwrap();
    fs::write(dir.join(".journal.wav.phyzome-undo"), b"{}").unwrap();
    let snapshot = || {
        let mut files = BTreeMap::new();
        for root in [
            dir.to_path_buf(),
            dir.join("print"),
            dir.join("print/stems"),
        ] {
            for entry in fs::read_dir(&root).unwrap() {
                let path = entry.unwrap().path();
                if path.is_file() {
                    files.insert(path.clone(), fs::read(&path).unwrap());
                }
            }
        }
        let cache: Vec<_> = fs::read_dir(dir.join(".phyzome-cache"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        (files, cache.len())
    };
    let before = snapshot();
    let ok = json!({"start": 0, "end": 1}).to_string();
    let long = json!({"solo": ["x".repeat(70_000)]}).to_string();
    let cases: Vec<(&str, String, &str)> = vec![
        ("taken.wav", ok.clone(), "already exists"),
        ("out.WAV", ok.clone(), "new .wav file"),
        ("out.txt", ok.clone(), "new .wav file"),
        ("out", ok.clone(), "new .wav file"),
        ("print/x.wav", ok.clone(), "inside an export"),
        ("print/stems/x.wav", ok.clone(), "inside an export"),
        ("missing/x.wav", ok.clone(), "output parent"),
        ("journal.wav", ok.clone(), "undo file already exists"),
        (
            "p.wav",
            r#"{"start":-1,"end":1}"#.into(),
            "expected 0 <= start",
        ),
        (
            "p.wav",
            r#"{"start":1,"end":0.5}"#.into(),
            "expected 0 <= start",
        ),
        (
            "p.wav",
            r#"{"start":1,"end":1}"#.into(),
            "expected 0 <= start",
        ),
        ("p.wav", r#"{"end":2.5}"#.into(), "expected 0 <= start"),
        ("p.wav", r#"{"start":3}"#.into(), "expected 0 <= start"),
        (
            "p.wav",
            r#"{"start":1e999}"#.into(),
            "invalid audition request",
        ),
        (
            "p.wav",
            r#"{"end":null}"#.into(),
            "invalid audition request",
        ),
        (
            "p.wav",
            r#"{"start":0,"end":1e-9}"#.into(),
            "shorter than one frame",
        ),
        (
            "p.wav",
            r#"{"solo":["nope"]}"#.into(),
            "unknown layer \"nope\"",
        ),
        (
            "p.wav",
            r#"{"mute":["bass","bass"]}"#.into(),
            "listed twice",
        ),
        (
            "p.wav",
            r#"{"solo":["bass"],"mute":["bass"]}"#.into(),
            "both solo and mute",
        ),
        ("p.wav", r#"{"solo":[]}"#.into(), "no layer"),
        ("p.wav", json!({"mute": ids()}).to_string(), "no layer"),
        ("p.wav", r#"{"from":0}"#.into(), "unknown field"),
        ("p.wav", r#"{"start":0,"gain":2}"#.into(), "unknown field"),
        ("p.wav", "[]".into(), "invalid audition request"),
        ("p.wav", "".into(), "invalid audition request"),
        ("p.wav", long, "exceeds 64 KiB"),
    ];
    for (out, req, why) in &cases {
        let err = run(dir, &[], &["audition", "p", out, req]).unwrap_err();
        let text = err["error"].as_str().unwrap();
        assert!(text.contains(why), "{out} {req}: {text}");
        assert_eq!(err["ok"], false);
        assert_eq!(snapshot(), before, "{out} {req} wrote something");
    }
    let err = run(dir, &[], &["audition", "nothing.json", "n.wav", "{}"]).unwrap_err();
    assert!(err["error"].as_str().unwrap().contains("nothing.json"));
    assert_eq!(snapshot(), before);
    // Undo still finds the journal of the edit above.
    let (undone, _) = run(dir, &[], &["undo", "p"]).unwrap();
    assert_eq!(undone["changed"], true);
}

#[test]
fn the_command_is_discoverable() {
    let temp = tempfile::tempdir().unwrap();
    let (help, _) = run(temp.path(), &[], &["--help"]).unwrap();
    assert!(
        help["usage"]
            .as_str()
            .unwrap()
            .contains("audition FILE OUT.wav JSON")
    );
    let (musician, _) = run(temp.path(), &[], &["musician"]).unwrap();
    assert_eq!(musician["audition"]["usage"], "audition FILE OUT.wav JSON");
    // The catalog's example is a valid request.
    score(temp.path());
    let example = musician["audition"]["example"].clone();
    let shortened = json!({"start": 0, "end": 1, "mute": example["mute"]});
    audition(temp.path(), &[], "example.wav", &shortened);
}

/// Four bass layers: `a` and `b` in phase, `c` and `e` the same note half a
/// period of 110 Hz later, so in the print they nearly cancel. Leaving `c`
/// and `e` out sums `a` and `b` past 24-bit full scale.
fn cancelling(dir: &Path) {
    let half = 0.5 / 110. * 2.; // beats at 120 BPM
    let layer = |id: &str, beat: f64| {
        json!({"id": id, "voice": "bass", "gain": 2, "pan": -0.5, "tone": 0, "space": 0,
               "mute": false, "automation": [{"beat": 0, "value": 0}],
               "notes": [{"beat": beat, "len": 3, "key": 45, "vel": 127}]})
    };
    let p = json!({"version": 1, "title": "Cancel", "bpm": 120, "beats": 4, "seed": 1,
        "layers": [layer("a", 0.), layer("b", 0.), layer("c", half), layer("e", half)]});
    fs::write(dir.join("cancel.json"), p.to_string()).unwrap();
}

#[test]
fn a_selection_beyond_full_scale_is_refused_through_the_cli() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    cancelling(dir);
    let mute = json!({"mute": ["c", "e"]}).to_string();
    let err = run(dir, &[], &["audition", "cancel.json", "loud.wav", &mute]).unwrap_err();
    let text = err["error"].as_str().unwrap();
    assert!(text.contains("beyond 24-bit full scale"), "{text}");
    assert!(text.contains("Refusing rather than clipping"), "{text}");
    assert!(!dir.join("loud.wav").exists());
    // The whole mix needs no trim, and each layer alone fits.
    let ok = |out: &str, req: Value| {
        run(
            dir,
            &[],
            &["audition", "cancel.json", out, &req.to_string()],
        )
        .unwrap_or_else(|e| panic!("{req}: {e}"))
        .0
    };
    assert_eq!(ok("whole.wav", json!({}))["common_trim_db"], 0.);
    ok("a.wav", json!({"solo": ["a"]}));
    // The same selection where the sum fits: the tail, after the notes.
    ok("tail.wav", json!({"start": 4, "mute": ["c", "e"]}));
}

fn digest(path: &Path) -> String {
    blake3::hash(&fs::read(path).unwrap()).to_hex().to_string()
}

#[test]
fn aligned_takes_start_at_the_same_beat_and_only_pad_the_end() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let range = json!({"start":0.5,"end":1.5});
    let slow = digest(&dir.join("p"));
    run(dir, &[], &["take", "p", "save", "slow"]).unwrap();
    audition(dir, &[], "slow.wav", &range);
    run(dir, &[], &["edit", "p", r#"{"op":"tempo","bpm":144}"#]).unwrap();
    let fast = digest(&dir.join("p"));
    assert_ne!(slow, fast);
    run(dir, &[], &["take", "p", "save", "fast"]).unwrap();
    audition(dir, &[], "fast.wav", &range);

    let frames = frame(1.5) - frame(0.5);
    let mut takes = [("slow", slow, frames), ("fast", fast.clone(), 20_000)];
    for out in ["forward", "reverse"] {
        let mut req = range.clone();
        req["compare"] = json!([takes[0].0, takes[1].0]);
        req["aligned"] = json!(true);
        req["match"] = json!(false);
        let (report, _) = audition(dir, &[], out, &req);
        assert_eq!(report["frames"], frames);
        let versions = report["versions"].as_array().unwrap();
        assert_eq!(versions.len(), 2);
        for ((v, (name, revision, n)), file) in versions.iter().zip(&takes).zip(["A.wav", "B.wav"])
        {
            let path = dir.join(out).join(file);
            let mut expected = data(&dir.join(format!("{name}.wav")));
            assert_eq!(expected.len(), n * 6);
            assert!(expected.iter().any(|&b| b != 0));
            expected.resize(frames * 6, 0);
            assert!(
                data(&path) == expected,
                "{out}/{file} differs from {name} plus silence"
            );
            assert_eq!(v["version"], *name);
            assert_eq!(v["revision"], revision.as_str());
            assert_eq!(v["frames"], *n);
            assert_eq!(v["padding_frames"], frames - n);
            assert_eq!(v["wav_start_frame"], 0);
            assert!(Path::new(v["file"].as_str().unwrap()).ends_with(file));
            assert_eq!(v["render_id"], digest(&path));
        }
        assert_eq!(digest(&dir.join("p")), fast);
        takes.reverse();
    }
}

#[test]
fn aligned_identical_takes_keep_the_requested_names() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let revision = digest(&dir.join("p"));
    for name in ["first", "second"] {
        run(dir, &[], &["take", "p", "save", name]).unwrap();
    }
    let req = json!({"aligned":true,"compare":["second","first"],"match":false,"end":1});
    let (report, _) = audition(dir, &[], "pair", &req);
    let render_id = digest(&dir.join("pair/A.wav"));
    assert_eq!(digest(&dir.join("pair/B.wav")), render_id);
    for (i, name) in ["second", "first"].into_iter().enumerate() {
        let v = &report["versions"][i];
        assert_eq!(v["version"], name);
        assert_eq!(v["revision"], revision);
        assert_eq!(v["render_id"], render_id);
        assert_eq!(v["padding_frames"], 0);
    }
}

#[test]
fn invalid_aligned_requests_never_create_or_reuse_a_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    run(dir, &[], &["take", "p", "save", "saved"]).unwrap();
    let req = json!({"aligned":true,"compare":["saved","@current"],"match":false});
    let mut gap = req.clone();
    gap["gap_seconds"] = json!(0.5);
    let taken = dir.join("taken");
    fs::create_dir(&taken).unwrap();
    fs::write(taken.join("keep"), b"original").unwrap();
    for (out, request) in [
        ("gap", gap),
        ("missing", json!({"aligned":true})),
        ("taken", req),
    ] {
        let err = run(dir, &[], &["audition", "p", out, &request.to_string()]).unwrap_err();
        assert_eq!(err["ok"], false);
        if out != "taken" {
            assert!(!dir.join(out).exists());
        }
    }
    assert_eq!(fs::read_dir(&taken).unwrap().count(), 1);
    assert_eq!(fs::read(taken.join("keep")).unwrap(), b"original");
}

#[test]
fn audition_solo_and_mute_preserve_revision_and_history_but_edit_mute_is_reversible() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let project = dir.join("p");
    let original = digest(&project);
    let edit = r#"{"op":"set","layer":"bass","param":"mute","value":true}"#;
    run(dir, &[], &["edit", "p", edit]).unwrap();
    let edited = digest(&project);
    assert_ne!(edited, original);
    let solo = json!({"solo":["bass"],"end":1});
    audition(dir, &[], "edited.wav", &solo);
    assert!(data(&dir.join("edited.wav")).iter().all(|&b| b == 0));
    run(dir, &[], &["undo", "p"]).unwrap();
    assert_eq!(digest(&project), original);

    // Audition while a redo is pending: neither selection may consume history.
    let history = || [".p.phyzome-undo", ".p.phyzome-redo"].map(|f| fs::read(dir.join(f)).ok());
    let before = history();
    assert!(before[1].is_some());
    for (file, req) in [
        ("solo.wav", solo),
        ("mute.wav", json!({"mute":["bass"],"end":1})),
    ] {
        let (report, _) = audition(dir, &[], file, &req);
        assert_eq!(report["source_version"], "@current");
        assert_eq!(report["revision"], original);
        assert_eq!(report["render_id"], digest(&dir.join(file)));
        assert_eq!(digest(&project), original);
        assert_eq!(history(), before);
    }
    assert!(data(&dir.join("solo.wav")).iter().any(|&b| b != 0));
    run(dir, &[], &["redo", "p"]).unwrap();
    assert_eq!(digest(&project), edited);
}
