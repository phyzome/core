//! CLI-to-PCM checks using real projects, the offline stem writer and a pipe.
mod common;

use phyzome::{audio, model::Project};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};

fn fixture(dir: &Path, voice: &str, hot: bool) -> Project {
    let mut focus = json!({
        "id":"focus","voice":voice,"gain":0.35,"pan":-0.2,"width":1.2,"bass_mono_hz":100,
        "tone":0.42,"space":0.38,"mute":false,
        "notes":[{"beat":0.375,"len":0.5,"key":67,"vel":90},{"beat":0,"len":1,"key":48,"vel":105}],
        "automation":[{"beat":0,"value":0.2},{"beat":1,"value":0.55}]
    });
    if voice == "poly" {
        focus["performance"] = json!({"legato":true,"glide_ms":55,"filter_octaves":1});
        focus["lanes"] = json!([
            {"param":"tone","points":[{"beat":0,"value":0.24},{"beat":1,"value":0.61}]},
            {"param":"lfo_hz","points":[{"beat":0,"value":0.1},{"beat":0.75,"value":5}]},
            {"param":"delay_send","points":[{"beat":0,"value":0.6}]},
            {"param":"delay_ms","points":[{"beat":0,"value":65}]},
            {"param":"room_send","points":[{"beat":0,"value":0.3}]},
            {"param":"chorus_send","points":[{"beat":0,"value":0.4}]},
            {"param":"eq_db","points":[{"beat":0,"value":3}]},
            {"param":"comp_mix","points":[{"beat":0,"value":0.35}]}
        ]);
    }
    let mut layers = vec![focus];
    for i in 0..if hot { 5 } else { 1 } {
        layers.push(json!({
            "id":format!("bed{i}"),"voice":"round","tone":0.26,"pan":0,
            "gain":if hot {2.} else {0.18},"space":0,"mute":false,"automation":[],
            "notes":[{"beat":0,"len":1,"key":33,"vel":127}]
        }));
    }
    let p = json!({"version":1,"title":"Preview","seed":15,"bpm":120,"beats":1,"layers":layers});
    fs::write(dir.join("p.json"), p.to_string()).unwrap();
    serde_json::from_value(p).unwrap()
}

fn command(dir: &Path, name: &str, req: &Value) -> Command {
    let mut cmd = common::phyzome(dir);
    cmd.args(["preview", "p.json", name, &req.to_string()]);
    cmd
}

fn run(dir: &Path, name: &str, req: Value) -> Value {
    let result = command(dir, name, &req).output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn words(dir: &Path, name: &str) -> Vec<u8> {
    let bytes = fs::read(dir.join(name)).unwrap();
    assert_eq!(&bytes[..4], b"RIFF");
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 24);
    bytes[44..].to_vec()
}

#[test]
fn restored_late_window_nulls_against_offline_mix_across_wrap_and_trim() {
    for voice in ["velvet", "round", "poly"] {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let project = fixture(d, voice, voice == "round");
        fs::create_dir(d.join("print")).unwrap();
        audio::render(&project, &d.join("print")).unwrap();
        let report = run(
            d,
            "null.wav",
            json!({
                "layer":"focus","start":0.25,"end":0.75,"loops":2,"block_frames":256,"join_ms":0
            }),
        );
        assert_eq!(report["offline_equal_frames_before_edits_pre_fade"], 24000);
        assert!(report["timing"]["wall_deadline_misses"].is_null());
        if voice == "round" {
            assert!(report["preparation"]["common_trim_db"].as_f64().unwrap() < 0.);
        }
        let actual = words(d, "null.wav");
        let mix = words(d, "print/mix.wav");
        assert!(actual == mix[6000 * 6..18000 * 6].repeat(2), "{voice}");
        let start = run(
            d,
            "start.wav",
            json!({"layer":"focus","start":0,"end":0.5,"loops":1,"join_ms":0}),
        );
        assert_eq!(start["preparation"]["pre_roll_frames"], 0);
        assert!(words(d, "start.wav") == mix[..12000 * 6]);
    }
}

