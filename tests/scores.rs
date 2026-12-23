//! The test scores in tests/scores (its README says what each is for): how
//! each is made, what they cover, and each rendered. Every file is what the
//! binary writes from the `new` request and edits in `recipes` below, and two
//! are pinned by digest in tests/cli.rs.
//! Audio hashes are not pinned: the bytes of a render hold for one build on
//! one machine (docs/contract.md), so this checks what holds everywhere.
//!
//! A debug build synthesizes about twenty times slower than a release build,
//! so the renders run in a release build (`cargo test --release`) and in a
//! debug build only with PHYZOME_SCORE_RENDER=1, as tests/guide.rs does for
//! its rendering examples. The structural checks run in both.
mod common;

use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

/// Each test score and the frames its print has (score plus the 4 s tail).
const SCORES: [(&str, u64); 5] = [
    ("ensemble", 576_000),
    ("analog", 672_000),
    ("motion", 422_400),
    ("hot", 384_000),
    ("memory", 704_000),
];

fn run(dir: &Path, args: &[&str], cache_off: bool) -> Result<Value, Value> {
    let mut cmd = common::phyzome(dir);
    if cache_off {
        cmd.env("PHYZOME_CACHE", "off");
    }
    let out = cmd.args(args).output().unwrap();
    if out.status.success() {
        Ok(serde_json::from_slice(&out.stdout).unwrap())
    } else {
        Err(serde_json::from_slice(&out.stderr).unwrap())
    }
}

