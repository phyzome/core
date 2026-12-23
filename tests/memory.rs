mod common;

use midly::{Smf, TrackEventKind};
use phyzome::{memory::Memory, midi, model::Project};
use serde_json::{Value, json};
use std::fs;

fn fixture() -> Value {
    json!({"version":1,"title":"Return","seed":9,"beats":8,"bpm":90,"layers":[
        {"id":"bed","voice":"poly","gain":0.2,"pan":0,"tone":0.4,"space":0.1,
         "mute":false,"automation":[],"notes":[
            {"beat":0,"len":8,"key":50,"vel":72},{"beat":0,"len":8,"key":57,"vel":66}]},
        {"id":"line","voice":"velvet","gain":0.2,"pan":0,"tone":0.4,"space":0,
         "mute":false,"automation":[],"notes":[
            {"beat":0.5,"len":0.5,"key":69,"vel":80},{"beat":1.5,"len":0.5,"key":64,"vel":72},
            {"beat":2.5,"len":0.5,"key":66,"vel":76}]}
    ]})
}

struct Take(tempfile::TempDir);

impl Take {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("p"), fixture().to_string()).unwrap();
        Self(dir)
    }
    fn run(&self, args: &[&str], ok: bool) -> Value {
        let out = common::phyzome(self.0.path()).args(args).output().unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
    }
    fn edit(&self, ops: Value) -> Value {
        self.run(&["edit", "p", &ops.to_string()], true)
    }
    fn score(&self) -> Value {
        self.run(&["inspect", "p"], true)
    }
    fn bytes(&self) -> (Vec<u8>, Option<Vec<u8>>) {
        (
            fs::read(self.0.path().join("p")).unwrap(),
            fs::read(self.0.path().join(".p.phyzome-undo")).ok(),
        )
    }
    fn reject(&self, op: Value) -> String {
        let bytes = self.bytes();
        let err = self.run(&["edit", "p", &op.to_string()], false);
        assert_eq!(self.bytes(), bytes);
        err["error"].as_str().unwrap().into()
    }
}

fn capture() -> Value {
    json!({"op":"capture","id":"echo","layer":"line","start":0,"end":4})
}

#[cfg(target_os = "linux")]
fn allocation_error(t: &Take, kib: &str, args: &[&str], expected: &str) {
    let before = t.bytes();
    let out = std::process::Command::new("sh")
        .current_dir(t.0.path())
        .env("PHYZOME_CACHE", "off")
        .args([
            "-c",
            r#"ulimit -v "$1" && shift && exec "$@""#,
            "limited",
            kib,
            env!("CARGO_BIN_EXE_phyzome"),
        ])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert!(
        error["error"].as_str().unwrap().contains(expected),
        "{error}"
    );
    assert_eq!(t.bytes(), before);
}