#[test]
fn causal_timbre_edit_gain_mute_and_return_preserve_backing_and_period() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let p = fixture(d, "velvet", false);
    fs::create_dir(d.join("print")).unwrap();
    audio::render(&p, &d.join("print")).unwrap();
    let original = fs::read(d.join("p.json")).unwrap();
    let request = json!({"layer":"focus","start":0,"end":0.5,"loops":2,"join_ms":5,
    "edits":[
        {"frame":6111,"param":"tone_offset","value":0.3},
        {"frame":11968,"param":"gain","value":0},
        {"frame":15300,"param":"gain","value":1}
    ]});
    let report = run(d, "ride.wav", request.clone());
    assert_eq!(report["frames"], 24000);
    assert_eq!(report["max_wrap_step"], 0.);
    assert_eq!(report["edge_fade_frames"], 240);
    assert_eq!(report["offline_equal_frames_before_edits_pre_fade"], 6111);
    assert!((6111..6600).contains(&report["first_changed_frame_pre_fade"].as_u64().unwrap()));
    let ride = words(d, "ride.wav");
    let bed = words(d, "print/stems/bed0.wav");
    let mix = words(d, "print/mix.wav");
    assert!(ride[240 * 6..6111 * 6] == mix[240 * 6..6111 * 6]);
    assert!(ride[12240 * 6..15300 * 6] == bed[240 * 6..3300 * 6]);
    assert!(ride[16000 * 6..18000 * 6] != bed[4000 * 6..6000 * 6]);
    assert!(ride[(12000 - 1) * 6..12001 * 6].iter().all(|b| *b == 0));
    let mut smaller = request;
    smaller["block_frames"] = json!(64);
    run(d, "smaller.wav", smaller);
    assert!(ride == words(d, "smaller.wav"));
    assert!(original == fs::read(d.join("p.json")).unwrap());
}

#[test]
fn a_real_paced_pipe_change_can_be_replayed_by_its_reported_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fixture(d, "poly", false);
    let req = json!({"layer":"focus","start":0,"end":1,"loops":1,"paced":true,"live":true});
    let mut child = command(d, "live.wav", &req)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stderr.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ready).unwrap()["preview"],
        "ready"
    );
    std::thread::sleep(std::time::Duration::from_millis(40));
    let mut pipe = child.stdin.take().unwrap();
    writeln!(pipe, r#"{{"param":"gain","value":0.3}}"#).unwrap();
    // No EOF before capture finishes: the engine must not block on the pipe.
    let result = child.wait_with_output().unwrap();
    drop(pipe);
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    let first = &report["edits"][0];
    let at = first["frame"].as_u64().unwrap();
    assert!(at > 0 && at < 24000 && at.is_multiple_of(256));
    assert!(report["first_changed_frame_pre_fade"].as_u64().unwrap() >= at);
    assert!(
        first["input_to_block_ready_ms"].as_f64().unwrap()
            >= first["input_to_apply_ms"].as_f64().unwrap()
    );
    assert!(report["timing"]["wall_deadline_misses"].is_u64());
    assert!(report["timing"]["elapsed_ms"].as_f64().unwrap() >= 490.);
    run(
        d,
        "replay.wav",
        json!({"layer":"focus","start":0,"end":1,"loops":1,
        "edits":[{"frame":at,"param":"gain","value":0.3}]}),
    );
    assert!(words(d, "live.wav") == words(d, "replay.wav"));
}

#[test]
fn oversized_live_input_cannot_publish_a_capture() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fixture(d, "velvet", false);
    let req = json!({"layer":"focus","start":0,"end":1,"loops":1,"paced":true,"live":true});
    let mut child = command(d, "too-long.wav", &req)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&[b' '; 257]).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("256 bytes"));
    assert!(!d.join("too-long.wav").exists());
}

#[test]
fn unsafe_edit_is_rejected_instead_of_retrimming_or_wrapping_pcm() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let mut project = serde_json::to_value(fixture(d, "round", false)).unwrap();
    project["layers"].as_array_mut().unwrap().truncate(1);
    let l = &mut project["layers"][0];
    l["pan"] = json!(-1);
    l["gain"] = json!(2);
    l["notes"] = json!([{"beat":0,"len":1,"key":33,"vel":127}]);
    l["lanes"] = json!([
        {"param":"cutoff_hz","points":[{"beat":0,"value":55}]},
        {"param":"resonance","points":[{"beat":0,"value":1}]}
    ]);
    fs::write(d.join("p.json"), project.to_string()).unwrap();
    let req = json!({"layer":"focus","start":0,"end":1,"loops":1,
        "edits":[{"frame":0,"param":"gain","value":2}]});
    let out = command(d, "hot.wav", &req).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("safe range"));
    assert!(!d.join("hot.wav").exists());
}

#[test]
fn reject_invalid_settings_and_existing_destinations_without_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    fixture(d, "velvet", false);
    let base = json!({"layer":"focus","start":0,"end":1,"loops":1});
    for (key, value) in [
        ("start", json!(-1)),
        ("end", json!(2)),
        ("loops", json!(9)),
        ("block_frames", json!(0)),
        ("join_ms", json!(-1)),
        ("live", json!(true)),
        ("layer", json!("absent")),
        ("other", json!(0)),
        ("edits", json!([{"frame":24000,"param":"gain","value":1}])),
        ("edits", json!([{"frame":5,"param":"gain","value":3}])),
        ("edits", json!([{"frame":1,"param":"key","value":0}])),
    ] {
        let mut req = base.clone();
        req[key] = value;
        let result = command(d, "bad.wav", &req).output().unwrap();
        assert!(!result.status.success(), "{req}");
        assert!(!d.join("bad.wav").exists());
    }
    fs::write(d.join("old.wav"), b"preserve").unwrap();
    assert!(
        !command(d, "old.wav", &base)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read(d.join("old.wav")).unwrap(), b"preserve");
}