fn ok(dir: &Path, args: &[&str], cache_off: bool) -> Value {
    run(dir, args, cache_off).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

fn json(name: &str) -> Value {
    serde_json::from_slice(&fs::read(common::score_path(name)).unwrap()).unwrap()
}

/// The 24-bit stereo words of a PHYZOME WAV (44-byte header).
fn words(path: &Path) -> Vec<i32> {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(&bytes[36..40], b"data");
    let (words, rest) = bytes[44..].as_chunks::<3>();
    assert!(rest.is_empty());
    words
        .iter()
        .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
        .collect()
}

/// One edit op that inserts a note.
fn note(layer: &str, beat: f64, len: f64, key: u8, vel: u8) -> Value {
    json!({"op":"insert","layer":layer,"note":{"beat":beat,"len":len,"key":key,"vel":vel}})
}

/// One `set` op.
fn set(layer: &str, param: &str, value: Value) -> Value {
    json!({"op":"set","layer":layer,"param":param,"value":value})
}

/// A CC1 lane whose values survive MIDI exactly: each is k/127.
fn cc1(layer: &str, points: &[(f64, u8)]) -> Value {
    let points: Vec<Value> = points
        .iter()
        .map(|&(beat, k)| json!({"beat":beat,"value":f64::from(k) / 127.}))
        .collect();
    json!({"op":"automation","layer":layer,"points":points})
}

fn lane(layer: &str, param: &str, points: Value) -> Value {
    json!({"op":"lane","layer":layer,"lane":{"param":param,"points":points}})
}

/// How each test score is made: its `new` request and the edits that follow.
fn recipes() -> Vec<(&'static str, Value, Vec<Value>)> {
    let named = |voices: &[&str]| -> Vec<Value> {
        voices.iter().map(|v| json!({"id":v,"voice":v})).collect()
    };
    let mut out = vec![];

    // The seven original voices, four bars of C, A minor, F and G; the lead
    // enters in bar 3, leaving bars 1 and 2 free for written parts. Gains sit
    // about 3 dB under the per-voice defaults: squeezed into two beats with
    // every layer on the same notes, as several tests do, the mix needs no
    // common trim. Every note and CC1 point lies on a MIDI tick.
    let voices = ["kick", "bass", "snare", "hat", "pad", "pluck", "lead"];
    let new = json!({"title":"Test ensemble","bpm":120,"bars":4,"seed":11,"layers":named(&voices)});
    let gains = [0.6, 0.42, 0.5, 0.52, 0.45, 0.43, 0.52];
    let mut ops: Vec<Value> = voices
        .iter()
        .zip(gains)
        .map(|(v, g)| set(v, "gain", json!(g)))
        .collect();
    ops.extend([
        set("hat", "pan", json!(0.2)),
        set("pluck", "pan", json!(-0.25)),
        set("lead", "pan", json!(0.1)),
    ]);
    let roots = [48u8, 45, 41, 43];
    let triads = [[60u8, 64, 67], [57, 60, 64], [53, 57, 60], [55, 59, 62]];
    for bar in 0..4 {
        let t = bar as f64 * 4.;
        let (root, triad) = (roots[bar], triads[bar]);
        ops.extend([
            note("kick", t, 0.25, 36, 112),
            note("kick", t + 1.5, 0.25, 36, 84),
            note("kick", t + 2., 0.25, 36, 104),
        ]);
        ops.extend([
            note("snare", t + 1., 0.25, 38, 96),
            note("snare", t + 3., 0.25, 38, 100),
        ]);
        for i in 0..8 {
            let vel = if i % 2 == 0 { 72 } else { 48 };
            ops.push(note("hat", t + i as f64 * 0.5, 0.125, 42, vel));
        }
        ops.extend([
            note("bass", t, 0.75, root - 12, 100),
            note("bass", t + 1.5, 0.5, root - 12, 80),
            note("bass", t + 2.5, 1.25, root - 5, 90),
        ]);
        for (i, &k) in triad.iter().enumerate() {
            ops.push(note("pad", t, 3.75, k, 70 - 4 * i as u8));
        }
        for i in 0..8 {
            let vel = 76 - (i % 3) as u8 * 6;
            ops.push(note(
                "pluck",
                t + i as f64 * 0.5,
                0.375,
                triad[i % 3] + 12,
                vel,
            ));
        }
    }
    for (beat, len, key, vel) in [
        (8., 1., 76, 88),
        (9.5, 0.5, 74, 80),
        (10., 1., 72, 84),
        (11.5, 1.5, 72, 86),
        (13., 1., 69, 82),
        (14., 0.5, 71, 78),
        (14.5, 0.75, 72, 84),
        (15.25, 0.75, 74, 90),
    ] {
        ops.push(note("lead", beat, len, key, vel));
    }
    ops.extend([
        cc1("kick", &[(0., 64), (16., 64)]),
        cc1("bass", &[(0., 40), (8., 90), (16., 50)]),
        cc1("snare", &[(0., 70), (16., 80)]),
        cc1("hat", &[(0., 30), (4., 100), (8., 30), (12., 100)]),
        cc1("pad", &[(0., 20), (6., 110), (12., 40), (16., 90)]),
        cc1("pluck", &[(0., 90), (16., 30)]),
        cc1("lead", &[(0., 50), (10., 100), (14., 60)]),
    ]);
    out.push(("ensemble", new, ops));

    // The three analogue-style synths and the three newer drum voices, with
    // their patches written out, a width and a bass mono cutoff. Plain render
    // path; every note and CC1 point lies on a MIDI tick.
    let voices = ["poly", "round", "velvet", "thump", "rim", "tick"];
    let new = json!({"title":"Test analog and kit voices","bpm":96,"bars":4,"seed":23,"layers":named(&voices)});
    let mut ops = vec![
        set("poly", "lfo_hz", json!(0.12)),
        set("poly", "detune_cents", json!(9)),
        set("poly", "pan", json!(-0.2)),
        set("round", "drive", json!(0.35)),
        set("round", "width", json!(0)),
        set("velvet", "thickness", json!(0.6)),
        set("velvet", "pwm", json!(0.4)),
        set("velvet", "width", json!(1.25)),
        set("velvet", "bass_mono_hz", json!(170)),
        set("thump", "decay_ms", json!(320)),
        set("thump", "tune_semitones", json!(-2)),
        set("rim", "noise", json!(0.12)),
        set("rim", "bass_mono_hz", json!(150)),
        set("tick", "noise", json!(0.2)),
        set("tick", "pan", json!(0.15)),
    ];
    // D minor, C, B-flat, A.
    let chords = [
        [50u8, 57, 62, 65],
        [48, 55, 60, 64],
        [46, 53, 58, 62],
        [45, 52, 57, 61],
    ];
    for (bar, chord) in chords.iter().enumerate() {
        let t = bar as f64 * 4.;
        for (i, &k) in chord.iter().enumerate() {
            ops.push(note("poly", t, 1.75, k, 72 - 3 * i as u8));
        }
        for (i, &k) in chord[1..].iter().enumerate() {
            ops.push(note("poly", t + 2., 1.75, k, 64 - 3 * i as u8));
        }
        ops.extend([
            note("round", t, 1., chord[0] - 12, 100),
            note("round", t + 1.5, 0.5, chord[0] - 12, 84),
            note("round", t + 2.5, 1., chord[0] - 5, 92),
            note("velvet", t + 0.5, 0.75, chord[3] + 12, 80),
            note("velvet", t + 2.5, 1.25, chord[2] + 12, 76),
            note("thump", t, 0.25, 36, 116),
            note("thump", t + 2.5, 0.25, 36, 96),
            note("rim", t + 1., 0.25, 37, 92),
            note("rim", t + 3., 0.25, 37, 98),
            note("rim", t + 3.5, 0.25, 37, 60),
        ]);
        for i in 0..8 {
            let vel = if i % 2 == 1 { 70 } else { 54 };
            ops.push(note("tick", t + i as f64 * 0.5, 0.125, 44, vel));
        }
    }
    ops.extend([
        cc1("poly", &[(0., 40), (8., 100), (16., 60)]),
        cc1("round", &[(0., 64), (16., 64)]),
        cc1("velvet", &[(0., 30), (12., 110)]),
        cc1("thump", &[(0., 64), (16., 64)]),
        cc1("rim", &[(0., 50), (16., 70)]),
        cc1("tick", &[(0., 80), (8., 40), (16., 80)]),
    ]);
    out.push(("analog", new, ops));

    // The performance render path: performance options, lanes on held synth
    // controls, a gesture with links, and lanes on every per-layer insert
    // (EQ, compressor, color) and send (delay, room, chorus).
    let new = json!({"title":"Test performance path","bpm":100,"bars":2,"seed":5,
        "layers":named(&["poly", "round", "velvet", "pluck"])});
    let mut ops = vec![];
    for (beat, keys) in [(0., [57u8, 60, 64]), (4., [55, 59, 62])] {
        for (k, vel) in keys.into_iter().zip([76, 72, 70]) {
            ops.push(note("poly", beat, 3.5, k, vel));
        }
    }
    for (beat, len, key, vel) in [
        (0., 1., 45, 100),
        (1., 1., 47, 90),
        (2., 2., 48, 96),
        (4., 1., 43, 100),
        (5., 2.5, 50, 92),
    ] {
        ops.push(note("round", beat, len, key, vel));
    }
    for (beat, len, key, vel) in [(0.5, 1.5, 76, 84), (2., 1., 79, 80), (4.5, 3., 74, 86)] {
        ops.push(note("velvet", beat, len, key, vel));
    }
    for i in 0..16 {
        let vel = 80 - (i % 4) as u8 * 5;
        ops.push(note(
            "pluck",
            i as f64 * 0.5,
            0.25,
            [69, 72, 76, 79][i % 4],
            vel,
        ));
    }
    ops.extend([
        json!({"op":"performance","layer":"poly","performance":{"filter_octaves":2.5,"filter_decay_ms":400,"filter_sustain":0.3,"stack":0.6,"stable":true}}),
        json!({"op":"performance","layer":"round","performance":{"legato":true,"glide_ms":80,"sustain":0.7,"decay_ms":500}}),
        json!({"op":"performance","layer":"velvet","performance":{"drift":0.4,"scoop":0.5}}),
        lane("poly", "cutoff_hz", json!([{"beat":0,"value":600,"curve":"smooth"},{"beat":8,"value":3200}])),
        lane("poly", "resonance", json!([{"beat":0,"value":0.2},{"beat":8,"value":0.6}])),
        lane("round", "drive", json!([{"beat":0,"value":0.2,"curve":"hold"},{"beat":4,"value":0.6}])),
        json!({"op":"gesture","layer":"velvet","gesture":{"id":"swell",
            "points":[{"beat":0,"value":0,"curve":"bezier","c1":0.2,"c2":0.8},{"beat":8,"value":1}],
            "links":[{"param":"tone","from":0.3,"to":0.7},{"param":"pwm","from":0.2,"to":0.6}]}}),
        lane("pluck", "eq_db", json!([{"beat":0,"value":-6},{"beat":8,"value":6}])),
        lane("pluck", "eq_hz", json!([{"beat":0,"value":2500}])),
        lane("pluck", "comp_mix", json!([{"beat":0,"value":0.8}])),
        lane("pluck", "threshold_db", json!([{"beat":0,"value":-30}])),
        lane("pluck", "ratio", json!([{"beat":0,"value":4}])),
        lane("pluck", "color", json!([{"beat":0,"value":0},{"beat":8,"value":0.7}])),
        lane("pluck", "delay_send", json!([{"beat":0,"value":0.4}])),
        lane("pluck", "delay_ms", json!([{"beat":0,"value":450}])),
        lane("pluck", "room_send", json!([{"beat":0,"value":0.1},{"beat":8,"value":0.6}])),
        lane("velvet", "chorus_send", json!([{"beat":0,"value":0.5}])),
        lane("round", "comp_mix", json!([{"beat":0,"value":0.5}])),
    ]);
    out.push(("motion", new, ops));

    // Three layers at gains whose sum would clip, so the print takes a
    // common trim.
    let loud = |v: &str| json!({"id":v,"voice":v,"gain":2});
    let new = json!({"title":"Test common trim","bpm":120,"bars":2,"seed":3,
        "layers":(["kick", "bass", "pad"].map(loud))});
    let mut ops: Vec<Value> = (0..8)
        .map(|b| note("kick", b as f64, 0.25, 36, 127))
        .collect();
    ops.extend((0..8).map(|b| note("bass", b as f64, 0.75, 36, 127)));
    ops.extend([48, 55, 60, 64, 67].map(|k| note("pad", 0., 7.5, k, 120)));
    out.push(("hot", new, ops));

    // Sections, a captured motif and its replay, preferences, and one lock
    // of each kind (layer, notes, harmony, time).
    let new = json!({"title":"Test memory and locks","bpm":90,"bars":4,"seed":17,
        "layers":named(&["pad", "lead", "bass"])});
    let mut ops = vec![];
    for (beat, keys) in [(0., [57u8, 60, 64]), (8., [53, 57, 60])] {
        for (k, vel) in keys.into_iter().zip([70, 66, 64]) {
            ops.push(note("pad", beat, 7.5, k, vel));
        }
    }
    for (beat, len, key, vel) in [
        (0., 0.5, 72, 84),
        (0.5, 0.5, 74, 76),
        (1., 1., 76, 88),
        (2.5, 1., 74, 80),
    ] {
        ops.push(note("lead", beat, len, key, vel));
    }
    for b in (0..16).step_by(2) {
        ops.push(note("bass", b as f64, 1.5, if b < 8 { 45 } else { 41 }, 96));
    }
    ops.extend([
        json!({"op":"section","section":{"id":"first","start":0,"end":8}}),
        json!({"op":"section","section":{"id":"second","start":8,"end":16}}),
        json!({"op":"capture","id":"cell","layer":"lead","start":0,"end":4}),
        json!({"op":"replay","id":"cell","layer":"lead","start":8,"transpose":-4,"velocity_delta":-6,"omit":[],"replace":false}),
        json!({"op":"preferences","preferences":{"prefer":["clear"],"avoid":["muddy"]}}),
        json!({"op":"lock","lock":{"id":"keep_bass","kind":"layer","layer":"bass"}}),
        json!({"op":"lock","lock":{"id":"keep_phrase","kind":"notes","layer":"lead","start":0,"end":4}}),
        json!({"op":"lock","lock":{"id":"keep_chords","kind":"harmony","layer":"pad"}}),
        json!({"op":"lock","lock":{"id":"keep_ending","kind":"time","start":14,"end":16}}),
    ]);
    out.push(("memory", new, ops));
    out
}

/// Every test score is exactly what the binary writes from its recipe
/// (`new`, then the edits, at most 200 to an `edit`). With
/// PHYZOME_SCORES_UPDATE=1 the files are written again instead: a deliberate
/// change to a recipe, reviewed in the diff of tests/scores.
#[test]
fn each_test_score_is_what_the_binary_writes_from_its_recipe() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let update = std::env::var("PHYZOME_SCORES_UPDATE").is_ok_and(|v| v == "1");
    let made = recipes();
    assert_eq!(
        made.iter().map(|(n, ..)| *n).collect::<Vec<_>>(),
        SCORES.map(|(n, _)| n)
    );
    for (name, new, ops) in made {
        let file = format!("{name}.json");
        ok(dir, &["new", &file, &new.to_string()], true);
        for chunk in ops.chunks(200) {
            ok(dir, &["edit", &file, &Value::from(chunk).to_string()], true);
        }
        let bytes = common::without_record(&fs::read(dir.join(&file)).unwrap());
        let path = common::score_path(name);
        if update {
            fs::write(&path, &bytes).unwrap();
        } else {
            assert!(
                fs::read(&path).unwrap() == bytes,
                "{} is not what its recipe in tests/scores.rs makes; PHYZOME_SCORES_UPDATE=1 writes it again",
                path.display()
            );
        }
    }
}

