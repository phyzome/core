//! The `chop` op: a line of slices becomes ordinary clips, checked on the
//! clips it writes and on the frames they print.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.success(),
        ok,
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

const FRAMES: usize = 96_000;

/// Two seconds in which every frame is another word: one bar at 120 BPM.
fn setup(dir: &Path, bpm: f64) -> Value {
    let bytes = (FRAMES * 3) as u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(48_000u32.to_le_bytes());
    wav.extend(144_000u32.to_le_bytes());
    wav.extend(b"\x03\0\x18\0data");
    wav.extend(bytes.to_le_bytes());
    for i in 0..FRAMES as i32 {
        wav.extend_from_slice(&(1000 + 40 * i).to_le_bytes()[..3]);
    }
    fs::write(dir.join("in.wav"), wav).unwrap();
    let new = json!({"title":"Chop","bpm":bpm,"beats":8,"layers":[
        {"id":"brk","voice":"audio"},{"id":"kick","voice":"thump"}]});
    cli(dir, &["new", "p", &new.to_string()], true);
    cli(dir, &["audio", "import", "p", "in.wav"], true)
}

fn chop(asset: &Value, fields: Value) -> String {
    let mut chop = json!({"layer":"brk","source":asset["source"],"converted":asset["converted"],
        "to":2,"fade_in":0,"fade_out":0});
    chop.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    json!({"op":"chop","chop":chop}).to_string()
}

fn clips(dir: &Path) -> Vec<Value> {
    let p: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    p["layers"][0]["clips"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The mix's left words.
fn mix(dir: &Path) -> Vec<i32> {
    let out = tempfile::tempdir_in(dir).unwrap();
    let print = out.path().join("o");
    cli(dir, &["render", "p", print.to_str().unwrap()], true);
    fs::read(print.join("mix.wav")).unwrap()[44..]
        .as_chunks::<6>()
        .0
        .iter()
        .map(|f| i32::from_le_bytes([0, f[0], f[1], f[2]]) >> 8)
        .collect()
}

fn word(frame: usize) -> i32 {
    1000 + 40 * frame as i32
}

fn refused(dir: &Path, asset: &Value, fields: Value, why: &str) {
    let before = fs::read(dir.join("p")).unwrap();
    let e = cli(dir, &["edit", "p", &chop(asset, fields.clone())], false);
    let e = e["error"].as_str().unwrap();
    assert!(e.contains(why), "{fields}: {e}");
    assert_eq!(before, fs::read(dir.join("p")).unwrap());
}

#[test]
fn slices_play_from_their_step_and_fill_their_length() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 120.);
    // The same tempo as the recording: tape speed one, so every frame is exact.
    let line = "8/4 0/2 -/2 4/4r 12/4";
    cli(
        dir,
        &[
            "edit",
            "p",
            &chop(&asset, json!({"bpm":120,"bar":16,"pattern":[line]})),
        ],
        true,
    );
    let out = mix(dir);
    const S: usize = 6000;
    for (at, from, steps) in [(0, 8, 4), (4, 0, 2), (12, 12, 4)] {
        for i in 0..steps * S {
            assert_eq!(out[at * S + i], word(from * S + i), "step {at} frame {i}");
        }
    }
    assert!(out[6 * S..8 * S].iter().all(|x| *x == 0));
    for i in 0..4 * S {
        assert_eq!(out[8 * S + i], word(8 * S - 1 - i));
    }
    assert!(out[16 * S..].iter().all(|x| *x == 0));
}

#[test]
fn the_break_follows_the_score_and_a_tempo_map() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 172.);
    let request = |pattern: Value| chop(&asset, json!({"bpm":120,"pattern":pattern}));
    let line = "0/4 4/3 7/1 8/2*3 10/6";
    cli(dir, &["edit", "p", &request(json!([line, line]))], true);
    let check = |frame: &dyn Fn(f64) -> f64| {
        let clips = clips(dir);
        assert_eq!(clips.len(), 14);
        let mut before = 0;
        for c in &clips {
            let start = frame(c["beat"].as_f64().unwrap()).round() as usize;
            let span = c["to"].as_f64().unwrap() - c["from"].as_f64().unwrap();
            let len = (span * 48_000. / c["speed"].as_f64().unwrap()).round() as usize;
            // Each starts where the last one ends, or a frame later.
            assert!(
                (0..=1).contains(&(start as i64 - before)),
                "{start} {before}"
            );
            before = (start + len) as i64;
        }
    };
    check(&|b| b * 60. * 48_000. / 172.);
    assert!((clips(dir)[0]["speed"].as_f64().unwrap() - 172. / 120.).abs() < 1e-3);
    let tempo = r#"{"op":"tempo","bpm":172,"tempo_map":[{"beat":4,"bpm":86}]}"#;
    cli(dir, &["edit", "p", tempo], true);
    cli(dir, &["edit", "p", &request(json!([line, line]))], true);
    check(&|b| (b.min(4.) + 2. * (b - 4.).max(0.)) * 60. * 48_000. / 172.);
    assert!((clips(dir)[13]["speed"].as_f64().unwrap() - 86. / 120.).abs() < 1e-3);
}

