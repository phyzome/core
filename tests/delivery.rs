//! `fit`, `cues` and `deliver` through the real CLI.
mod common;

use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

const BPM: f64 = 113.7;
const RATE: f64 = 48_000.;

/// The test ensemble's seven layers, three notes each in four beats, at a tempo
/// whose beat is not a whole number of frames.
fn score(dir: &Path) {
    let mut p = common::project("ensemble");
    p.beats = 4.;
    p.bpm = BPM;
    for layer in &mut p.layers {
        layer.notes.truncate(3);
        for (i, note) in layer.notes.iter_mut().enumerate() {
            note.beat = i as f64 * 1.25 + 0.0371;
            note.len = 0.5;
        }
        layer.automation.clear();
    }
    fs::write(dir.join("p"), serde_json::to_vec(&p).unwrap()).unwrap();
}

fn fpb() -> f64 {
    60. * RATE / BPM
}

fn print_frames() -> usize {
    (4. * fpb()).round() as usize + 192_000
}

/// Run; `Ok((stdout JSON, stderr))` on success, `Err(stderr JSON)` on failure.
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

fn ok(dir: &Path, args: &[&str]) -> Value {
    let (v, stderr) = run(dir, &[], args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
    assert!(
        stderr.is_empty(),
        "{args:?}: {}",
        String::from_utf8_lossy(&stderr)
    );
    v
}

fn deliver(dir: &Path, out: &str, req: Value) -> Value {
    ok(dir, &["deliver", "p", out, &req.to_string()])
}

#[test]
fn delivery_replaces_only_verified_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    fs::write(d.join("foreign.wav"), b"foreign").unwrap();
    let cache = d.join("cache");
    assert!(
        run(
            d,
            &[("PHYZOME_CACHE_DIR", cache.to_str().unwrap())],
            &["deliver", "p", "foreign.wav", r#"{"seconds":1}"#]
        )
        .is_err()
    );
    assert!(!cache.exists());
    deliver(d, "own.wav", json!({"seconds":2}));
    deliver(d, "own.wav", json!({"seconds":1}));
    assert_eq!(data(&d.join("own.wav")).len(), 48000 * 6);
    let original = fs::read(d.join("own.wav")).unwrap();
    assert!(
        run(
            d,
            &[],
            &[
                "deliver",
                "p",
                "own.wav",
                r#"{"seconds":2,"target_lufs":0}"#
            ]
        )
        .is_err()
    );
    assert_eq!(fs::read(d.join("own.wav")).unwrap(), original);
    fs::copy(d.join("own.wav"), d.join("copy.wav")).unwrap();
    fs::write(d.join("own.wav"), b"foreign").unwrap();
    for name in ["copy.wav", "own.wav"] {
        let path = d.join(name);
        let before = fs::read(&path).unwrap();
        assert!(run(d, &[], &["deliver", "p", name, r#"{"seconds":2}"#]).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        deliver(d, name, json!({"seconds":2,"overwrite":true}));
        assert_eq!(data(&path).len(), 96000 * 6);
    }
    let force = r#"{"seconds":1,"overwrite":true}"#;
    fs::copy(d.join("p"), d.join("score.wav")).unwrap();
    std::os::unix::fs::symlink("p", d.join("link.wav")).unwrap();
    fs::hard_link(d.join("p"), d.join("hard.wav")).unwrap();
    fs::create_dir(d.join("dir.wav")).unwrap();
    for name in ["score.wav", "link.wav", "hard.wav", "dir.wav"] {
        assert!(run(d, &[], &["deliver", "score.wav", name, force]).is_err());
    }
    assert_eq!(
        fs::read(d.join("p")).unwrap(),
        fs::read(d.join("score.wav")).unwrap()
    );
    assert!(run(d, &[], &["fit", "p", force]).is_err());
}

/// The sample data of a 48 kHz stereo 24-bit PCM WAV, header checked here.
fn data(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).unwrap();
    let u16_at = |i: usize| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    assert_eq!(
        (&bytes[..4], &bytes[8..16]),
        (&b"RIFF"[..], &b"WAVEfmt "[..])
    );
    assert_eq!((u16_at(20), u16_at(22), u32_at(24)), (1, 2, 48_000));
    assert_eq!((u16_at(32), u16_at(34)), (6, 24));
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(u32_at(40) as usize, bytes.len() - 44);
    bytes[44..].to_vec()
}

fn words(data: &[u8]) -> Vec<i32> {
    data.chunks(3)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8 >> 8)
        .collect()
}

fn render(dir: &Path, env: &[(&str, &str)], out: &str) -> Vec<u8> {
    run(dir, env, &["render", "p", out]).unwrap();
    data(&dir.join(out).join("mix.wav"))
}

#[test]
fn tempo_map_continuous_excerpts_and_levels_match_the_print() {
    for (map, start, end) in [
        (json!([{"beat":1,"bpm":90}]), 24000, 56000),
        (
            json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]),
            21422,
            38925,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let new = json!({"title":"Air","beats":4,"bpm":120,
            "layers":[{"id":"air","voice":"round","space":0}]});
        ok(dir, &["new", "p", &new.to_string()]);
        let ops = json!([
            {"op":"continuous","layer":"air","settings":{"color":"pink","seed":42}},
            {"op":"lane","layer":"air","lane":{"param":"noise_lowpass_hz",
                "points":[{"beat":0,"value":400},{"beat":2,"value":12000}]}},
            {"op":"tempo","bpm":120,"tempo_map":map}
        ]);
        ok(dir, &["edit", "p", &ops.to_string()]);
        let mix = render(dir, &[("PHYZOME_CACHE", "off")], "print");
        let window = &mix[start * 6..end * 6];
        assert!(window.iter().any(|&b| b != 0));
        ok(
            dir,
            &["audition", "p", "part.wav", r#"{"start":1,"end":2}"#],
        );
        assert!(data(&dir.join("part.wav")) == window);
        let preview = json!({"layer":"air","start":1,"end":2,"loops":1,"join_ms":0});
        ok(dir, &["preview", "p", "loop.wav", &preview.to_string()]);
        assert!(data(&dir.join("loop.wav")) == window);
        deliver(
            dir,
            "cut.wav",
            json!({"seconds":end as f64/RATE,"fade_seconds":0}),
        );
        assert!(data(&dir.join("cut.wav")) == mix[..end * 6]);

        // A dry, untrimmed single layer differs only by PCM quantization.
        let levels = ok(dir, &["levels", "p"]);
        assert_eq!(levels["duration_frames"], mix.len() / 6);
        let outline = levels["layers"][0]["outline"].as_array().unwrap();
        let seconds = mix.chunks(48000 * 6);
        assert_eq!(outline.len(), seconds.len());
        for (bin, pcm) in outline.iter().zip(seconds) {
            let peak = words(pcm).into_iter().map(i32::abs).max().unwrap();
            assert!((bin["peak"].as_f64().unwrap() * 8388608. - f64::from(peak)).abs() <= 0.5);
        }
    }
}

#[test]
fn tempo_map_one_score_tick_can_schedule_below_a_base_tick() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let tick = 1. / 480.;
    let new = json!({"title":"Tick","bpm":30,"beats":tick,
        "layers":[{"id":"hit","voice":"pluck","space":0}]});
    ok(dir, &["new", "p", &new.to_string()]);
    let ops = json!([
        {"op":"insert","layer":"hit","note":{"beat":0,"len":tick,"key":60,"vel":98}},
        {"op":"tempo","bpm":30,"tempo_map":[{"beat":0.00001,"bpm":300}]}
    ]);
    ok(dir, &["edit", "p", &ops.to_string()]);
    // 0.96 + (20 - 0.096) frames, versus 200 at the base tempo.
    let cues = ok(dir, &["cues", "p"]);
    assert_eq!(cues["score"]["frames"], 21);
    assert_eq!(cues["layers"][0]["notes"][0]["end_frame"], 21);
    let mix = render(dir, &[], "tiny");
    assert_eq!(mix.len(), (21 + 192000) * 6);
    assert!(mix[..21 * 6].iter().any(|&b| b != 0));
}

#[test]
fn tempo_map_pattern_prints_score_notes_and_uses_mapped_attacks() {
    for (map, start, end) in [
        (json!([{"beat":1,"bpm":90}]), 56000, 88000),
        (
            json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]),
            38925,
            53723,
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let new = json!({"title":"Pulse","bpm":120,"beats":4,
            "layers":[{"id":"hit","voice":"pluck","space":0,"gain":0}]});
        ok(dir, &["new", "p", &new.to_string()]);
        let ops = json!([
            {"op":"tempo","bpm":120,"tempo_map":map},
            {"op":"lane","layer":"hit","lane":{"param":"gain",
                "points":[{"beat":0,"value":0},{"beat":2,"value":0.5}]}},
            {"op":"pattern","pattern":{"layer":"hit","key":60,"start":2,"end":4,"step":1,"gate":1}}
        ]);
        ok(dir, &["edit", "p", &ops.to_string()]);
        let cues = ok(dir, &["cues", "p"]);
        assert_eq!(cues["layers"][0]["audible"], true);
        let notes = &cues["layers"][0]["notes"];
        assert_eq!(notes[0]["frame"], start);
        assert_eq!(notes[0]["end_frame"], end);
        assert_eq!(notes[1]["frame"], end);
        let req = json!({"seconds":3,"land":"note","tolerance_ms":0.1,
            "markers":[{"id":"attack","at":start as f64 / RATE}]});
        let fit = ok(dir, &["fit", "p", &req.to_string()]);
        assert!(
            fit["checks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == "attack" && c["pass"] == true)
        );
        let mix = render(dir, &[("PHYZOME_CACHE", "off")], "pattern");
        assert!(mix[..start * 6].iter().all(|&b| b == 0));
        assert!(mix[start * 6..(start + 2) * 6].iter().any(|&b| b != 0));
    }
}

#[test]
fn tempo_map_print_cues_fit_and_undo_agree() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let new = json!({"title":"Mapped","bpm":120,"beats":8,"layers":[{"id":"hit","voice":"pluck","space":0}]});
    ok(dir, &["new", "p", &new.to_string()]);
    let insert = json!({"op":"insert","layer":"hit","note":{"beat":3.5,"len":1,"key":60,"vel":98}});
    ok(dir, &["edit", "p", &insert.to_string()]);
    let bytes = || fs::read(dir.join("p")).unwrap();
    let original = bytes();
    let project: Value = serde_json::from_slice(&original).unwrap();
    assert!(project.get("tempo_map").is_none());
    let flat = render(dir, &[("PHYZOME_CACHE", "off")], "flat");
    let edit = |map: Value| json!({"op":"tempo","bpm":120,"tempo_map":map}).to_string();
    let same = edit(json!([{"beat":0,"bpm":120},{"beat":4,"bpm":120},{"beat":8,"bpm":120}]));
    ok(dir, &["edit", "p", &same]);
    assert!(flat == render(dir, &[("PHYZOME_CACHE", "off")], "same"));
    assert!(
        fs::read(dir.join("flat/mix.wav")).unwrap() == fs::read(dir.join("same/mix.wav")).unwrap()
    );
    ok(dir, &["undo", "p"]);
    assert_eq!(original, bytes());

    let step = edit(json!([{"beat":4,"bpm":90}]));
    ok(dir, &["edit", "p", &step]);
    let mapped = bytes();
    ok(dir, &["edit", "p", &step]);
    // The invalid intermediate map cannot be repaired by the second edit.
    let batch = json!([
        {"op":"tempo","bpm":120,"tempo_map":[{"beat":9,"bpm":90}]},
        {"op":"tempo","bpm":120}
    ]);
    run(dir, &[], &["edit", "p", &batch.to_string()]).unwrap_err();
    assert_eq!(mapped, bytes());
    ok(dir, &["undo", "p"]);
    assert_eq!(original, bytes());
    ok(dir, &["redo", "p"]);
    assert_eq!(mapped, bytes());
    let cues = ok(dir, &["cues", "p"]);
    assert_eq!(cues["score"]["frames"], 224000);
    let n = &cues["layers"][0]["notes"][0];
    assert_eq!(n["frame"], 84000);
    assert_eq!(n["end_frame"], 112000);
    let events = |seek| {
        let req = json!({"beats_per_bar":4,"export":{"seek_frame":seek,"offset_frames":-100}});
        ok(dir, &["cues", "p", &req.to_string()])["export"]["events"].clone()
    };
    assert_eq!(
        events(84000),
        json!([{"kind":"note","layer":"hit","index":0,"key":60,"vel":98,
            "absolute_frame":84000,"frame":-100,"end_frame":27900}])
    );
    assert_eq!(events(83999)[0]["frame"], -99);
    // The gate remains open, but a seek must not retrigger its attack.
    assert_eq!(events(84001), json!([]));
    assert_eq!(events(416000), json!([]));
    let part = ok(
        dir,
        &["audition", "p", "part.wav", r#"{"start":3.5,"end":4.5}"#],
    );
    assert_eq!(part["frames"], 28000);
    let req = json!({"seconds":6,"tolerance_ms":1,"markers":[{"id":"five","at":128000./RATE}]});
    let fit = ok(dir, &["fit", "p", &req.to_string()]);
    assert_eq!(fit["tempo_map"], cues["tempo_map"]);
    assert_eq!(fit["tempo_map"][0]["bpm"], 90.);
    let length = &fit["checks"][0];
    assert_eq!(length["check"], "length");
    assert_eq!(length["score_frames"], 224000);
    assert_eq!(length["print_frames"], 416000);
    assert_eq!(length["frames"], 288000);
    assert_eq!(length["score_covers_target"], false);
    assert_eq!(length["pass"], true);
    assert!(
        fit["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "five" && c["pass"] == true)
    );
    assert_eq!(mapped, bytes());
    let ramp = json!([
        {"op":"tempo","bpm":120,"tempo_map":[{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]},
        {"op":"modify","layer":"hit","index":0,"note":{"beat":3.5009,"len":1,"key":60,"vel":98}}
    ]);
    ok(dir, &["edit", "p", &ramp.to_string()]);
    let ramp_bytes = bytes();
    let cues = ok(dir, &["cues", "p"]);
    assert_eq!(cues["beats"][2]["frame"], 38925);
    assert_eq!(cues["beats"][4]["frame"], 66542);
    assert_eq!(cues["score"]["frames"], 114542);
    let mix = render(dir, &[], "ramp");
    let midi = fs::read(dir.join("ramp/song.mid")).unwrap();
    let smf = midly::Smf::parse(&midi).unwrap();
    let mut note_tick = 0;
    for event in &smf.tracks[1] {
        note_tick += u64::from(event.delta.as_int());
        if matches!(
            event.kind,
            midly::TrackEventKind::Midi {
                message: midly::MidiMessage::NoteOn { .. },
                ..
            }
        ) {
            break;
        }
    }
    assert_eq!(note_tick, 1680);
    let mut micros = 0_u64;
    let mut elapsed = 0_u64;
    let mut tick = 0;
    let mut note_elapsed = 0;
    for event in &smf.tracks[0] {
        let delta = u64::from(event.delta.as_int());
        note_elapsed += micros * delta.min(note_tick.saturating_sub(tick));
        elapsed += micros * delta;
        tick += delta;
        if let midly::TrackEventKind::Meta(midly::MetaMessage::Tempo(us)) = event.kind {
            micros = u64::from(us.as_int());
        }
    }
    // The off-grid note rounds to beat 3.5. Check the conductor there,
    // independently of the score endpoint and the original WAV onset.
    let midi_onset = note_elapsed as f64 * RATE / 480e6;
    assert!((midi_onset - 96000. * (3.5_f64 / 4.).ln_1p()).abs() < 0.5);
    assert_eq!((elapsed as f64 * RATE / 480e6).round(), 114542.);
    assert!(phyzome::midi::decode(&midi).is_err());
    assert_eq!(mix.len(), (114542 + 192000) * 6);
    // Off the MIDI grid: rounding to ticks first would start 12 frames early.
    let onset = (96000. * (3.5009_f64 / 4.).ln_1p()).round() as usize;
    assert_eq!(cues["layers"][0]["notes"][0]["frame"], onset);
    let request = json!({"beats_per_bar":4,"export":{"seek_frame":38925,"offset_frames":100}});
    let export = ok(dir, &["cues", "p", &request.to_string()]);
    let event = &export["export"]["events"][0];
    assert_eq!(event["absolute_frame"], onset);
    assert_eq!(event["frame"], onset - 38925 + 100);
    assert!(mix[..onset * 6].iter().all(|&x| x == 0));
    assert!(mix[onset * 6..(onset + 2) * 6].iter().any(|&x| x != 0));
    assert!(mix == data(&dir.join("ramp/stems/hit.wav")));
    ok(
        dir,
        &["audition", "p", "note.wav", r#"{"start":2,"end":5}"#],
    );
    assert!(data(&dir.join("note.wav")) == mix[38925 * 6..78542 * 6]);
    assert!(mix == render(dir, &[("PHYZOME_CACHE", "off")], "repeat"));
    ok(dir, &["undo", "p"]);
    assert_eq!(mapped, bytes());
    ok(dir, &["redo", "p"]);
    assert_eq!(ramp_bytes, bytes());
    ok(dir, &["undo", "p"]);
    let proposal = ok(
        dir,
        &["fit", r#"{"seconds":6,"bpm_min":120,"bpm_max":120}"#],
    );
    assert_eq!(proposal["candidates"][0]["score_beats"], 12.);
    assert_eq!(mapped, bytes());
    let clear = json!({"op":"tempo","bpm":proposal["candidates"][0]["bpm"]});
    ok(dir, &["edit", "p", &clear.to_string()]);
    assert_eq!(original, bytes());
    ok(dir, &["undo", "p"]);
    assert_eq!(mapped, bytes());
    ok(dir, &["undo", "p"]);
    assert_eq!(original, bytes());
}

#[test]
fn tempo_map_rejects_bad_points_duration_and_locked_edits_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let new =
        json!({"title":"Bounds","bpm":120,"beats":200,"layers":[{"id":"hit","voice":"pluck"}]});
    ok(dir, &["new", "p", &new.to_string()]);
    let reject = |map| {
        let before = fs::read(dir.join("p")).unwrap();
        let op = json!({"op":"tempo","bpm":120,"tempo_map":map});
        run(dir, &[], &["edit", "p", &op.to_string()]).unwrap_err();
        assert_eq!(before, fs::read(dir.join("p")).unwrap());
    };
    for map in [
        json!(null),
        json!([{"beat":1,"bpm":120,"curve":"smooth"}]),
        json!([{"beat":1,"bpm":120,"typo":1}]),
        json!([{"beat":-1,"bpm":120}]),
        json!([{"beat":1,"bpm":29}]),
        json!(
            (0..129)
                .map(|i| json!({"beat":i as f64 / 2.,"bpm":120}))
                .collect::<Vec<_>>()
        ),
        json!([{"beat":0,"bpm":90}]),
        json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":0,"bpm":120}]),
        json!([{"beat":1,"bpm":30}]),
        json!([{"beat":201,"bpm":90}]),
        json!([{"beat":1,"bpm":301}]),
        json!([{"beat":1,"bpm":120,"curve":"ramp"}]),
        json!([{"beat":1,"bpm":100},{"beat":1,"bpm":120}]),
        json!([{"beat":2,"bpm":100},{"beat":1,"bpm":120}]),
    ] {
        reject(map);
    }
    let lock = json!({"op":"lock","lock":{"id":"keep","kind":"layer","layer":"hit"}});
    ok(dir, &["edit", "p", &lock.to_string()]);
    reject(json!([{"beat":4,"bpm":90}]));
}

#[test]
fn fit_json_proposes_tempos_on_stdout_only() {
    let temp = tempfile::tempdir().unwrap();
    let req = json!({"seconds": 30, "markers": [{"id": "a", "at": 4.2}, {"id": "b", "at": 9.5},
        {"id": "c", "at": 21}], "tolerance_ms": 15, "subdivision": 2});
    let r = ok(temp.path(), &["fit", &req.to_string()]);
    assert_eq!(
        (r["ok"].as_bool(), r["command"].as_str()),
        (Some(true), Some("fit"))
    );
    assert_eq!(r["frames"], 1_440_000);
    let top = &r["candidates"][0];
    for m in top["markers"].as_array().unwrap() {
        assert_eq!(m["within"], m["error_ms"].as_f64().unwrap().abs() <= 15.);
    }
    let err = run(
        temp.path(),
        &[],
        &["fit", r#"{"seconds":30,"target_lufs":-16}"#],
    )
    .unwrap_err();
    assert!(err["error"].as_str().unwrap().contains("need a score"));
    // Nothing was written.
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn video_offsets_cue_positions_without_changing_pcm() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let new = json!({"title":"Cut","beats":5,"bpm":90,
        "layers":[{"id":"bass","voice":"round"}]});
    ok(dir, &["new", "p", &new.to_string()]);
    let ops = json!([
        {"op":"section","section":{"id":"intro","start":0,"end":2}},
        {"op":"insert","layer":"bass","note":{"beat":1,"len":1,"key":48,"vel":80}}
    ]);
    ok(dir, &["edit", "p", &ops.to_string()]);
    let before = ok(dir, &["cues", "p"]);
    let uncached = &[("PHYZOME_CACHE", "off")];
    let mix = render(dir, uncached, "before");
    assert!(mix.iter().any(|&byte| byte != 0));

    let video = json!({"op":"video","path":"video/clip.mp4","offset_ms":250});
    ok(dir, &["edit", "p", &video.to_string()]);
    let after = ok(dir, &["cues", "p"]);
    // At 90 BPM one beat is 32,000 frames, or 666 2/3 ms, floored to 666.
    for (pointer, frame, seek) in [
        ("/beats/1", 32_000, 916),
        ("/bars/1", 128_000, 2916),
        ("/sections/0/start", 0, 250),
        ("/sections/0/end", 64_000, 1583),
        ("/layers/0/notes/0", 32_000, 916),
    ] {
        let original = before.pointer(pointer).unwrap();
        assert_eq!(original["frame"], frame, "{pointer}");
        assert!(original.get("video_ms").is_none(), "{pointer}");
        let position = after.pointer(pointer).unwrap();
        assert_eq!(position["frame"], frame, "{pointer}");
        assert_eq!(position["video_ms"], seek, "{pointer}");
    }
    assert!(mix == render(dir, uncached, "after"));
}

#[test]
fn cue_ties_use_resume_frame_then_layer_order_then_index_even_when_muted() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // Import a synthetic print, then put the earlier clip second so sorting
    // by its original start would break both tie rules.
    score(dir);
    ok(dir, &["render", "p", "print"]);
    let asset = ok(dir, &["audio", "import", "p", "print/mix.wav"]);
    let clip = |beat| {
        json!({
            "source":asset["source"], "converted":asset["converted"],
            "beat":beat, "to":0.5
        })
    };
    let mut score = json!({
        "version":1,"title":"Ties","bpm":120,"beats":2,"seed":17,
        "layers":[
            {"id":"keys","voice":"velvet","gain":1,"pan":0,"space":0,"tone":0.5,
             "mute":true,"automation":[],"notes":[
                {"beat":1,"len":0.25,"key":67,"vel":80},
                {"beat":1,"len":0.5,"key":60,"vel":90}
             ]},
            {"id":"audio","voice":"audio","gain":1,"pan":0,"space":0,"tone":0.5,
             "mute":false,"notes":[],"automation":[],"clips":[clip(1.0),clip(0.5)]}
        ]
    });
    let path = dir.join("p");
    fs::write(&path, score.to_string()).unwrap();
    let req = r#"{"beats_per_bar":4,"export":{"seek_frame":24000,"offset_frames":-10}}"#;
    let sheet = ok(dir, &["cues", "p", req]);
    assert_eq!(sheet["layers"][0]["audible"], false);
    assert_eq!(
        sheet["export"]["events"],
        json!([
            {"kind":"note","layer":"keys","index":0,"absolute_frame":24000,
             "frame":-10,"end_frame":5990,"key":67,"vel":80},
            {"kind":"note","layer":"keys","index":1,"absolute_frame":24000,
             "frame":-10,"end_frame":11990,"key":60,"vel":90},
            {"kind":"clip","layer":"audio","index":0,"absolute_frame":24000,
             "frame":-10,"end_frame":23990,"trim_frames":0},
            {"kind":"clip","layer":"audio","index":1,"absolute_frame":12000,
             "frame":-10,"end_frame":11990,"trim_frames":12000}
        ])
    );

    // An empty span is invalid both before and at its onset.
    score["layers"][1]["clips"][0]["to"] = json!(0);
    fs::write(&path, score.to_string()).unwrap();
    for request in [r#"{"beats_per_bar":4,"export":{}}"#, req] {
        let err = run(dir, &[], &["cues", "p", request]).unwrap_err();
        let message = err["error"].as_str().unwrap();
        assert!(message.contains("at least one frame"), "{message}");
    }
}

#[test]
fn cue_export_reads_a_051_score_directly_and_survives_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    common::copy_score(dir, "ensemble", "p");
    let bytes = || fs::read(dir.join("p")).unwrap();
    let original = bytes();
    // Same ensemble blob as PHYZOME 0.5.1 (b4a3550), score format 1.
    assert_eq!(
        serde_json::from_slice::<Value>(&original).unwrap()["version"],
        1
    );
    let output = common::phyzome(dir).args(["cues", "p"]).output().unwrap();
    assert!(output.status.success() && output.stderr.is_empty());
    // BLAKE3 of b4a3550's `phyzome cues tests/scores/ensemble.json`
    // stdout, including the newline. Only the CLI version should differ.
    let text = std::str::from_utf8(&output.stdout).unwrap();
    let version = format!(r#""version":"{}""#, env!("CARGO_PKG_VERSION"));
    let normalized = text.replacen(&version, r#""version":"0.5.1""#, 1);
    assert_eq!(
        blake3::hash(normalized.as_bytes()).to_hex().as_str(),
        "b2d4ed3532c0632c443bd139a93225c167d6a5f56ee6a184128c6d4b9a31aec5"
    );
    let plain: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plain["version"], env!("CARGO_PKG_VERSION"));
    let export = || ok(dir, &["cues", "p", r#"{"beats_per_bar":4,"export":{}}"#]);
    let mut sheet = export();
    let events = sheet.as_object_mut().unwrap().remove("export").unwrap();
    assert_eq!(sheet, plain);
    assert_eq!(
        events["revision"],
        blake3::hash(&original).to_hex().as_str()
    );
    assert_eq!(events["revision"], ok(dir, &["watch", "p"])["revision"]);
    let rows = events["events"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .map(|e| e["frame"].as_u64().unwrap())
            .is_sorted()
    );
    for bad in [
        "null",
        "[]",
        r#"{"seek_frame":-1}"#,
        r#"{"seek_frame":9999999}"#,
        r#"{"offset_frames":2147483648}"#,
        r#"{"offset_frames":0,"offset_frames":1}"#,
        r#"{"seek":0}"#,
    ] {
        let req = format!(r#"{{"beats_per_bar":4,"export":{bad}}}"#);
        run(dir, &[], &["cues", "p", &req]).unwrap_err();
    }
    assert_eq!(bytes(), original);
    let video = r#"{"op":"video","path":"cut.mov","offset_ms":-250}"#;
    ok(dir, &["edit", "p", video]);
    let changed = export();
    assert_ne!(changed["export"]["revision"], events["revision"]);
    assert_eq!(changed["export"]["events"], events["events"]);
    ok(dir, &["undo", "p"]);
    assert_eq!(bytes(), original);
    assert_eq!(export()["export"], events);
}

#[test]
fn cues_list_every_note_start_on_the_renderers_frames() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let p: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let c = ok(dir, &["cues", "p"]);
    assert_eq!(c["beats_per_bar"], 4);
    assert_eq!(c["print"]["frames"], print_frames());
    assert_eq!(c["beats"].as_array().unwrap().len(), 4);
    assert_eq!(c["bars"].as_array().unwrap().len(), 1);
    for (layer, cued) in p["layers"]
        .as_array()
        .unwrap()
        .iter()
        .zip(c["layers"].as_array().unwrap())
    {
        assert_eq!(layer["id"], cued["id"]);
        for n in cued["notes"].as_array().unwrap() {
            let note = &layer["notes"][n["index"].as_u64().unwrap() as usize];
            let frame = (note["beat"].as_f64().unwrap() * fpb()).round() as u64;
            assert_eq!(n["frame"], frame);
            assert_eq!(n["seconds"], frame as f64 / RATE);
            assert_eq!(n["key"], note["key"]);
        }
    }
    let three = ok(dir, &["cues", "p", r#"{"beats_per_bar":3}"#]);
    assert_eq!(three["bars"].as_array().unwrap().len(), 2);
    for bad in [
        r#"{}"#,
        r#"{"beats_per_bar":0}"#,
        r#"{"beats_per_bar":4,"x":1}"#,
        "3",
    ] {
        assert!(run(dir, &[], &["cues", "p", bad]).is_err(), "{bad}");
    }
}

#[test]
fn deliveries_are_exact_and_equal_the_print() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let mix = render(dir, &[], "export");
    let total = print_frames();
    assert_eq!(mix.len(), total * 6);
    // The whole print, no target: byte-identical to mix.wav.
    let seconds = total as f64 / RATE;
    let r = deliver(dir, "whole.wav", json!({"seconds": seconds}));
    assert_eq!(r["frames"], total);
    assert_eq!(r["ending"]["kind"], "print");
    assert_eq!(r["gain_db"], 0.);
    assert_eq!(r["synthesized"], json!([]));
    assert_eq!(data(&dir.join("whole.wav")), mix);
    // Shorter with a zero fade: exactly that prefix.
    let r = deliver(
        dir,
        "cut.wav",
        json!({"seconds": 3.3333, "fade_seconds": 0}),
    );
    assert_eq!(r["frames"], 159_998); // round(3.3333 × 48000)
    assert_eq!(r["ending"]["kind"], "cut");
    assert_eq!(data(&dir.join("cut.wav")), mix[..159_998 * 6]);
    // With a fade: the prefix up to the fade, then a ramp to exactly zero.
    let r = deliver(
        dir,
        "fade.wav",
        json!({"seconds": 3.3333, "fade_seconds": 0.5}),
    );
    assert_eq!(
        (
            r["ending"]["kind"].as_str(),
            r["ending"]["fade_frames"].as_u64()
        ),
        (Some("fade"), Some(24_000))
    );
    assert_eq!(r["ending"]["ends_at_zero"], true);
    let faded = data(&dir.join("fade.wav"));
    assert_eq!(
        faded[..(159_998 - 24_000) * 6],
        mix[..(159_998 - 24_000) * 6]
    );
    let (got, print) = (words(&faded), words(&mix));
    for n in 159_998 - 24_000..159_998 {
        let g = (159_998 - 1 - n) as f64 / 24_000.;
        for ch in 0..2 {
            let want = (f64::from(print[2 * n + ch]) * g).round() as i32;
            assert_eq!(got[2 * n + ch], want, "frame {n}");
        }
    }
    // Longer: the print, then digital silence.
    let r = deliver(dir, "long.wav", json!({"seconds": 7.5}));
    assert_eq!(r["ending"]["padded_frames"], 360_000 - total);
    let long = data(&dir.join("long.wav"));
    assert_eq!(long[..mix.len()], mix[..]);
    assert!(long[mix.len()..].iter().all(|b| *b == 0));
    assert_eq!(long.len(), 360_000 * 6);
    // diagnose meters the same file with the same meter.
    let d = ok(dir, &["diagnose", "p", "whole.wav"]);
    let whole = deliver(dir, "whole2.wav", json!({"seconds": seconds}));
    assert_eq!(d["loudness"]["integrated_lufs"], whole["integrated_lufs"]);
}

#[test]
fn a_target_loudness_is_met_or_refused_with_the_numbers() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let r = deliver(dir, "quiet.wav", json!({"seconds": 5, "target_lufs": -24}));
    let got = r["integrated_lufs"].as_f64().unwrap();
    assert!((got - -24.).abs() <= 0.05, "{got}");
    assert_eq!(r["requantized"], true);
    assert_eq!(r["dither"], false);
    // One constant gain: about the difference, give or take the second
    // adjustment when blocks of the tail cross the -70 LUFS gate.
    let before = r["before_gain"]["integrated_lufs"].as_f64().unwrap();
    assert!((r["gain_db"].as_f64().unwrap() - (-24. - before)).abs() < 0.5);
    assert!(r["sample_peak_dbfs"].as_f64().unwrap() <= -1.);
    // Too loud for the ceiling: refused, with the loudest target that fits.
    let err = run(
        dir,
        &[],
        &[
            "deliver",
            "p",
            "loud.wav",
            r#"{"seconds":5,"target_lufs":-1}"#,
        ],
    )
    .unwrap_err();
    let text = err["error"].as_str().unwrap();
    assert!(text.contains("above the ceiling of -1.00 dBFS"), "{text}");
    assert!(text.contains("the loudest target that fits is"), "{text}");
    assert!(!text.contains("fit:"), "{text}");
    assert!(!dir.join("loud.wav").exists());
    let max: f64 = text
        .rsplit("fits is ")
        .next()
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let r = deliver(dir, "max.wav", json!({"seconds": 5, "target_lufs": max}));
    assert!(r["sample_peak_dbfs"].as_f64().unwrap() <= -1.);
    // fit FILE JSON reports the same delivery as a failed check, exit 0.
    let f = ok(dir, &["fit", "p", r#"{"seconds":5,"target_lufs":-1}"#]);
    assert_eq!(f["pass"], false);
    let loud = f["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "loudness")
        .unwrap();
    assert_eq!(loud["pass"], false);
    assert!(!loud["reason"].as_str().unwrap().contains("nothing written"));
    // The JSON figure is the measured one; the message rounds it down.
    let measured = loud["max_target_lufs"].as_f64().unwrap();
    assert_eq!((measured * 100.).floor() / 100., max);
    // Both are reachable.
    deliver(
        dir,
        "measured.wav",
        json!({"seconds": 5, "target_lufs": measured}),
    );
    let f = ok(dir, &["fit", "p", r#"{"seconds":5,"target_lufs":-24}"#]);
    let loud = f["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "loudness")
        .unwrap();
    assert_eq!(loud["integrated_lufs"], got);
}

#[test]
fn fit_file_checks_length_markers_and_names_the_note() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    // Beat 2 is a grid line; the notes start at 0.0371, 1.2871 and 2.5371.
    let beat = |b: f64| (b * fpb()).round() / RATE;
    let req = json!({"seconds": 6, "tolerance_ms": 2, "markers": [
        {"id": "grid", "at": beat(2.)},
        {"id": "hit", "at": beat(1.2871), "land": "note"},
        {"id": "empty", "at": beat(2.), "land": "note"}]});
    let f = ok(dir, &["fit", "p", &req.to_string()]);
    let checks: BTreeMap<String, &Value> = f["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"]
                    .as_str()
                    .unwrap_or(c["check"].as_str().unwrap())
                    .to_string(),
                c,
            )
        })
        .collect();
    assert_eq!(checks["length"]["pass"], true);
    assert_eq!(checks["grid"]["pass"], true);
    assert_eq!(checks["grid"]["error_ms"], 0.);
    assert_eq!(checks["hit"]["pass"], true);
    assert_eq!(checks["hit"]["note"]["index"], 1);
    assert_eq!(checks["hit"]["note"]["error_ms"], 0.);
    // On the grid, but nothing starts there.
    assert_eq!(checks["empty"]["pass"], false);
    assert!(checks["empty"]["error_ms"].as_f64().unwrap().abs() > 2.);
    assert_eq!(f["pass"], false);
    // Longer than the print: the length check fails, the command does not.
    let f = ok(dir, &["fit", "p", r#"{"seconds":7}"#]);
    assert_eq!(f["checks"][0]["pass"], false);
    assert_eq!(f["checks"][0]["ending"]["kind"], "padded");
    // A bad request is an error.
    assert!(run(dir, &[], &["fit", "p", r#"{"seconds":0}"#]).is_err());
    assert!(run(dir, &[], &["fit", "nothing", r#"{"seconds":1}"#]).is_err());
}

#[test]
fn a_one_layer_change_resynthesizes_only_that_layer_before_redelivery() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let req = json!({"seconds": 5, "target_lufs": -22, "fade_seconds": 0.75});
    let first = deliver(dir, "one.wav", req.clone());
    assert_eq!(first["reused"], json!([]));
    ok(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"bass","param":"tone","value":0.71}"#,
        ],
    );
    let log = [("PHYZOME_CACHE_LOG", "1")];
    let (second, stderr) = run(dir, &log, &["deliver", "p", "two.wav", &req.to_string()]).unwrap();
    assert_eq!(second["synthesized"], json!(["bass"]));
    let line: Value = serde_json::from_slice(&stderr).unwrap();
    assert_eq!(line["phyzome_cache"]["synthesized"], json!(["bass"]));
    // The same bytes as a delivery made without the cache.
    let (off, _) = run(
        dir,
        &[("PHYZOME_CACHE", "off")],
        &["deliver", "p", "off.wav", &req.to_string()],
    )
    .unwrap();
    assert_eq!(off["synthesized"].as_array().unwrap().len(), 7);
    assert_eq!(
        fs::read(dir.join("two.wav")).unwrap(),
        fs::read(dir.join("off.wav")).unwrap()
    );
    assert_ne!(
        fs::read(dir.join("one.wav")).unwrap(),
        fs::read(dir.join("two.wav")).unwrap()
    );
}

#[test]
fn refusals_write_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    ok(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"bass","param":"gain","value":0.3}"#,
        ],
    );
    run(dir, &[], &["render", "p", "export"]).unwrap();
    fs::write(dir.join("taken.wav"), b"keep").unwrap();
    let snapshot = || {
        let mut files = BTreeMap::new();
        for entry in walk(dir) {
            if !entry.starts_with(dir.join(".phyzome-cache")) {
                files.insert(entry.clone(), fs::read(&entry).unwrap());
            }
        }
        files
    };
    let before = snapshot();
    let good = r#"{"seconds":2}"#;
    for (out, req, why) in [
        ("taken.wav", good, "already exists"),
        ("out.txt", good, "new .wav file"),
        ("export/x.wav", good, "inside an export"),
        ("missing/x.wav", good, "output parent"),
        ("a.wav", r#"{"seconds":0}"#, "above 0"),
        ("a.wav", r#"{"seconds":-1}"#, "above 0"),
        ("a.wav", r#"{"seconds":1e999}"#, "invalid deliver request"),
        ("a.wav", r#"{"seconds":NaN}"#, "invalid deliver request"),
        ("a.wav", r#"{"seconds":601}"#, "at most 600"),
        ("a.wav", r#"{"seconds":1e-9}"#, "shorter than one frame"),
        (
            "a.wav",
            r#"{"seconds":2,"target_lufs":-1}"#,
            "above the ceiling",
        ),
        (
            "a.wav",
            r#"{"seconds":2,"ceiling_dbfs":-40}"#,
            "above the ceiling",
        ),
        ("a.wav", r#"{"seconds":2,"bpm_min":90}"#, "for fit JSON"),
        ("a.wav", r#"{"seconds":2,"gains":3}"#, "unknown field"),
    ] {
        let err = run(dir, &[], &["deliver", "p", out, req]).unwrap_err();
        let text = err["error"].as_str().unwrap();
        assert!(text.contains(why), "{out} {req}: {text}");
        assert_eq!(snapshot(), before, "{out} {req} wrote something");
    }
    // The journal of the edit above still undoes it.
    let (undone, _) = run(dir, &[], &["undo", "p"]).unwrap();
    assert_eq!(undone["changed"], true);
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn the_commands_are_discoverable() {
    let temp = tempfile::tempdir().unwrap();
    let help = ok(temp.path(), &["--help"]);
    let usage = help["usage"].as_str().unwrap();
    for form in [
        "fit JSON",
        "fit FILE JSON",
        "cues FILE [JSON]",
        "deliver FILE OUT.wav JSON",
    ] {
        assert!(usage.contains(form), "{form}");
    }
    let m = ok(temp.path(), &["musician"]);
    assert_eq!(m["deliver"]["usage"], "deliver FILE OUT.wav JSON");
    assert!(m["timing"]["fit"].is_object() && m["timing"]["cues"].is_object());
    // The catalog's examples are valid requests.
    ok(
        temp.path(),
        &["fit", &m["timing"]["fit"]["example"].to_string()],
    );
    score(temp.path());
    let mut example = m["deliver"]["example"].clone();
    example["seconds"] = json!(3);
    example["target_lufs"] = json!(-20);
    deliver(temp.path(), "example.wav", example);
}

fn loudness_check(f: &Value) -> &Value {
    f["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "loudness")
        .unwrap()
}

#[test]
fn delivery_true_peak_meter_and_ceiling() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    let r = deliver(d, "plain.wav", json!({"seconds":2}));
    assert_eq!(r["ceiling_dbtp"], -1.);
    assert!(r["true_peak_dbtp"].as_f64().unwrap() >= r["sample_peak_dbfs"].as_f64().unwrap());
    for gain in [1., 2.] {
        let req = json!({"seconds":2,"gain":gain,"ceiling_dbtp":-32,"ceiling_dbfs":0});
        let f = ok(d, &["fit", "p", &req.to_string()]);
        let loud = loudness_check(&f);
        assert_eq!(loud["pass"], false);
        assert!(loud["reason"].as_str().unwrap().contains("dBTP"));
        let retry = deliver(d, "again.wav", loud["retry"].clone());
        assert!(retry["true_peak_dbtp"].as_f64().unwrap() <= -32.);
    }
    for req in [
        r#"{"seconds":1,"ceiling_dbtp":1}"#,
        r#"{"seconds":1,"ceiling_dbtp":-61}"#,
    ] {
        assert!(run(d, &[], &["fit", "p", req]).is_err());
    }
    let silence = deliver(d, "silence.wav", json!({"seconds":0.000021}));
    assert_eq!(silence.get("true_peak_dbtp"), Some(&Value::Null));
}

#[test]
fn delivery_limiter_gate_search() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    common::copy_score(d, "ensemble", "p");
    // Witnesses away from unity: tiny LU steps are ineffective when
    // most of the additional gain is absorbed by the limiter.
    for (gain, target) in [(0.005, -67.60), (0.1, -63.44)] {
        let req =
            json!({"seconds":1,"ceiling_dbtp":-58,"ceiling_dbfs":-1,"limiter":true,"gain":gain});
        let witness = deliver(d, "witness.wav", req);
        assert!((witness["integrated_lufs"].as_f64().unwrap() - target).abs() < 0.01);
        let result = deliver(
            d,
            "solved.wav",
            json!({"seconds":1,"ceiling_dbtp":-58,"ceiling_dbfs":-1,"limiter":true,"target_lufs":target}),
        );
        assert!((result["integrated_lufs"].as_f64().unwrap() - target).abs() <= 0.05);
        assert!(result["true_peak_dbtp"].as_f64().unwrap() <= -58.);
    }
    for (ceiling, target) in [(-58., -63.19), (-57., -62.19)] {
        let mut req = json!({"seconds":1,"ceiling_dbtp":ceiling,"limiter":true});
        let unity = deliver(d, "unity.wav", req.clone());
        assert!((unity["integrated_lufs"].as_f64().unwrap() - target).abs() < 0.01);
        req["target_lufs"] = json!(target);
        let r = deliver(d, "target.wav", req);
        assert!((r["integrated_lufs"].as_f64().unwrap() - target).abs() <= 0.05);
        assert!(r["true_peak_dbtp"].as_f64().unwrap() <= ceiling);
    }
}

#[test]
fn delivery_limiter_rounding() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    common::copy_score(d, "ensemble", "p");
    let r = deliver(
        d,
        "edge.wav",
        json!({"seconds":0.000041667,"fade_seconds":0,
        "gain":10.0004,"limiter":true,"ceiling_dbfs":-54.66674376721089}),
    );
    let samples = words(&data(&d.join("edge.wav")));
    assert_eq!(samples.len(), 4);
    assert!(samples.iter().all(|s| s.abs() <= 15500));
    assert!(r["gain_reduction_db"].as_f64().unwrap() > 0.);
}

#[test]
fn delivery_limiter_reaches_above_strict_max() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("p"), include_bytes!("scores/ensemble.json")).unwrap();
    let f = ok(d, &["fit", "p", r#"{"seconds":2}"#]);
    let target = loudness_check(&f)["max_target_lufs"].as_f64().unwrap() + 1.;
    let mut req = json!({"seconds":2,"target_lufs":target});
    assert!(run(d, &[], &["deliver", "p", "strict.wav", &req.to_string()]).is_err());
    req["limiter"] = json!(true);
    let result = deliver(d, "limited.wav", req.clone());
    assert!(result["gain_reduction_db"].as_f64().unwrap() > 0.);
    assert!(result["limited_frames"].as_u64().unwrap() > 0);
    assert!((result["integrated_lufs"].as_f64().unwrap() - target).abs() <= 0.05);
    assert!(result["true_peak_dbtp"].as_f64().unwrap() <= -1.);
    let fit = ok(d, &["fit", "p", &req.to_string()]);
    for field in [
        "gain",
        "integrated_lufs",
        "true_peak_dbtp",
        "gain_reduction_db",
        "limited_frames",
        "limiter_trim_db",
    ] {
        assert_eq!(result[field], loudness_check(&fit)[field]);
    }
    req["target_lufs"] = json!(-25);
    let bypass = deliver(d, "bypass.wav", req.clone());
    assert_eq!(bypass["gain_reduction_db"], 0.);
    assert_eq!(bypass["limited_frames"], 0);
    req["limiter"] = json!(false);
    deliver(d, "off.wav", req.clone());
    req.as_object_mut().unwrap().remove("limiter");
    deliver(d, "omitted.wav", req);
    assert!(data(&d.join("bypass.wav")) == data(&d.join("off.wav")));
    assert!(data(&d.join("off.wav")) == data(&d.join("omitted.wav")));
    assert!(
        run(
            d,
            &[],
            &[
                "deliver",
                "p",
                "no.wav",
                r#"{"seconds":1,"target_lufs":0,"ceiling_dbtp":-40,"limiter":true}"#
            ]
        )
        .is_err()
    );
    assert!(!d.join("no.wav").exists());
    let silent = deliver(d, "silent.wav", json!({"seconds":0.000021,"limiter":true}));
    assert_eq!(silent["limited_frames"], 0);
    assert!(silent["true_peak_dbtp"].is_null());
    let short = ok(
        d,
        &[
            "fit",
            "p",
            r#"{"seconds":0.1,"limiter":true,"target_lufs":-20}"#,
        ],
    );
    assert_eq!(loudness_check(&short)["pass"], false);
    assert!(loudness_check(&short).get("retry").is_none());
    let limited = deliver(
        d,
        "fixed-limited.wav",
        json!({"seconds":1,"limiter":true,"gain":4,"ceiling_dbfs":-6}),
    );
    assert_eq!(limited["gain"], 4.);
    assert!(limited["sample_peak_dbfs"].as_f64().unwrap() <= -6.);
    assert!(limited["gain_reduction_db"].as_f64().unwrap() > 0.);
}

#[test]
fn fixed_delivery_gain_and_reachable_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    let first = deliver(d, "first.wav", json!({"seconds":2,"target_lufs":-30}));
    ok(
        d,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"bass","param":"gain","value":0.1}"#,
        ],
    );
    let gain = first["gain"].as_f64().unwrap();
    deliver(d, "unity.wav", json!({"seconds":2}));
    let second = deliver(d, "fixed.wav", json!({"seconds":2,"gain":gain}));
    assert_eq!(second["gain"], first["gain"]);
    let original = words(&data(&d.join("unity.wav")));
    let scaled = words(&data(&d.join("fixed.wav")));
    assert!(
        original
            .iter()
            .zip(scaled)
            .all(|(&x, y)| (x as f64 * gain).round() as i32 == y)
    );
    for bad in [
        json!({"gain":0}),
        json!({"gain":-1}),
        json!({"gain":1,"target_lufs":-20}),
        json!({"gain":null}),
    ] {
        let mut req = bad;
        req["seconds"] = json!(2);
        assert!(run(d, &[], &["fit", "p", &req.to_string()]).is_err());
    }
    assert!(run(d, &[], &["fit", r#"{"seconds":1,"gain":1}"#]).is_err());
    for mut req in [
        json!({"target_lufs":-1}),
        json!({"gain":20}),
        json!({"ceiling_dbfs":-30}),
    ] {
        req["seconds"] = json!(2);
        req["fade_seconds"] = json!(0.4);
        let f = ok(d, &["fit", "p", &req.to_string()]);
        let loud = loudness_check(&f);
        assert_eq!(loud["pass"], false);
        let retry = &loud["retry"];
        assert_eq!(retry["fade_seconds"], 0.4);
        assert!(retry.get("gain").is_none());
        let err = run(d, &[], &["deliver", "p", "no.wav", &req.to_string()]).unwrap_err();
        assert!(
            err["error"]
                .as_str()
                .unwrap()
                .contains(&format!("retry: {retry}"))
        );
        let r = deliver(d, "retry.wav", retry.clone());
        assert!(
            (r["integrated_lufs"].as_f64().unwrap() - retry["target_lufs"].as_f64().unwrap()).abs()
                <= 0.05
        );
    }
}

/// The score at about 0.0025 times its gains: about -66 LUFS, so some 400 ms
/// blocks sit under the -70 LUFS gate until a gain lifts them.
fn quiet(dir: &Path) {
    score(dir);
    let mut p: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    for layer in p["layers"].as_array_mut().unwrap() {
        layer["gain"] = json!(layer["gain"].as_f64().unwrap() * 0.0025);
    }
    fs::write(dir.join("p"), p.to_string()).unwrap();
}

#[test]
fn quiet_scores_near_the_gate_reach_their_target_or_get_a_true_maximum() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    quiet(dir);
    let f = ok(dir, &["fit", "p", r#"{"seconds":5}"#]);
    let before = loudness_check(&f)["before_gain"]["integrated_lufs"]
        .as_f64()
        .unwrap();
    assert!(before < -60., "{before}");
    let max = loudness_check(&f)["max_target_lufs"].as_f64().unwrap();
    // Every request is answered by fit FILE JSON with exit 0, and every target
    // at or below the reported maximum is delivered.
    for target in [-40., -20., -14., max, (max * 100.).floor() / 100., max + 1.] {
        let req = json!({"seconds": 5, "target_lufs": target}).to_string();
        let f = ok(dir, &["fit", "p", &req]);
        let loud = loudness_check(&f);
        let out = format!("t{}.wav", (target * 1000.) as i64);
        if target <= max {
            assert_eq!(loud["pass"], true, "{target}: {loud}");
            let r = deliver(dir, &out, json!({"seconds": 5, "target_lufs": target}));
            let got = r["integrated_lufs"].as_f64().unwrap();
            assert!((got - target).abs() <= 0.05, "{target}: {got}");
            assert_eq!(r["integrated_lufs"], loud["integrated_lufs"]);
        } else {
            assert_eq!(loud["pass"], false, "{target}");
            assert_eq!(loud["lufs_at_ceiling"], max);
            let err = run(dir, &[], &["deliver", "p", &out, &req]).unwrap_err();
            let text = err["error"].as_str().unwrap();
            assert!(text.contains("nothing written"), "{text}");
            assert!(!dir.join(&out).exists());
        }
    }
}

#[test]
fn short_deliveries_take_the_default_fade_over_the_whole_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    for (seconds, fade) in [
        (0.4, 19_200),
        (0.999, 47_952),
        (1., 48_000),
        (1.001, 48_000),
    ] {
        let r = deliver(dir, &format!("s{seconds}.wav"), json!({"seconds": seconds}));
        assert_eq!(r["ending"]["kind"], "fade", "{seconds}");
        assert_eq!(r["ending"]["fade_frames"], fade, "{seconds}");
        assert_eq!(r["ending"]["ends_at_zero"], true);
        assert_eq!(r["requantized"], true);
    }
    // An explicit fade longer than the file is refused, as documented.
    let err = run(
        dir,
        &[],
        &[
            "deliver",
            "p",
            "x.wav",
            r#"{"seconds":0.4,"fade_seconds":0.5}"#,
        ],
    )
    .unwrap_err();
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("fade_seconds must be in 0..=0.4")
    );
    // No fade and no gain: the words are the print's, not requantized.
    let r = deliver(dir, "cut.wav", json!({"seconds": 0.4, "fade_seconds": 0}));
    assert_eq!(r["requantized"], false);
}

#[test]
fn fit_file_fails_a_marker_after_the_score() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir); // four beats, about 2.1 s
    let beat = |b: f64| (b * fpb()).round() / RATE;
    let req = json!({"seconds": 6, "markers": [{"id": "tail", "at": beat(5.)}, {"id": "in", "at": beat(2.)}]});
    let f = ok(dir, &["fit", "p", &req.to_string()]);
    let tail = &f["checks"][1];
    assert_eq!(tail["id"], "tail");
    assert_eq!(tail["error_frames"], 0);
    assert_eq!(tail["pass"], false);
    assert!(tail["reason"].as_str().unwrap().contains("final barline"));
    assert_eq!(f["checks"][2]["pass"], true);
    assert!(f["checks"][2]["reason"].is_null());
}

/// Deliver, and keep the file's bytes with the response.
fn delivered(dir: &Path, out: &str, req: Value) -> (Value, Vec<u8>) {
    let r = deliver(dir, out, req);
    (r, fs::read(dir.join(out)).unwrap())
}

fn refused(dir: &Path, out: &str, req: &Value) -> String {
    let err = run(dir, &[], &["deliver", "p", out, &req.to_string()]).unwrap_err();
    assert!(!dir.join(out).exists(), "{req}");
    err["error"].as_str().unwrap().to_string()
}

fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

/// Both ceilings: the written words, and the true peak measured on them.
fn within_ceilings(dir: &Path, out: &str, r: &Value, dbfs: f64, dbtp: f64) {
    let limit = (8_388_608. * 10f64.powf(dbfs / 20.)).floor();
    assert!(
        words(&data(&dir.join(out)))
            .iter()
            .all(|&x| f64::from(x).abs() <= limit)
    );
    assert!(number(&r["true_peak_dbtp"]) <= dbtp, "{r}");
}

#[test]
fn loudest_is_the_reported_maximum_under_both_ceilings() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    for (dbfs, dbtp) in [(-1., -1.), (-6., -1.), (-1., -9.)] {
        let mut req = json!({"seconds":5,"ceiling_dbfs":dbfs,"ceiling_dbtp":dbtp});
        let f = ok(d, &["fit", "p", &req.to_string()]);
        let max = number(&loudness_check(&f)["max_target_lufs"]);
        req["loudest"] = json!(true);
        let r = deliver(d, "loud.wav", req.clone());
        assert_eq!(r["integrated_lufs"], max);
        assert_eq!(r["target_lufs"], Value::Null);
        assert_eq!(r.get("target_met"), Some(&Value::Null));
        within_ceilings(d, "loud.wav", &r, dbfs, dbtp);
        // One constant gain, at least what a request for that maximum uses.
        req.as_object_mut().unwrap().remove("loudest");
        req["target_lufs"] = json!((max * 100.).floor() / 100.);
        let retried = deliver(d, "retried.wav", req.clone());
        assert!(number(&r["gain"]) >= number(&retried["gain"]));
        assert_eq!(r["limited_frames"], 0);
    }
    // Read back from disk (`diagnose` wants a file as long as the print).
    let seconds = print_frames() as f64 / RATE;
    let r = deliver(d, "whole.wav", json!({"seconds":seconds,"loudest":true}));
    let read = ok(d, &["diagnose", "p", "whole.wav"]);
    assert_eq!(read["loudness"]["integrated_lufs"], r["integrated_lufs"]);
    within_ceilings(d, "whole.wav", &r, -1., -1.);
    // The sample ceiling defaults to -1 dBFS, as it does with a target.
    let r = deliver(d, "default.wav", json!({"seconds":5,"loudest":true}));
    assert_eq!(r["ceiling_dbfs"], -1.);
    within_ceilings(d, "default.wav", &r, -1., -1.);
    let f = ok(d, &["fit", "p", r#"{"seconds":5,"loudest":true}"#]);
    let loud = loudness_check(&f);
    assert_eq!(loud["pass"], true);
    assert_eq!(loud.get("target_met"), Some(&Value::Null));
    for field in ["gain", "integrated_lufs", "true_peak_dbtp"] {
        assert_eq!(loud[field], r[field]);
    }
    assert_eq!(loud["max_target_lufs"], r["integrated_lufs"]);
}

#[test]
fn loudest_with_a_target_takes_the_target_when_it_fits() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    let (plain, a) = delivered(d, "a.wav", json!({"seconds":5,"target_lufs":-24}));
    let (mut with, b) = delivered(
        d,
        "b.wav",
        json!({"seconds":5,"target_lufs":-24,"loudest":true}),
    );
    assert!(a == b);
    assert!(plain.get("target_met").is_none());
    assert_eq!(
        with.as_object_mut().unwrap().remove("target_met"),
        Some(json!(true))
    );
    with.as_object_mut().unwrap().remove("synthesized");
    with.as_object_mut().unwrap().remove("reused");
    for (key, value) in with.as_object().unwrap() {
        assert_eq!(&plain[key], value, "{key}");
    }
    assert_eq!(
        plain.as_object().unwrap().len(),
        with.as_object().unwrap().len() + 2
    );
}

#[test]
fn loudest_delivers_instead_of_refusing_a_target_above_the_ceilings() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    let (alone, a) = delivered(d, "alone.wav", json!({"seconds":5,"loudest":true}));
    let req = json!({"seconds":5,"target_lufs":-1,"loudest":true});
    let (r, b) = delivered(d, "asked.wav", req.clone());
    assert!(a == b);
    assert_eq!(r["target_lufs"], -1.);
    assert_eq!(r["target_met"], false);
    assert_eq!(r["integrated_lufs"], alone["integrated_lufs"]);
    let f = ok(d, &["fit", "p", &req.to_string()]);
    let loud = loudness_check(&f);
    assert_eq!(f["pass"], loud["pass"]);
    assert_eq!(loud["pass"], true);
    assert_eq!(loud["target_met"], false);
    assert_eq!(loud["integrated_lufs"], r["integrated_lufs"]);
    assert!(loud.get("retry").is_none() && loud.get("reason").is_none());
    // Redelivery over a verified delivery needs no overwrite.
    deliver(d, "asked.wav", req);
    deliver(d, "asked.wav", json!({"seconds":5,"target_lufs":-24}));
    deliver(d, "asked.wav", json!({"seconds":5,"loudest":true}));
    assert!(fs::read(d.join("asked.wav")).unwrap() == a);
}

#[test]
fn loudest_falls_back_from_the_limiter_only_when_it_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fs::write(d.join("p"), include_bytes!("scores/ensemble.json")).unwrap();
    let f = ok(d, &["fit", "p", r#"{"seconds":2}"#]);
    let target = number(&loudness_check(&f)["max_target_lufs"]) + 1.;
    let mut req = json!({"seconds":2,"target_lufs":target,"limiter":true});
    let (plain, a) = delivered(d, "plain.wav", req.clone());
    req["loudest"] = json!(true);
    let (with, b) = delivered(d, "with.wav", req);
    assert!(a == b);
    assert_eq!(with["target_met"], true);
    assert!(number(&with["limited_frames"]) > 0.);
    assert_eq!(with["gain"], plain["gain"]);
    // The limiter cannot reach this one: constant gain, nothing limited.
    let req = json!({"seconds":1,"target_lufs":0,"ceiling_dbtp":-40,"limiter":true});
    refused(d, "no.wav", &req);
    let mut req = req;
    req["loudest"] = json!(true);
    let (r, a) = delivered(d, "fallback.wav", req);
    let (_, b) = delivered(
        d,
        "constant.wav",
        json!({"seconds":1,"ceiling_dbtp":-40,"loudest":true}),
    );
    assert!(a == b);
    assert_eq!(r["target_met"], false);
    assert_eq!(r["limiter"], true);
    assert_eq!(r["limited_frames"], 0);
    assert_eq!(r["gain_reduction_db"], 0.);
    within_ceilings(d, "fallback.wav", &r, -1., -40.);
}

#[test]
fn loudest_refuses_what_it_cannot_mean() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    let text = refused(d, "x.wav", &json!({"seconds":2,"loudest":true,"gain":1}));
    assert!(text.contains("choose loudest or gain"), "{text}");
    let text = refused(
        d,
        "x.wav",
        &json!({"seconds":2,"loudest":true,"limiter":true}),
    );
    assert!(text.contains("add target_lufs or remove limiter"), "{text}");
    let text = refused(d, "x.wav", &json!({"seconds":2,"loudest":null}));
    assert!(text.contains("loudest"), "{text}");
    let err = run(d, &[], &["fit", r#"{"seconds":2,"loudest":true}"#]).unwrap_err();
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("loudest needs a score")
    );
}

#[test]
fn loudest_false_is_the_same_as_leaving_it_out() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    for req in [
        json!({"seconds":2}),
        json!({"seconds":2,"target_lufs":-24}),
        json!({"seconds":2,"gain":0.5}),
    ] {
        let (plain, a) = delivered(d, "a.wav", req.clone());
        let mut off = req;
        off["loudest"] = json!(false);
        let (with, b) = delivered(d, "a.wav", off);
        assert!(a == b);
        assert!(with.get("target_met").is_none());
        assert_eq!(with["ceiling_dbfs"], plain["ceiling_dbfs"]);
    }
    for req in [
        json!({"seconds":2,"target_lufs":-1}),
        json!({"seconds":2,"gain":20}),
    ] {
        let plain = refused(d, "no.wav", &req);
        let mut off = req;
        off["loudest"] = json!(false);
        assert_eq!(refused(d, "no.wav", &off), plain);
    }
}

#[test]
fn loudest_leaves_silence_and_short_files_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    score(d);
    for seconds in [0.000021, 0.1] {
        let text = refused(d, "x.wav", &json!({"seconds":seconds,"loudest":true}));
        assert!(
            text.contains("loudest needs a measurable loudness"),
            "{text}"
        );
        assert!(!text.contains("retry"), "{text}");
        let mut req = json!({"seconds":seconds,"target_lufs":-20});
        let plain = refused(d, "x.wav", &req);
        req["loudest"] = json!(true);
        assert_eq!(refused(d, "x.wav", &req), plain);
    }
}

#[test]
fn loudest_near_the_gate_is_measured() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    quiet(d);
    let f = ok(d, &["fit", "p", r#"{"seconds":5}"#]);
    let max = number(&loudness_check(&f)["max_target_lufs"]);
    let (r, a) = delivered(d, "a.wav", json!({"seconds":5,"loudest":true}));
    assert_eq!(r["integrated_lufs"], max);
    within_ceilings(d, "a.wav", &r, -1., -1.);
    let (over, b) = delivered(
        d,
        "b.wav",
        json!({"seconds":5,"target_lufs":max + 1.,"loudest":true}),
    );
    assert!(a == b);
    assert_eq!(over["target_met"], false);
    let (_, plain) = delivered(d, "c.wav", json!({"seconds":5,"target_lufs":-40}));
    let (met, with) = delivered(
        d,
        "d.wav",
        json!({"seconds":5,"target_lufs":-40,"loudest":true}),
    );
    assert!(plain == with);
    assert_eq!(met["target_met"], true);
}

/// One loud hit in a quiet, held note: the limiter works for a moment, and a
/// last constant trim, which reaches every frame, is told apart from it.
#[test]
fn limited_frames_counts_what_the_limiter_turned_down() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let new = r#"{"title":"One hit","bpm":60,"beats":16,"layers":[{"id":"k","voice":"thump"},{"id":"p","voice":"poly"}]}"#;
    ok(d, &["new", "one.json", new]);
    let edits = json!([
        {"op":"set","layer":"k","values":{"space":0,"gain":1}},
        {"op":"set","layer":"p","values":{"space":0,"gain":0.2}},
        {"op":"notes","layer":"k","rows":[[8,1,33,127]]},
        {"op":"notes","layer":"p","rows":[[0,16,60,60]]}
    ]);
    ok(d, &["edit", "one.json", &edits.to_string()]);
    let mut trimmed = 0;
    for target in [-26, -24, -22] {
        let req = json!({"seconds":16,"target_lufs":target,"limiter":true,"overwrite":true});
        let out = ok(d, &["deliver", "one.json", "one.wav", &req.to_string()]);
        let frames = out["limited_frames"].as_u64().unwrap();
        assert!((1..96_000).contains(&frames), "{target}: {frames}");
        let trim = number(&out["limiter_trim_db"]);
        assert!((0. ..0.1).contains(&trim), "{target}: {trim}");
        assert!(number(&out["gain_reduction_db"]) > trim, "{target}");
        assert_eq!(out["requantized"], true);
        trimmed += u32::from(trim > 0.);
    }
    assert!(trimmed > 0, "no case here needs the trim");
}