fn rendering() -> bool {
    !cfg!(debug_assertions) || std::env::var("PHYZOME_SCORE_RENDER").is_ok_and(|v| v == "1")
}

/// The legacy scores play every instrument; tests/audio_clips.rs exercises
/// the additional recorded voice with disposable PCM. `ensemble`,
/// `analog`, `hot` and `memory` take the plain render path and every layer
/// of `motion` the performance path, which moves each per-layer insert and
/// send.
#[test]
fn the_test_scores_cover_every_voice_both_render_paths_inserts_and_sends() {
    let temp = tempfile::tempdir().unwrap();
    let mut voices: BTreeSet<String> = ok(temp.path(), &["params"], true)["voices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    // tests/groups.rs covers groups.
    assert!(voices.remove("audio") && voices.remove("group"));
    assert_eq!(voices.len(), 13);
    let mut played = BTreeSet::new();
    for (name, _) in SCORES {
        for layer in json(name)["layers"].as_array().unwrap() {
            assert!(
                !layer["notes"].as_array().unwrap().is_empty(),
                "{name}: {} has no notes",
                layer["id"]
            );
            played.insert(layer["voice"].as_str().unwrap().to_string());
            let performed = ["performance", "lanes", "gestures"]
                .iter()
                .any(|k| layer.get(*k).is_some());
            assert_eq!(performed, name == "motion", "{name}: {}", layer["id"]);
        }
    }
    assert_eq!(played, voices);
    let motion = json("motion");
    let mut laned = BTreeSet::new();
    for layer in motion["layers"].as_array().unwrap() {
        for lane in layer["lanes"].as_array().into_iter().flatten() {
            laned.insert(lane["param"].as_str().unwrap().to_string());
        }
    }
    for param in [
        "eq_db",
        "comp_mix",
        "color",
        "delay_send",
        "room_send",
        "chorus_send",
        "cutoff_hz",
    ] {
        assert!(laned.contains(param), "motion has no {param} lane");
    }
    let gestures: Vec<&Value> = motion["layers"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|l| l["gestures"].as_array().into_iter().flatten())
        .collect();
    assert!(
        gestures
            .iter()
            .any(|g| g["links"].as_array().unwrap().len() >= 2)
    );
}

/// `memory` holds sections, a motif and one lock of each kind, and each lock
/// refuses an edit of what it holds while the file stays as it was.
#[test]
fn the_memory_score_holds_every_lock_kind_and_each_refuses_its_edit() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    common::copy_score(dir, "memory", "m.json");
    let memory = &ok(dir, &["inspect", "m.json"], true)["memory"];
    assert_eq!(memory["sections"].as_array().unwrap().len(), 2);
    assert_eq!(memory["motifs"][0]["id"], "cell");
    let kinds: BTreeSet<&str> = memory["locks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, BTreeSet::from(["harmony", "layer", "notes", "time"]));
    let original = fs::read(dir.join("m.json")).unwrap();
    for (lock, op) in [
        (
            "keep_bass",
            json!({"op":"set","layer":"bass","param":"gain","value":0.3}),
        ),
        (
            "keep_phrase",
            json!({"op":"remove","layer":"lead","index":0}),
        ),
        (
            "keep_chords",
            json!({"op":"modify","layer":"pad","index":0,"note":{"beat":0,"len":7.5,"key":58,"vel":70}}),
        ),
        (
            "keep_ending",
            json!({"op":"insert","layer":"lead","note":{"beat":14.5,"len":0.5,"key":72,"vel":80}}),
        ),
    ] {
        let err = run(dir, &["edit", "m.json", &op.to_string()], true).unwrap_err();
        assert!(
            err["error"].as_str().unwrap().contains(lock),
            "{lock}: {err}"
        );
        assert_eq!(fs::read(dir.join("m.json")).unwrap(), original, "{lock}");
    }
}

#[test]
fn each_test_score_renders_deterministically_and_its_stems_sum_to_the_mix() {
    if !rendering() {
        eprintln!("skipped in a debug build; run with --release or PHYZOME_SCORE_RENDER=1");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (name, frames) in SCORES {
        let file = format!("{name}.json");
        common::copy_score(dir, name, &file);
        let layers = json(name)["layers"].as_array().unwrap().len();
        // Uncached, then through the cache twice (cold, then warm).
        let mut prints = vec![];
        for (i, cache_off) in [true, false, false].into_iter().enumerate() {
            let out = format!("{name}-{i}");
            let r = ok(dir, &["render", &file, &out], cache_off);
            assert_eq!(r["stems"].as_array().unwrap().len(), layers, "{name}");
            assert_eq!(r["frames"], frames, "{name}");
            prints.push((out, r));
        }
        let (first, report) = &prints[0];
        // Only `hot` is loud enough to take a common trim.
        let trim = report["common_trim_db"].as_f64().unwrap();
        if name == "hot" {
            assert!(trim < -1., "{name}: trim {trim}");
            assert!(report["loudest_before_trim"].is_array(), "{report}");
        } else {
            assert_eq!(trim, 0., "{name}");
        }
        let read = |out: &str, rel: &str| fs::read(dir.join(out).join(rel)).unwrap();
        let stems: Vec<String> = report["stems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| format!("stems/{}.wav", s["layer"].as_str().unwrap()))
            .collect();
        // Identical bytes, cache off, cold and warm.
        for (out, r) in &prints[1..] {
            for rel in stems
                .iter()
                .map(String::as_str)
                .chain(["mix.wav", "song.mid"])
            {
                assert!(
                    read(first, rel) == read(out, rel),
                    "{name}: {rel} differs in {out}"
                );
            }
            assert_eq!(r["common_trim_db"], report["common_trim_db"]);
        }
        // Whether the warm print reused every layer depends on free disk
        // space, which the cache keeps in reserve; tests/cache.rs covers it.
        // Self-consistent: the mix is the integer sum of the stems; every
        // file has the reported length; every stem sounds; each stem's
        // reported peak is the peak of its words.
        let mix = words(&dir.join(first).join("mix.wav"));
        assert_eq!(mix.len(), frames as usize * 2, "{name}");
        let mut sum = vec![0i64; mix.len()];
        for (rel, s) in stems.iter().zip(report["stems"].as_array().unwrap()) {
            let w = words(&dir.join(first).join(rel));
            assert_eq!(w.len(), mix.len(), "{name}: {rel}");
            let peak = w.iter().map(|x| x.unsigned_abs()).max().unwrap();
            assert!(peak > 0, "{name}: {rel} is silent");
            let dbfs = 20. * (f64::from(peak) / 8_388_608.).log10();
            let reported = s["peak_dbfs"].as_f64().unwrap();
            assert!(
                (reported - dbfs).abs() < 1e-9,
                "{name}: {rel} peak {reported} vs {dbfs}"
            );
            for (t, x) in sum.iter_mut().zip(&w) {
                *t += i64::from(*x);
            }
        }
        assert!(
            sum.iter().zip(&mix).all(|(s, m)| *s == i64::from(*m)),
            "{name}: the mix is not the sum of its stems"
        );
    }
}
