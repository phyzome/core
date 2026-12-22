//! The size limits: six minutes, 32 layers, 2,048 clips in a layer, and how
//! much one print may write.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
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

fn error(dir: &Path, args: &[&str]) -> String {
    run(dir, args, false)["error"].as_str().unwrap().to_owned()
}

fn layers(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| json!({"id":format!("l{i}"),"voice":"tick","space":0}))
        .collect()
}

/// A mono recording of `frames` words: a ramp, so that every frame is known.
fn recording(dir: &Path, frames: usize) -> Value {
    let bytes = (frames * 2) as u32;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + bytes).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(48_000u32.to_le_bytes());
    wav.extend(96_000u32.to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(bytes.to_le_bytes());
    for i in 0..frames {
        wav.extend((1 + i as i16 % 9000).to_le_bytes());
    }
    fs::write(dir.join("in.wav"), wav).unwrap();
    run(dir, &["audio", "import", "p", "in.wav"], true)
}

#[test]
fn six_minutes_print_to_their_last_beat() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let new = |beats: f64| {
        json!({"title":"Long","bpm":60,"beats":beats,"layers":[{"id":"a","voice":"tick","space":0}]}).to_string()
    };
    assert!(error(dir, &["new", "p", &new(360.5)]).contains("360 seconds"));
    run(dir, &["new", "p", &new(360.)], true);
    let hit = json!({"op":"insert","layer":"a","note":{"beat":359,"len":1,"key":60,"vel":100}});
    run(dir, &["edit", "p", &hit.to_string()], true);
    run(dir, &["render", "p", "out"], true);
    let mix = fs::read(dir.join("out/mix.wav")).unwrap();
    assert_eq!(mix.len(), 44 + 364 * 48_000 * 6);
    let at = 44 + 359 * 48_000 * 6;
    assert!(mix[44..at].iter().all(|b| *b == 0));
    assert!(mix[at..at + 48_000].iter().any(|b| *b != 0));
    // Everything that reads a print takes one this long.
    let request = r#"{"seconds":364,"ceiling_dbtp":-1}"#;
    run(dir, &["fit", "p", request], true);
    run(dir, &["deliver", "p", "d.wav", request], true);
    assert_eq!(
        fs::metadata(dir.join("d.wav")).unwrap().len(),
        44 + 364 * 48_000 * 6
    );
    run(dir, &["diagnose", "p", "out/mix.wav"], true);
    let outline = &run(dir, &["levels", "p"], true)["layers"][0]["outline"];
    assert_eq!(outline.as_array().unwrap().len(), 364);
}

#[test]
fn a_print_too_large_is_refused_before_any_work() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let new = |n: usize, beats: usize| {
        json!({"title":"Wide","bpm":60,"beats":beats,"layers":layers(n)}).to_string()
    };
    run(dir, &["new", "fits", &new(32, 300)], true);
    run(dir, &["new", "p", &new(28, 360)], true);
    let before = fs::read(dir.join("p")).unwrap();
    let one = r#"{"op":"add_layer","id":"more","voice":"tick"}"#;
    run(dir, &["edit", "p", one], true);
    let two = r#"{"op":"add_layer","id":"yet","voice":"tick"}"#;
    let why = error(dir, &["edit", "p", two]);
    for part in [
        "30 layers",
        "360 seconds",
        "3.03 GiB",
        "shorten the score or use fewer layers",
    ] {
        assert!(why.contains(part), "{why}");
    }
    run(dir, &["undo", "p"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), before);
}

#[test]
fn a_layer_takes_2048_clips_and_plays_the_last() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let new = json!({"title":"Cuts","bpm":60,"beats":30,"layers":[{"id":"tape","voice":"audio"}]});
    run(dir, &["new", "p", &new.to_string()], true);
    let asset = recording(dir, 480);
    let clip = json!({"source":asset["source"],"converted":asset["converted"],"start":0,"to":0.01});
    run(
        dir,
        &[
            "edit",
            "p",
            &json!({"op":"clip","layer":"tape","change":{"action":"add","clip":clip}}).to_string(),
        ],
        true,
    );
    let repeat = |index: usize, count: usize| json!({"op":"clip","layer":"tape","change":{"action":"repeat","index":index,"count":count}});
    let mut ops: Vec<Value> = (0..8).map(|i| repeat(i * 255, 255)).collect();
    ops.push(repeat(2040, 7));
    run(dir, &["edit", "p", &json!(ops).to_string()], true);
    assert!(error(dir, &["edit", "p", &repeat(0, 1).to_string()]).contains("at most 2048 clips"));
    run(dir, &["render", "p", "out"], true);
    let mix = fs::read(dir.join("out/mix.wav")).unwrap();
    let pcm = mix[44..].as_chunks::<{ 480 * 6 }>().0;
    assert!(pcm[..2048].iter().all(|c| *c == pcm[0]));
    assert!(pcm[2048].iter().all(|b| *b == 0));
}