#[test]
fn the_catalog_example_runs_on_a_score_made_with_new() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let step = |args: &[&str]| {
        let out = common::phyzome(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    step(&[
        "new",
        "s.json",
        r#"{"title":"Preview example","bpm":80,"bars":10,"layers":[{"id":"chords","voice":"velvet"}]}"#,
    ]);
    step(&[
        "edit",
        "s.json",
        r#"{"op":"pattern","pattern":{"layer":"chords","start":32,"end":36,"step":4,"chord":[50,57,62,65],"gate":1,"vel":70}}"#,
    ]);
    let example = step(&["musician"])["preview"]["example"].to_string();
    let out = step(&["preview", "s.json", "p.wav", &example]);
    assert_eq!(out["command"], "preview");
    assert!(out["frames"].as_u64().unwrap() > 0);
    assert!(fs::metadata(dir.join("p.wav")).unwrap().len() > 44);
}

/// A single recording is printed up to full scale, so it can be auditioned there
/// too, in the same words. Past it, and beside another layer, it is refused.
#[test]
fn a_loud_single_recording_plays_as_it_prints() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let answer = |args: &[&str]| -> (bool, Value) {
        let out = common::phyzome(d).args(args).output().unwrap();
        let ok = out.status.success();
        let text = if ok { &out.stdout } else { &out.stderr };
        (ok, serde_json::from_slice(text).unwrap())
    };
    // 16 bits hold the most negative word, and here the wave reaches it.
    let words = (0..48_000).map(|i| {
        let x = (i as f64 * 440. * std::f64::consts::TAU / 48_000.).sin() * 33_000.;
        x.clamp(-32_768., 32_000.) as i16
    });
    let data: Vec<u8> = words
        .flat_map(|x| [x, x])
        .flat_map(i16::to_le_bytes)
        .collect();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    wav.extend(48_000u32.to_le_bytes());
    wav.extend(192_000u32.to_le_bytes());
    wav.extend(b"\x04\0\x10\0data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    fs::write(d.join("loud.wav"), wav).unwrap();
    let layer = |id: &str, voice: &str, notes: Value| {
        json!({"id":id,"voice":voice,"gain":1,"pan":0,"tone":0.5,"space":0,
            "mute":false,"notes":notes,"automation":[]})
    };
    let score = |layers: Value| {
        let p = json!({"version":1,"title":"Loud","seed":0,"bpm":120,"beats":2,"layers":layers});
        fs::write(d.join("p.json"), p.to_string()).unwrap();
    };
    score(json!([layer("tape", "audio", json!([]))]));
    let (ok, asset) = answer(&["audio", "import", "p.json", "loud.wav"]);
    assert!(ok, "{asset}");
    let clip = json!({"source":asset["source"],"converted":asset["converted"],"start":0,"to":1});
    let add = json!({"op":"clip","layer":"tape","change":{"action":"add","clip":clip}}).to_string();
    let (ok, said) = answer(&["edit", "p.json", &add]);
    assert!(ok, "{said}");
    let (ok, said) = answer(&["render", "p.json", "print"]);
    assert!(ok, "{said}");
    let ask = |edits: Value| json!({"layer":"tape","start":0,"end":1,"loops":1,"edits":edits,"join_ms":0});
    let (ok, said) = answer(&["preview", "p.json", "same.wav", &ask(json!([])).to_string()]);
    assert!(ok, "{said}");
    let (print, heard) = (
        fs::read(d.join("print/mix.wav")).unwrap(),
        fs::read(d.join("same.wav")).unwrap(),
    );
    assert_eq!(print[44..44 + 24_000 * 6], heard[44..]);
    assert!(heard[44..].as_chunks::<3>().0.contains(&[0, 0, 0x80]));

    let louder = ask(json!([{"frame":4800,"param":"gain","value":1.5}])).to_string();
    let (ok, said) = answer(&["preview", "p.json", "louder.wav", &louder]);
    assert!(
        !ok && said["error"]
            .as_str()
            .unwrap()
            .contains("exceeds safe range"),
        "{said}"
    );

    let mut both: Value = serde_json::from_slice(&fs::read(d.join("p.json")).unwrap()).unwrap();
    let hit = json!([{"beat":1.5,"len":0.1,"key":40,"vel":10}]);
    both["layers"]
        .as_array_mut()
        .unwrap()
        .push(layer("hit", "kick", hit));
    fs::write(d.join("p.json"), both.to_string()).unwrap();
    let up = ask(json!([{"frame":4800,"param":"gain","value":1.05}])).to_string();
    let (ok, said) = answer(&["preview", "p.json", "both.wav", &up]);
    assert!(!ok, "{said}");
}