#[test]
fn rolls_bend_swell_and_a_tape_stop_slows_down() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 120.);
    cli(
        dir,
        &[
            "edit",
            "p",
            &chop(
                &asset,
                json!({"bpm":120,"gain":0.5,"pattern":[
            "4/4*8^< 4/4*5_> 0/2p-12v0.5 0/2p+7 8/4t"]}),
            ),
        ],
        true,
    );
    let clips = clips(dir);
    assert_eq!(clips.len(), 16);
    let get = |i: usize, key: &str| clips[i][key].as_f64().unwrap();
    for (i, beat) in [(0, 0.), (1, 0.125), (7, 0.875), (8, 1.), (9, 1.2)] {
        assert!((get(i, "beat") - beat).abs() < 1e-9);
    }
    let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
    assert!(close(get(0, "speed"), 1.) && close(get(7, "speed"), 2.));
    assert!(close(get(8, "speed"), 1.) && close(get(12, "speed"), 0.5));
    assert!(close(get(0, "gain"), 0.5 * 0.35) && close(get(7, "gain"), 0.5));
    assert!(close(get(8, "gain"), 0.5) && close(get(12, "gain"), 0.5 * 0.25));
    assert!(close(get(13, "speed"), 0.5) && close(get(13, "gain"), 0.25));
    assert!(close(get(14, "speed"), (7f64 / 12.).exp2()));
    assert_eq!(
        clips[15]["speed_curve"],
        json!([{"at":0.0,"value":1.0},{"at":1.0,"value":0.0625}])
    );
    // The stop fills its beat: sound to its last frames, silence after.
    let out = mix(dir);
    assert!(out[4 * 24_000 - 50] != 0 && out[4 * 24_000] == 0);
}

#[test]
fn slices_come_from_a_list_or_a_name_in_any_recording() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 100.);
    cli(
        dir,
        &[
            "edit",
            "p",
            &chop(
                &asset,
                json!({"step":0.5,"at":[0.1,0.75,1.2],"names":{"hit":0.33},
            "beat":1,"pattern":["2 hit 0 1/2"]}),
            ),
        ],
        true,
    );
    let clips = clips(dir);
    let from: Vec<f64> = clips.iter().map(|c| c["from"].as_f64().unwrap()).collect();
    assert_eq!(from, [1.2, 0.33, 0.1, 0.75]);
    let beats: Vec<f64> = clips.iter().map(|c| c["beat"].as_f64().unwrap()).collect();
    assert_eq!(beats, [1., 1.5, 2., 2.5]);
    // No tempo given: the recording's own speed.
    assert!(clips.iter().all(|c| c["speed"].as_f64().unwrap() == 1.));
    // A slice stops at the end of the recording.
    cli(
        dir,
        &[
            "edit",
            "p",
            &chop(
                &asset,
                json!({"names":{"late":1.9},"beat":0,"pattern":["late/16"]}),
            ),
        ],
        true,
    );
    assert_eq!(self::clips(dir).last().unwrap()["to"], 2.);
}

#[test]
fn chopping_again_replaces_only_its_own_passage() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 120.);
    let run = |beat: f64, line: &str| {
        let op = chop(&asset, json!({"bpm":120,"beat":beat,"pattern":[line]}));
        cli(dir, &["edit", "p", &op], true);
    };
    run(0., "0/4 4/4 8/4 12/4");
    run(4., "0/4 4/4 8/4 12/4");
    let kept = clips(dir)[4..].to_vec();
    run(0., "0/8 8/8*2");
    let now = clips(dir);
    assert_eq!(now.len(), 7);
    assert_eq!(now[..4], kept);
    run(0., "-/16");
    assert_eq!(clips(dir), kept);
    cli(dir, &["undo", "p"], true);
    assert_eq!(clips(dir), now);
}

#[test]
fn refusals_name_the_line_and_the_token() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let asset = setup(dir, 120.);
    for (fields, why) in [
        (
            json!({"bpm":120,"pattern":["0/4","0/4 9x/2"]}),
            "pattern[1] token 1 (9x/2): \"9x\" is neither a slice number nor in names; marks such as r come after a length",
        ),
        (
            json!({"bpm":120,"pattern":["99"]}),
            "slice 99 starts at 12.375 seconds, outside",
        ),
        (json!({"pattern":["1"]}), "a slice number needs bpm or at"),
        (
            json!({"at":[0],"pattern":["1"]}),
            "slice 1 is not in at, which has 1",
        ),
        (
            json!({"bpm":120,"bar":16,"pattern":["0/15"]}),
            "pattern[0] is 15 steps long, and bar asks for 16",
        ),
        (
            json!({"bpm":120,"pattern":["0/33"]}),
            "after the score's end at beat 8",
        ),
        (json!({"bpm":120,"pattern":[" "]}), "pattern[0] is empty"),
        (json!({"bpm":120,"pattern":[]}), "1 to 256 lines"),
        (
            json!({"bpm":120,"pattern":["0/1p60"]}),
            "the tape speed must be in",
        ),
        (json!({"bpm":120,"pattern":["0/1v9"]}), "gain must be in"),
        (
            json!({"bpm":120,"to":0,"pattern":["0"]}),
            "outside from 0 to 0",
        ),
        (
            json!({"bpm":120,"layer":"kick","pattern":["0"]}),
            "chop requires voice audio",
        ),
        (
            json!({"bpm":120,"names":{"1a":0},"pattern":["0"]}),
            "must match",
        ),
        (
            json!({"bpm":120,"step":0.015625,"pattern":["0/0.001"]}),
            "shorter than one frame",
        ),
        (
            json!({"bpm":120,"speeds":1,"pattern":["0"]}),
            "unknown field",
        ),
        (
            json!({"bpm":120,"step":0.015625,"pattern":[("0/1*64 ".repeat(38))]}),
            "clips",
        ),
    ] {
        refused(dir, &asset, fields, why);
    }
}