#[cfg(target_os = "linux")]
#[test]
fn import_file_buffer_failure_is_recoverable() {
    let t = Take::new();
    fs::File::create(t.0.path().join("large.wav"))
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    allocation_error(
        &t,
        "65536",
        &["audio", "import", "p", "large.wav"],
        "cannot allocate file buffer",
    );
    assert!(!t.0.path().join("p.audio").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn import_pcm_and_reload_sample_failures_are_recoverable() {
    use std::io::Write;
    let t = Take::new();
    let dir = t.0.path();
    // Sparse 48 kHz mono silence: 8 MiB input, 32 MiB stereo samples,
    // then another 32 MiB for serialization. No resampling allocation.
    let len = 8_u32 << 20;
    let mut wav = fs::File::create(dir.join("silence.wav")).unwrap();
    wav.write_all(b"RIFF").unwrap();
    wav.write_all(&(36 + len).to_le_bytes()).unwrap();
    wav.write_all(b"WAVEfmt \x10\0\0\0\x01\0\x01\0").unwrap();
    wav.write_all(&48000_u32.to_le_bytes()).unwrap();
    wav.write_all(&96000_u32.to_le_bytes()).unwrap();
    wav.write_all(b"\x02\0\x10\0data").unwrap();
    wav.write_all(&len.to_le_bytes()).unwrap();
    wav.set_len(u64::from(len) + 44).unwrap();
    drop(wav);

    let import = ["audio", "import", "p", "silence.wav"];
    allocation_error(&t, "65536", &import, "cannot allocate converted PCM");
    assert!(!dir.join("p.audio").exists());
    let info = t.run(&import, true);
    assert_eq!(info["frames"], len / 2);
    let mut project = fixture();
    project["layers"][0]["voice"] = json!("audio");
    project["layers"][0]["notes"] = json!([]);
    project["layers"][0]["clips"] = json!([{
        "source":info["source"], "converted":info["converted"], "start":0, "to":1
    }]);
    fs::write(dir.join("p"), project.to_string()).unwrap();
    let edit = json!({"op":"set","layer":"bed","param":"gain","value":0.5}).to_string();
    let args = ["edit", "p", &edit];
    allocation_error(&t, "32768", &args, "cannot allocate converted samples");
    assert_eq!(t.run(&args, true)["changed"], true);
}

#[test]
fn discoverable_examples_work_and_removal_restores_absence() {
    let t = Take::new();
    let catalog = t.run(&["musician"], true);
    assert_eq!(catalog["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(catalog["pattern"]["op"], "pattern");
    let ops = catalog["memory"]["examples"].as_array().unwrap();
    t.edit(json!(&ops[..5]));
    let p = t.score();
    assert_eq!(
        p["memory"]["preferences"]["references"],
        json!(["Night Study", "First Light"])
    );
    assert_eq!(p["memory"]["sections"][0]["id"], "call");
    assert_eq!(p["layers"][1]["notes"][3]["vel"], 74);
    t.edit(json!(&ops[5..]));
    assert!(t.score().get("memory").is_none());
    t.run(&["undo", "p"], true);
    assert_eq!(p, t.score());
    t.run(&["undo", "p"], true);
    assert_eq!(t.bytes().0, fixture().to_string().as_bytes());
}

#[test]
fn repeat_preserves_rests_snapshot_and_bounds_and_is_guarded() {
    let t = Take::new();
    let base = t.bytes();
    let batch = json!([capture(),
        {"op":"remove","layer":"line","index":0},
        {"op":"replay","id":"echo","layer":"line","start":4,"transpose":-12,"velocity_delta":4,"omit":[1]}
    ]).to_string();
    let plan = t.run(&["diff", "p", &batch], true);
    assert_eq!(t.bytes(), base);
    let apply = [
        "edit",
        "p",
        &batch,
        "--if-match",
        plan["revision"].as_str().unwrap(),
    ];
    let done = t.run(&apply, true);
    let edited = t.bytes();
    assert!(
        t.run(&apply, false)["error"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    assert_eq!(t.bytes(), edited);
    let p = t.score();
    assert_eq!(p["memory"]["motifs"][0]["beats"], 4.);
    assert_eq!(
        p["memory"]["motifs"][0]["notes"].as_array().unwrap().len(),
        3
    );
    assert_eq!(
        &p["layers"][1]["notes"].as_array().unwrap()[2..],
        [
            json!({"beat":4.5,"len":0.5,"key":57,"vel":84}),
            json!({"beat":6.5,"len":0.5,"key":54,"vel":80})
        ]
    );
    t.reject(json!({"op":"replay","id":"echo","layer":"line","start":4}));
    let replace = json!({"op":"replay","id":"echo","layer":"line","start":4,"replace":true});
    t.edit(replace.clone());
    assert_eq!(t.score()["layers"][1]["notes"][4]["beat"], 6.5);
    assert_eq!(t.edit(replace)["changed"], false);
    t.run(&["undo", "p"], true);
    t.run(
        &[
            "undo",
            "p",
            "--if-match",
            done["revision"].as_str().unwrap(),
        ],
        true,
    );
    assert_eq!(t.bytes().0, base.0);
    t.run(&apply, true);
    assert_eq!(t.bytes().0, edited.0);
}

#[test]
fn layer_lock_blocks_settings_notes_and_every_generated_write() {
    let t = Take::new();
    let lock = json!({"op":"lock","lock":{"id":"keep","kind":"layer","layer":"line"}});
    t.edit(json!([capture(),
        {"op":"performance","layer":"line","performance":{"stable":true}},
        {"op":"lane","layer":"line","lane":{"param":"tone","points":[{"beat":0,"value":0.1}]}},
        {"op":"gesture","layer":"line","gesture":{"id":"turn","links":[{"param":"pan","from":0,"to":1}],"points":[{"beat":0,"value":0.5}]}},
        lock]));
    for op in [
        json!({"op":"set","layer":"line","param":"mute","value":true}),
        json!({"op":"set","layer":"line","param":"tone","value":0.3}),
        json!({"op":"automation","layer":"line","points":[{"beat":1,"value":1}]}),
        json!({"op":"clear_performance","layer":"line"}),
        json!({"op":"remove_gesture","layer":"line","id":"turn"}),
        json!({"op":"remove_lane","layer":"line","param":"tone"}),
        json!({"op":"velocity","layer":"line","start":0,"end":4,"delta":-6}),
        json!({"op":"replay","id":"echo","layer":"line","start":4}),
        json!({"op":"pattern","pattern":{"layer":"line","start":4,"end":8,"step":1,"held":"bed"}}),
        json!({"op":"tempo","bpm":120}),
    ] {
        assert!(t.reject(op).contains("lock keep"));
    }
    t.reject(json!({"op":"lock","lock":{"id":"keep","kind":"notes","layer":"bed"}}));
    let unlock = json!({"op":"unlock","id":"keep"});
    let remove = json!({"op":"remove","layer":"line","index":0});
    t.reject(json!([remove, unlock]));
    t.reject(json!([unlock, lock, remove]));
    t.edit(json!([unlock, remove]));
    assert_eq!(t.score()["layers"][1]["notes"].as_array().unwrap().len(), 2);
    t.run(&["undo", "p"], true);
    t.reject(remove);
}

#[test]
fn window_protection_is_bidirectional_and_includes_empty_gaps() {
    let t = Take::new();
    t.edit(json!([
        {"op":"lock","lock":{"id":"hold","kind":"harmony","layer":"bed","start":3,"end":4}},
        {"op":"lock","lock":{"id":"rest","kind":"notes","layer":"line","start":1,"end":1.5}}
    ]));
    for op in [
        json!({"op":"remove","layer":"bed","index":0}),
        json!({"op":"modify","layer":"bed","index":0,"note":{"beat":0,"len":8,"key":62,"vel":72}}),
        json!({"op":"modify","layer":"bed","index":0,"note":{"beat":0,"len":2,"key":50,"vel":72}}),
        json!({"op":"performance","layer":"bed","performance":{"legato":true}}),
        json!({"op":"insert","layer":"line","note":{"beat":0,"len":1.25,"key":80,"vel":70}}),
        json!({"op":"modify","layer":"line","index":0,"note":{"beat":0.5,"len":0.75,"key":69,"vel":80}}),
        json!({"op":"pattern","pattern":{"layer":"line","start":1,"end":1.5,"step":0.5,"key":82}}),
        json!({"op":"tempo","bpm":100}),
    ] {
        assert!(t.reject(op).contains("lock"));
    }
    t.edit(json!([
        {"op":"velocity","layer":"bed","start":0,"end":1,"delta":1},
        {"op":"velocity","layer":"line","start":0,"end":3,"delta":1},
        {"op":"set","layer":"line","param":"pan","value":0.1},
        {"op":"lock","lock":{"id":"hold_all","kind":"time","start":4,"end":8}}
    ]));
    t.reject(json!({"op":"velocity","layer":"bed","start":0,"end":1,"delta":-1}));
    t.reject(
        json!({"op":"lane","layer":"line","lane":{"param":"pan","points":[{"beat":0,"value":-1}]}}),
    );
    t.edit(json!({"op":"modify","layer":"line","index":2,"note":{"beat":2.5,"len":1.5,"key":66,"vel":80}}));
}

#[test]
fn guarded_pattern_capture_and_rest_can_share_one_batch() {
    let t = Take::new();
    let bed = t.score()["layers"][0].clone();
    let batch = json!([
        {"op":"lock","lock":{"kind":"layer","id":"foundation","layer":"bed"}},
        {"op":"lock","lock":{"kind":"notes","id":"pause","layer":"line","start":7,"end":8}},
        {"op":"pattern","pattern":{"layer":"line","held":"bed","start":4,"end":7,"step":1,"gate":0.5}},
        {"op":"capture","id":"answer","layer":"line","start":4,"end":8}
    ]);
    t.edit(batch);
    let score = t.score();
    assert_eq!(score["layers"][0], bed);
    let motif = &score["memory"]["motifs"][0];
    assert_eq!(motif["beats"], 4.);
    let notes = motif["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 3);
    assert_eq!(notes[2]["beat"], 2.);
    assert_eq!(notes[2]["len"], 0.5);
    let replacement = json!({"op":"replay","layer":"line","id":"answer","start":4,"replace":true});
    assert_eq!(t.edit(replacement)["changed"], false);
    t.reject(json!({"op":"replay","layer":"bed","id":"answer","start":4,"replace":true}));
}

#[test]
fn triplet_replay_and_recapture_touch_both_edges_of_a_locked_rest_even_after_midi() {
    let t = Take::new();
    let left = 8. / 3.;
    let right = 3.666666666666667;
    t.edit(json!([
        {"op":"remove","layer":"line","index":2},
        {"op":"remove","layer":"line","index":1},
        {"op":"remove","layer":"line","index":0},
        {"op":"pattern","pattern":{"layer":"line","key":65,"start":0,"end":2./3.,"step":1./3.,"gate":1}},
        {"op":"capture","id":"pair","layer":"line","start":0,"end":2./3.},
        {"op":"lock","lock":{"kind":"notes","id":"rest","layer":"line","start":left,"end":right}},
        {"op":"replay","id":"pair","layer":"line","start":2},
        {"op":"pattern","pattern":{"layer":"line","key":67,"start":11./3.,"end":4,"step":1./3.,"gate":1}}
    ]));
    t.run(&["midi", "p", "triplets.mid"], true);
    t.run(&["import", "triplets.mid", "copy"], true);
    for file in ["p", "copy"] {
        let ops = json!([
            {"op":"capture","id":"returning","layer":"line","start":2,"end":left},
            {"op":"capture","id":"answer","layer":"line","start":right,"end":4},
            {"op":"replay","id":"pair","layer":"line","start":2,"replace":true}
        ]);
        t.run(&["edit", file, &ops.to_string()], true);
        let score = t.run(&["inspect", file], true);
        let motifs = &score["memory"]["motifs"];
        assert_eq!(motifs[1]["notes"].as_array().unwrap().len(), 2);
        assert_eq!(motifs[2]["notes"][0]["beat"], 0.);
        assert_eq!(score["layers"][1]["notes"].as_array().unwrap().len(), 5);
        // Both would be invisible to comparisons made in rounded MIDI ticks.
        for beat in [left - 0.25 + 1e-10, right - 1e-10] {
            let op = json!({"op":"insert","layer":"line","note":{"beat":beat,"len":0.25,"key":77,"vel":70}});
            let error = t.run(&["edit", file, &op.to_string()], false);
            assert!(error["error"].as_str().unwrap().contains("lock rest"));
        }
    }
    for (start, end) in [(2. + 1e-10, left), (2., left - 1e-10)] {
        let err =
            t.reject(json!({"op":"capture","id":"cut","layer":"line","start":start,"end":end}));
        assert!(err.contains("crosses"), "{err}");
    }
    for start in [2. - 1e-10, 2. + 1e-10] {
        let err = t
            .reject(json!({"op":"replay","id":"pair","layer":"line","start":start,"replace":true}));
        assert!(err.contains("crosses"), "{err}");
    }
    let mut p: Project = serde_json::from_value(t.score()).unwrap();
    p.memory.as_mut().unwrap().motifs[0].notes[1].len += 1e-10;
    assert!(p.validate().unwrap_err().contains("crosses end of motif"));
}

#[test]
fn bad_capture_replay_and_metadata_are_atomic() {
    let t = Take::new();
    for op in [
        json!({"op":"capture","id":"open","layer":"bed","start":2,"end":4}),
        json!({"op":"capture","id":"empty","layer":"line","start":4,"end":8}),
        json!({"op":"capture","id":"cut","layer":"line","start":0,"end":0.75}),
        capture(),
        json!({"op":"replay","id":"echo","layer":"bed","start":4,"replace":true}),
        json!({"op":"replay","id":"echo","layer":"line","start":4.1}),
        json!({"op":"replay","id":"echo","layer":"line","start":4,"transpose":64}),
        json!({"op":"replay","id":"echo","layer":"line","start":4,"velocity_delta":-80}),
        json!({"op":"replay","id":"echo","layer":"line","start":4,"omit":[1,1]}),
        json!({"op":"replay","id":"echo","layer":"line","start":4,"omit":[0,1,2]}),
        json!({"op":"replay","id":"echo","layer":"line","start":4,"bogus":1}),
        json!({"op":"section","section":{"id":"x","start":4,"end":4}}),
        json!({"op":"section","section":["x",0,4]}),
        json!({"op":"lock","lock":{"id":"x","kind":"notes","layer":"missing"}}),
        json!({"op":"lock","lock":{"id":"x","kind":"layer","layer":"bed","start":0,"end":4}}),
        json!({"op":"lock","lock":{"id":"x","kind":"time","start":0}}),
        json!({"op":"lock","lock":{"id":"x","kind":{"layer":null},"layer":"line"}}),
        json!({"op":"preferences","preferences":{"prefer":["sparse"],"avoid":["sparse"]}}),
        json!({"op":"preferences","preferences":{"references":["","Night Study"]}}),
        json!({"op":"reset_preferences","locks":[]}),
        json!({"op":"pattern","pattern":["line",0,4]}),
    ] {
        t.reject(json!([capture(), op]));
    }
    assert!(t.bytes().1.is_none());
}

#[test]
fn patch_recall_keeps_inert_templates_but_never_resurrects_events() {
    let t = Take::new();
    t.edit(json!([capture(),
        {"op":"preferences","preferences":{"references":["Night Study","First Light"]}},
        {"op":"lock","lock":{"id":"safe","kind":"layer","layer":"line"}}
    ]));
    let mut p: Project = serde_json::from_value(t.score()).unwrap();
    let bytes = midi::encode(&p).unwrap();
    p.saved_by = None; // not in MIDI
    assert_eq!(midi::decode(&bytes).unwrap(), p);
    let mut smf = Smf::parse(&bytes).unwrap();
    smf.tracks[2].retain(|e| !matches!(e.kind, TrackEventKind::Midi { .. }));
    let mut modified = vec![];
    smf.write_std(&mut modified).unwrap();
    let decoded = midi::decode(&modified).unwrap();
    assert!(decoded.layers[1].notes.is_empty());
    assert_eq!(decoded.memory, p.memory);
    let field = b"\"layer\":\"line\"";
    let index = modified
        .windows(field.len())
        .position(|v| v == field)
        .unwrap();
    modified[index + 9] = b'z';
    assert!(midi::decode(&modified).is_err());
}

#[test]
fn canonical_absence_and_strict_public_model_bounds() {
    let mut p: Project = serde_json::from_value(fixture()).unwrap();
    let plain = midi::encode(&p).unwrap();
    p.memory = Some(Memory::default());
    assert_eq!(plain, midi::encode(&p).unwrap());
    assert!(json!(p).get("memory").is_none());
    let mut v = fixture();
    v["memory"] = json!({"locks":[],"sections":[]});
    assert!(
        serde_json::from_value::<Project>(v.clone())
            .unwrap()
            .memory
            .is_none()
    );
    for invalid in [
        Value::Null,
        json!([]),
        json!({"preferences":null}),
        json!({"motifs":[["x",4,[]]]}),
    ] {
        v["memory"] = invalid;
        assert!(serde_json::from_value::<Project>(v.clone()).is_err());
    }
    let t = Take::new();
    t.edit(json!([capture(),{"op":"section","section":{"id":"x","start":0,"end":4}}]));
    let mut p: Project = serde_json::from_value(t.score()).unwrap();
    p.memory.as_mut().unwrap().sections[0].start = f64::NAN;
    assert!(midi::encode(&p).is_err());
    let m = p.memory.as_mut().unwrap();
    m.sections.clear();
    let n = m.motifs[0].notes[0];
    m.motifs[0].notes = vec![n; 257];
    assert!(p.validate().unwrap_err().contains("256"));
}
