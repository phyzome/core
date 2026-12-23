//! Audio-only projects through the CLI. All audio, history and cache entries
//! belong to the individual test's disposable directory.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn cli(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(if ok { 0 } else { 1 }),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap();
    assert_eq!(reply["ok"], ok);
    if !ok {
        assert!(out.stdout.is_empty());
        assert!(reply["error"].is_string());
    }
    reply
}

fn edit(dir: &Path, change: Value, ok: bool) {
    let request = json!([{"op":"clip","layer":"tape","change":change}]);
    cli(dir, &["edit", "p", &request.to_string()], ok);
}

// Distinct stereo words at both ends, no silent padding. Peaks below 0.5.
fn source() -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    wav.extend(288_036_u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(48_000_u32.to_le_bytes());
    wav.extend(288_000_u32.to_le_bytes());
    wav.extend(6_u16.to_le_bytes());
    wav.extend(24_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(288_000_u32.to_le_bytes());
    for i in 0_i32..48_000 {
        for word in [1_000_000 + 53 * i, -2_000_000 - 17 * i] {
            wav.extend_from_slice(&word.to_le_bytes()[..3]);
        }
    }
    wav
}

fn setup(dir: &Path, to: f64) -> Value {
    setup_with(dir, to, source())
}

fn setup_with(dir: &Path, to: f64, wav: Vec<u8>) -> Value {
    let score = json!({
        "version":1,"title":"Tape","bpm":120,"beats":2,"seed":17,
        "layers":[{"id":"tape","voice":"audio","gain":1,"pan":0,"space":0,
                   "tone":0.5,"mute":false,"notes":[],"automation":[]}]
    });
    fs::write(dir.join("p"), score.to_string()).unwrap();
    fs::write(dir.join("one.wav"), wav).unwrap();
    let imported = cli(dir, &["audio", "import", "p", "one.wav"], true);
    let clip = json!({
        "source":imported["source"],"converted":imported["converted"],"start":0,"to":to
    });
    edit(dir, json!({"action":"add","clip":clip}), true);
    clip
}

#[test]
fn mapped_clip_beat_is_exact_and_split_uses_the_same_clock() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.125);
    edit(dir, json!({"action":"move","index":0,"beat":1.5}), true);
    let op = json!({"op":"tempo","bpm":120,"tempo_map":[{"beat":1,"bpm":90}]});
    cli(dir, &["edit", "p", &op.to_string()], true);
    let printed = |name| {
        let print = cli(dir, &["render", "p", name], true);
        assert_eq!(print["frames"], 56000);
        fs::read(dir.join(name).join("mix.wav")).unwrap()
    };
    let before = printed("before");
    let pcm = &before[44..];
    assert!(pcm[..40000 * 6].iter().all(|b| *b == 0));
    same_pcm(&pcm[40000 * 6..46000 * 6], &source()[44..44 + 6000 * 6]);
    let events = |seek| {
        let req = json!({"beats_per_bar":4,"export":{"seek_frame":seek,"offset_frames":100}});
        cli(dir, &["cues", "p", &req.to_string()], true)["export"]["events"].clone()
    };
    for (seek, frame, trim) in [(39999, 101, 0), (40000, 100, 0), (40010, 100, 10)] {
        assert_eq!(
            events(seek),
            json!([{"kind":"clip","layer":"tape","index":0,"absolute_frame":40000,
                "frame":frame,"trim_frames":trim,"end_frame":46100-seek}])
        );
        same_pcm(
            &pcm[(seek + frame - 100) * 6..46000 * 6],
            &source()[44 + trim * 6..44 + 6000 * 6],
        );
    }
    assert_eq!(events(46000), json!([]));
    edit(dir, json!({"action":"split","index":0,"at":0.875}), true);
    same_pcm(&printed("after")[44..], pcm);
    assert_eq!(events(42000)[0]["index"], 1);
    assert_eq!(events(42000)[0]["trim_frames"], 0);
}

#[test]
fn cue_export_seek_inside_reversed_clip_matches_rendered_pcm() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.5);
    edit(
        dir,
        json!({"action":"trim","index":0,"from":0.25,"to":0.5}),
        true,
    );
    edit(dir, json!({"action":"move","index":0,"start":0.125}), true);
    edit(dir, json!({"action":"set","index":0,"reverse":true}), true);
    let wav = source();
    // Printed frames 6000..18000 play source frames 23999 down to 12000.
    let mut reversed = Vec::with_capacity(12000 * 6);
    for frame in wav[44 + 12000 * 6..44 + 24000 * 6].rchunks_exact(6) {
        reversed.extend_from_slice(frame);
    }
    let mut expected = vec![0u8; 48000 * 6];
    expected[6000 * 6..18000 * 6].copy_from_slice(&reversed);
    let pcm = stem(dir, "backward");
    same_pcm(&pcm, &expected);
    let offset = 100_usize;
    let events = |seek: usize| {
        let req = json!({"beats_per_bar":4,"export":{"seek_frame":seek,"offset_frames":offset}});
        cli(dir, &["cues", "p", &req.to_string()], true)["export"]["events"].clone()
    };
    for (seek, frame, trim, end_frame) in [
        (5999, 101, 0, 12101),
        (6000, 100, 0, 12100),
        (6001, 100, 1, 12099),
        (9000, 100, 3000, 9100),
        (17999, 100, 11999, 101),
    ] {
        assert_eq!(
            events(seek),
            json!([{"kind":"clip","layer":"tape","index":0,"absolute_frame":6000,
                "frame":frame,"trim_frames":trim,"end_frame":end_frame}])
        );
        let first = seek + frame - offset;
        let end = seek + end_frame - offset;
        assert_eq!(first, 6000 + trim);
        assert_eq!(end, 18000);
        same_pcm(&pcm[first * 6..end * 6], &reversed[trim * 6..]);
    }
    assert_eq!(events(18000), json!([]));
}

#[test]
fn cue_export_seek_inside_double_speed_clip_matches_rendered_pcm() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1.0);
    edit(dir, json!({"action":"set","index":0,"speed":2}), true);
    edit(dir, json!({"action":"move","index":0,"start":0.25}), true);
    let wav = source();
    // At 2x, printed frames 12000..36000 play source frames 0, 2, ... 47998.
    let mut fast = Vec::with_capacity(24000 * 6);
    for frame in wav[44..].as_chunks::<6>().0.iter().step_by(2) {
        fast.extend_from_slice(frame);
    }
    let mut expected = vec![0u8; 48000 * 6];
    expected[12000 * 6..36000 * 6].copy_from_slice(&fast);
    let pcm = stem_frames(dir, "fast", 48000);
    // A millisecond at either end of the recording is a little off, because the
    // filter has frames on one side only there.
    for edge in [12000, 36000 - 48] {
        let near = edge * 6..(edge + 48) * 6;
        for i in edge..edge + 48 {
            assert!((word(&pcm, i, 0) - word(&expected, i, 0)).abs() < 200);
            assert!((word(&pcm, i, 1) - word(&expected, i, 1)).abs() < 200);
        }
        expected[near.clone()].copy_from_slice(&pcm[near]);
    }
    same_pcm(&pcm, &expected);
    let fast = &expected[12000 * 6..36000 * 6];
    let offset = 100_usize;
    let events = |seek: usize| {
        let req = json!({"beats_per_bar":4,"export":{"seek_frame":seek,"offset_frames":offset}});
        cli(dir, &["cues", "p", &req.to_string()], true)["export"]["events"].clone()
    };
    for (seek, frame, trim, end_frame) in [
        (11999, 101, 0, 24101),
        (12000, 100, 0, 24100),
        (12001, 100, 1, 24099),
        (18000, 100, 6000, 18100),
        (35999, 100, 23999, 101),
    ] {
        assert_eq!(
            events(seek),
            json!([{"kind":"clip","layer":"tape","index":0,"absolute_frame":12000,
                "frame":frame,"trim_frames":trim,"end_frame":end_frame}])
        );
        let first = seek + frame - offset;
        let end = seek + end_frame - offset;
        assert_eq!(first, 12000 + trim);
        assert_eq!(end, 36000);
        same_pcm(&pcm[first * 6..end * 6], &fast[trim * 6..]);
    }
    assert_eq!(events(36000), json!([]));
}

#[test]
fn cue_export_seek_inside_repeated_clips_pins_rows_and_matches_rendered_pcm() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.5);
    edit(
        dir,
        json!({"action":"trim","index":0,"from":0.25,"to":0.5}),
        true,
    );
    edit(dir, json!({"action":"set","index":0,"speed":2}), true);
    edit(dir, json!({"action":"move","index":0,"start":0.125}), true);
    edit(dir, json!({"action":"repeat","index":0,"count":2}), true);
    let wav = source();
    // Each 6000-frame tile plays source frames 12000, 12002, ... 23998.
    let mut tile = Vec::with_capacity(6000 * 6);
    for frame in wav[44 + 12000 * 6..44 + 24000 * 6]
        .as_chunks::<6>()
        .0
        .iter()
        .step_by(2)
    {
        tile.extend_from_slice(frame);
    }
    let mut expected = vec![0u8; 48000 * 6];
    for copy in 0..3_usize {
        let at = (6000 + copy * 6000) * 6;
        expected[at..at + tile.len()].copy_from_slice(&tile);
    }
    let pcm = stem(dir, "repeat");
    same_pcm(&pcm, &expected);
    let offset = 100_usize;
    let events = |seek: usize| {
        let req = json!({"beats_per_bar":4,"export":{"seek_frame":seek,"offset_frames":offset}});
        cli(dir, &["cues", "p", &req.to_string()], true)["export"]["events"].clone()
    };
    let check = |seek: usize, wanted: Value| -> Vec<usize> {
        let actual = events(seek);
        assert_eq!(actual, wanted, "seek {seek}");
        let rows = actual.as_array().unwrap();
        for row in rows {
            let index = row["index"].as_u64().unwrap() as usize;
            let start = 6000 + index * 6000;
            let trim = row["trim_frames"].as_u64().unwrap() as usize;
            let first = seek + row["frame"].as_u64().unwrap() as usize - offset;
            let end = seek + row["end_frame"].as_u64().unwrap() as usize - offset;
            assert_eq!(row["absolute_frame"].as_u64().unwrap() as usize, start);
            assert_eq!(first, start + trim);
            assert_eq!(end, start + 6000);
            same_pcm(&pcm[first * 6..end * 6], &tile[trim * 6..]);
        }
        rows.iter()
            .map(|row| row["index"].as_u64().unwrap() as usize)
            .collect()
    };
    // Seeking inside the first tile keeps all three rows and their indices.
    assert_eq!(
        check(
            9000,
            json!([
                {"kind":"clip","layer":"tape","index":0,"absolute_frame":6000,
                    "frame":100,"trim_frames":3000,"end_frame":3100},
                {"kind":"clip","layer":"tape","index":1,"absolute_frame":12000,
                    "frame":3100,"trim_frames":0,"end_frame":9100},
                {"kind":"clip","layer":"tape","index":2,"absolute_frame":18000,
                    "frame":9100,"trim_frames":0,"end_frame":15100}
            ])
        ),
        vec![0_usize, 1, 2]
    );
    // At a tile boundary the ended copy drops out; the next starts untrimmed.
    assert_eq!(
        check(
            12000,
            json!([
                {"kind":"clip","layer":"tape","index":1,"absolute_frame":12000,
                    "frame":100,"trim_frames":0,"end_frame":6100},
                {"kind":"clip","layer":"tape","index":2,"absolute_frame":18000,
                    "frame":6100,"trim_frames":0,"end_frame":12100}
            ])
        ),
        vec![1_usize, 2]
    );
    // Seeking inside the second and third tiles drops the copies already past.
    assert_eq!(
        check(
            15000,
            json!([
                {"kind":"clip","layer":"tape","index":1,"absolute_frame":12000,
                    "frame":100,"trim_frames":3000,"end_frame":3100},
                {"kind":"clip","layer":"tape","index":2,"absolute_frame":18000,
                    "frame":3100,"trim_frames":0,"end_frame":9100}
            ])
        ),
        vec![1_usize, 2]
    );
    assert_eq!(
        check(
            18000,
            json!([
                {"kind":"clip","layer":"tape","index":2,"absolute_frame":18000,
                    "frame":100,"trim_frames":0,"end_frame":6100}
            ])
        ),
        vec![2_usize]
    );
    assert_eq!(
        check(
            21000,
            json!([
                {"kind":"clip","layer":"tape","index":2,"absolute_frame":18000,
                    "frame":100,"trim_frames":3000,"end_frame":3100}
            ])
        ),
        vec![2_usize]
    );
    assert_eq!(check(24000, json!([])), Vec::<usize>::new());
}

#[test]
fn tempo_map_ramp_clip_splits_and_repeats_in_elapsed_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.125);
    edit(dir, json!({"action":"move","index":0,"beat":1}), true);
    let op = json!({"op":"tempo","bpm":120,"tempo_map":[
        {"beat":0,"bpm":120,"curve":"ramp"},{"beat":2,"bpm":240}]});
    cli(dir, &["edit", "p", &op.to_string()], true);
    // F(b) = 48000 ln(1 + b/2); playback stays at source speed.
    let mut expected = vec![0; 33271 * 6];
    let wav = source();
    let excerpt = &wav[44..44 + 6000 * 6];
    expected[19462 * 6..25462 * 6].copy_from_slice(excerpt);
    same_pcm(&stem_frames(dir, "ramp", 33271), &expected);
    edit(dir, json!({"action":"split","index":0,"at":0.5}), true);
    same_pcm(&stem_frames(dir, "split", 33271), &expected);
    cli(dir, &["undo", "p"], true);
    edit(dir, json!({"action":"repeat","index":0,"count":1}), true);
    expected[25462 * 6..31462 * 6].copy_from_slice(excerpt);
    same_pcm(&stem_frames(dir, "repeat", 33271), &expected);
}

#[test]
fn voice_processing_replaces_undoes_and_preserves_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut wav = source();
    for (i, frame) in wav[44..].as_chunks_mut::<6>().0.iter_mut().enumerate() {
        let x = (7_000_000. * (std::f64::consts::PI * i as f64 / 3.).sin()) as i32;
        frame[..3].copy_from_slice(&x.to_le_bytes()[..3]);
        frame[3..].copy_from_slice(&(-x).to_le_bytes()[..3]);
    }
    setup_with(dir, 0.2, wav.clone());
    let before = fs::read(dir.join("p")).unwrap();
    let dry = stem(dir, "dry");
    let apply = |settings: Value, ok| {
        let op = json!({"op":"voice_processing","layer":"tape","settings":settings});
        cli(dir, &["edit", "p", &op.to_string()], ok);
    };
    for bad in [
        json!({}),
        json!({"de_ess_db":null}),
        json!({"de_ess_db":-61}),
        json!({"ceiling_dbtp":0.01}),
        json!({"ceiling_dbtp":-1,"other":0}),
    ] {
        apply(bad, false);
        assert_eq!(before, fs::read(dir.join("p")).unwrap());
    }
    apply(json!({"de_ess_db":-24}), true);
    let soft = stem(dir, "soft");
    let level = |pcm: &[u8]| word(pcm, 4801, 0).abs() as f64 / 8388608.;
    assert!(level(&soft) < level(&dry) * 0.5);
    apply(json!({"ceiling_dbtp":-6}), true);
    let limited = stem(dir, "limited");
    assert!((0.41..0.44).contains(&level(&limited)));
    // No duck or common trim here: levels must match the largest printed
    // sample, not the dry peak or the higher intersample ceiling.
    let peak = (0..48_000)
        .flat_map(|i| [word(&limited, i, 0).abs(), word(&limited, i, 1).abs()])
        .max()
        .unwrap() as f64
        / 8_388_608.;
    let levels = cli(dir, &["levels", "p"], true);
    let reported = levels["layers"][0]["outline"][0]["peak"].as_f64().unwrap();
    assert!(
        (reported - peak).abs() <= 1. / 8_388_608.,
        "{reported} vs {peak}"
    );
    same_pcm(&limited, &stem(dir, "repeat"));
    same_pcm(
        &limited,
        &fs::read(dir.join("limited/mix.wav")).unwrap()[44..],
    );
    cli(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"clear_voice_processing","layer":"tape"}"#,
        ],
        true,
    );
    same_pcm(&dry, &stem(dir, "clear"));
    for (name, expected) in [("a", limited), ("b", soft), ("c", dry)] {
        cli(dir, &["undo", "p"], true);
        same_pcm(&expected, &stem(dir, name));
    }
    assert_eq!(before, fs::read(dir.join("p")).unwrap());
    assert_eq!(wav, fs::read(dir.join("one.wav")).unwrap());
}

#[test]
fn voice_processing_after_gain_and_pan_keys_before_duck_and_trim() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut wav = source();
    for (i, frame) in wav[44..].as_chunks_mut::<6>().0.iter_mut().enumerate() {
        let (amplitude, period) = if i < 9600 { (0.25, 48.) } else { (0.75, 6.) };
        let x = amplitude * (std::f64::consts::TAU * i as f64 / period).cos();
        let sample = (x * 8_388_608.).round() as i32;
        for channel in frame.as_chunks_mut::<3>().0 {
            channel.copy_from_slice(&sample.to_le_bytes()[..3]);
        }
    }
    let clip = setup_with(dir, 0.4, wav);
    let ops = json!([
        {"op":"add_layer","id":"bed","voice":"audio","gain":2,"pan":0,"tone":0.5,"space":0},
        {"op":"clip","layer":"bed","change":{"action":"add","clip":clip}},
        {"op":"set","layer":"tape","param":"gain","value":0.125},
        {"op":"set","layer":"tape","param":"pan","value":-0.5},
        {"op":"voice_processing","layer":"tape","settings":{"de_ess_db":-50}},
        {"op":"duck","layer":"tape","settings":{"layer":"bed","drop_db":12,"attack_ms":2,"release_ms":5}},
        {"op":"duck","layer":"bed","settings":{"layer":"tape","drop_db":12,"attack_ms":2,"release_ms":5}}
    ]);
    cli(dir, &["edit", "p", &ops.to_string()], true);

    // At 1 kHz the left key peaks at .0408: above the -30 dBFS gate
    // only before its own duck and the common trim. At 8 kHz it goes
    // from .1225 to ~.0234, so a pre-processing tap would keep ducking.
    let duck = 10_f64.powf(-12. / 20.);
    let render = |name: &str, expected: &str| {
        let out = common::phyzome(dir)
            .env("PHYZOME_CACHE_LOG", "1")
            .args(["render", "p", name])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let log: Value = serde_json::from_slice(&out.stderr).unwrap();
        let events = log["phyzome_cache"]["layers"].as_array().unwrap();
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        let trim = 10_f64.powf(report["common_trim_db"].as_f64().unwrap() / 20.);
        assert!((0.60..0.63).contains(&trim), "{trim}");
        let read = |id: &str| {
            assert!(
                events
                    .iter()
                    .any(|e| e["layer"] == id && e["pass"] == 1 && e["result"] == expected),
                "{events:?}"
            );
            let wav = fs::read(dir.join(name).join(format!("stems/{id}.wav"))).unwrap();
            wav[44..].to_vec()
        };
        let tape = read("tape");
        let bed = read("bed");
        let check = |pcm: &[u8], i, ch, target: f64| {
            let actual = word(pcm, i, ch) as f64 / 8_388_608.;
            assert!(
                (actual - target * trim).abs() < 0.005 * target * trim,
                "{name} frame {i} channel {ch}: {actual} vs {}",
                target * trim
            );
        };
        // Linked 2:1 reduction driven by the louder channel's 8 kHz RMS.
        let left = std::f64::consts::FRAC_PI_8.cos() * 2_f64.sqrt();
        let right = std::f64::consts::FRAC_PI_8.sin() * 2_f64.sqrt();
        let rms = 0.75 * 0.125 * left / 2_f64.sqrt();
        let reduction = (10_f64.powf(-50. / 20.) / rms).sqrt();
        for (ch, pan) in [left, right].into_iter().enumerate() {
            check(&tape, 4800, ch, 0.25 * 0.125 * pan * duck);
            check(&tape, 16800, ch, 0.75 * 0.125 * pan * reduction * duck);
            check(&bed, 4800, ch, 0.5 * duck);
            check(&bed, 16800, ch, 1.5);
        }
        (tape, bed)
    };
    let cold = render("cold", "miss");
    let warm = render("warm", "hit");
    same_pcm(&cold.0, &warm.0);
    same_pcm(&cold.1, &warm.1);
}

#[test]
fn single_stem_preserves_full_scale_signed_pcm() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut wav = source();
    for (i, x) in [7_885_292_i32, 7_969_178, 8_388_607, -8_388_608]
        .into_iter()
        .enumerate()
    {
        wav[44 + i * 3..47 + i * 3].copy_from_slice(&x.to_le_bytes()[..3]);
    }
    setup_with(dir, 1., wav.clone());
    same_pcm(&stem(dir, "print"), &wav[44..]);
    same_pcm(
        &fs::read(dir.join("print/mix.wav")).unwrap()[44..],
        &wav[44..],
    );
    edit(dir, json!({"action":"set","index":0,"gain":2}), true);
    let hot = stem(dir, "hot");
    same_pcm(&fs::read(dir.join("hot/mix.wav")).unwrap()[44..], &hot);
    let peak = (0..48000)
        .flat_map(|i| [word(&hot, i, 0), word(&hot, i, 1)])
        .map(i32::abs)
        .max()
        .unwrap();
    assert!((peak as f64 / 8388608. - 0.93).abs() < 1e-6);
    assert!(word(&hot, 1, 0) > 0 && word(&hot, 1, 1) < 0);
}

#[test]
fn zero_speed_batch_refuses_before_timing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.25);
    let original = fs::read(dir.join("p")).unwrap();
    for change in [
        json!({"action":"split","index":0,"at":0.1}),
        json!({"action":"repeat","index":0,"count":1}),
    ] {
        let batch = json!([
            {"op":"clip","layer":"tape","change":{"action":"set","index":0,"stretch":1.5,"speed":0}},
            {"op":"clip","layer":"tape","change":change}
        ]);
        let refusal = cli(dir, &["edit", "p", &batch.to_string()], false);
        assert!(refusal["error"].as_str().unwrap().contains("speed"));
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
    }
}

#[test]
fn split_nulls_and_repeat_tiles_printed_frames() {
    for (speed, reverse, shift) in [
        (1., false, 0.),
        (1., true, 0.49),
        (1.25, false, 0.49),
        (0.7, true, 0.49),
        (0.125, false, 0.),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        setup(dir, (1701. - shift) / 48000.);
        edit(
            dir,
            json!({"action":"trim","index":0,"from":shift/48000.,"to":(1701.-shift)/48000.}),
            true,
        );
        edit(
            dir,
            json!({"action":"move","index":0,"start":(12.+shift)/48000.}),
            true,
        );
        edit(
            dir,
            json!({"action":"set","index":0,"speed":speed,"reverse":reverse,"fade_in":0.001,"fade_out":0.001}),
            true,
        );
        let original = fs::read(dir.join("p")).unwrap();
        let dry = stem(dir, "dry");
        edit(
            dir,
            json!({"action":"split","index":0,"at":(517.-shift)/48000.}),
            true,
        );
        edit(
            dir,
            json!({"action":"split","index":1,"at":811./48000.}),
            true,
        );
        same_pcm(&stem(dir, "split"), &dry);
        for _ in 0..2 {
            cli(dir, &["undo", "p"], true);
        }
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
        edit(dir, json!({"action":"repeat","index":0,"count":2}), true);
        let n = (1701_f64 / speed).round() as usize;
        let mut expected = dry.clone();
        for i in 1..=2 {
            expected[(12 + i * n) * 6..(12 + (i + 1) * n) * 6]
                .copy_from_slice(&dry[72..(12 + n) * 6]);
        }
        same_pcm(&stem(dir, "repeat"), &expected);
    }
}

fn nested_tape(dir: &Path, speed: f64, reverse: bool, offset: usize, len: usize) -> Vec<u8> {
    setup(dir, 10. / 48000.);
    edit(
        dir,
        json!({"action":"set","index":0,"speed":speed,"reverse":reverse}),
        true,
    );
    let dry = stem(dir, "dry");
    for (index, cut) in [offset, offset + len].into_iter().enumerate() {
        edit(
            dir,
            json!({"action":"split","index":index,"at":cut as f64/48000.}),
            true,
        );
    }
    dry
}

#[test]
fn nested_tape_splits_reload_and_null() {
    for (speed, offset, len) in [
        (0.125, 7, 3),
        (0.125, 15, 4),
        (0.0625, 15, 3),
        (0.2, 9, 3),
        (0.35, 8, 5),
        (0.49, 6, 2),
        (0.5, 3, 4),
        (0.7, 4, 2),
        (1., 3, 4),
        (1.25, 3, 3),
        (2.5, 1, 2),
    ] {
        for reverse in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let dry = nested_tape(dir, speed, reverse, offset, len);
            same_pcm(&stem(dir, "nested"), &dry);
        }
    }
}

#[test]
fn nested_tape_reset_trims_at_old_speed_and_undo_restores_pcm() {
    for reverse in [false, true] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let dry = nested_tape(dir, 0.7, reverse, 4, 2);
        let split = fs::read(dir.join("p")).unwrap();
        let before: Value = serde_json::from_slice(&split).unwrap();
        // At 0.7x, printed edges 4, 6, 14 floor to source edges 2, 4, 9.
        for (index, offset, len, lo, hi) in [(1_usize, 4, 2, 2, 4), (2, 6, 8, 4, 9)] {
            let half = &before["layers"][0]["clips"][index];
            assert_eq!(half["tape_offset"], offset);
            assert_eq!(half["split_frames"], len);
            let (from, to) = if reverse {
                (10 - hi, 10 - lo)
            } else {
                (lo, hi)
            };
            for (field, speed, direction) in [("speed", 1.5, reverse), ("reverse", 0.7, !reverse)] {
                let value = if field == "speed" {
                    json!(speed)
                } else {
                    json!(direction)
                };
                edit(
                    dir,
                    json!({"action":"set","index":index,(field):value}),
                    true,
                );
                let score: Value =
                    serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
                let clip = &score["layers"][0]["clips"][index];
                assert!(clip.get("split_frames").is_none());
                assert!(clip.get("tape_offset").is_none());
                assert_eq!(clip["speed"], speed);
                assert_eq!(clip["reverse"], direction);
                for (edge, frame) in [("from", from), ("to", to)] {
                    assert_eq!(
                        (clip[edge].as_f64().unwrap() * 48000.).round(),
                        frame as f64
                    );
                }
                cli(dir, &["undo", "p"], true);
                assert_eq!(fs::read(dir.join("p")).unwrap(), split);
                same_pcm(&stem(dir, &format!("undo-{index}-{field}")), &dry);
            }
        }
    }
}

#[test]
fn tape_reclock_uses_disjoint_source_trims_on_both_halves() {
    for speed in [1.25_f64, 0.7] {
        for reverse in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            setup(dir, 7000. / 48000.);
            edit(
                dir,
                json!({"action":"set","index":0,"speed":speed,"reverse":reverse}),
                true,
            );
            edit(
                dir,
                json!({"action":"split","index":0,"at":1003./48000.}),
                true,
            );
            let split = fs::read(dir.join("p")).unwrap();
            let cut = (1003. * speed).floor();
            for index in 0..2 {
                for change in [
                    json!({"action":"set","index":index,"reverse":!reverse}),
                    json!({"action":"set","index":index,"pitch":2}),
                ] {
                    edit(dir, change, true);
                    let score: Value =
                        serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
                    let clip = &score["layers"][0]["clips"][index];
                    assert!(
                        clip.get("split_frames").is_none() && clip.get("tape_offset").is_none()
                    );
                    let edge = if (index == 0) ^ reverse { "to" } else { "from" };
                    assert_eq!(
                        (clip[edge].as_f64().unwrap() * 48000.).round(),
                        if reverse { 7000. - cut } else { cut }
                    );
                    cli(dir, &["undo", "p"], true);
                    assert_eq!(fs::read(dir.join("p")).unwrap(), split);
                }
            }
        }
    }
}

#[test]
fn invalid_split_add_refuses_before_reclock() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut clip = setup(dir, 0.25);
    let original = fs::read(dir.join("p")).unwrap();
    clip["split_frames"] = json!(1);
    for (from, reason) in [(0.25, "from..to"), (0.5, "to must be in")] {
        clip["from"] = json!(from);
        let batch = json!([
            {"op":"clip","layer":"tape","change":{"action":"add","clip":clip}},
            {"op":"clip","layer":"tape","change":{"action":"set","index":1,"speed":2}}
        ]);
        let refusal = cli(dir, &["edit", "p", &batch.to_string()], false);
        let error = refusal["error"].as_str().unwrap();
        assert!(error.contains("op 0") && error.contains(reason), "{error}");
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
    }
}

#[test]
fn invalid_split_fields_are_atomic() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let clip = setup(dir, 100. / 48000.);
    let original = fs::read(dir.join("p")).unwrap();
    for fields in [
        json!({"split_frames":0}),
        json!({"split_frames":17280001}),
        json!({"tape_offset":0}),
        json!({"split_frames":100,"tape_offset":1,"pitch":2}),
        json!({"split_frames":100,"tape_offset":17280000}),
        json!({"split_frames":100,"tape_offset":17279999}),
        json!({"split_frames":10}),
    ] {
        let mut bad = clip.clone();
        bad.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        edit(dir, json!({"action":"add","clip":bad}), false);
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
    }
}

#[test]
fn slow_transform_tiles_without_moving_the_declick() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1000. / 48000.);
    edit(
        dir,
        json!({"action":"set","index":0,"stretch":16,"reverse":true}),
        true,
    );
    let uncut = fs::read(dir.join("p")).unwrap();
    edit(
        dir,
        json!({"action":"split","index":0,"at":5./48000.}),
        false,
    );
    assert_eq!(fs::read(dir.join("p")).unwrap(), uncut);
    edit(
        dir,
        json!({"action":"split","index":0,"at":8007.4/48000.}),
        true,
    );
    let pcm = stem(dir, "joined");
    for channel in 0..2 {
        for i in [8006, 8007, 15999] {
            assert_eq!(word(&pcm, i, channel), 0, "{i}");
        }
        for i in [8005, 8008, 15998] {
            assert_ne!(word(&pcm, i, channel), 0, "{i}");
        }
    }
    edit(dir, json!({"action":"repeat","index":1,"count":1}), true);
    let repeated = stem(dir, "repeated");
    same_pcm(&repeated[16000 * 6..23993 * 6], &pcm[8007 * 6..16000 * 6]);
}

#[test]
fn preview_and_duck_follow_verified_audio_on_warm_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let clip = setup(dir, 1.);
    cli(
        dir,
        &[
            "preview",
            "p",
            "preview.wav",
            r#"{"layer":"tape","start":0,"end":2,"loops":1}"#,
        ],
        true,
    );
    let ops = json!([
        {"op":"add_layer","id":"key","voice":"audio"},
        {"op":"clip","layer":"key","change":{"action":"add","clip":clip}},
        {"op":"set","layer":"key","param":"gain","value":0.25},
        {"op":"duck","layer":"tape","settings":{"layer":"key","drop_db":12,"attack_ms":2,"release_ms":80}}
    ]);
    cli(dir, &["edit", "p", &ops.to_string()], true);
    let low = stem(dir, "ducked");
    let dry = source();
    let db = 20. * (word(&low, 24000, 0) as f64 / word(&dry[44..], 24000, 0) as f64).log10();
    assert!((db + 12.).abs() < 0.001);
    cli(
        dir,
        &[
            "edit",
            "p",
            r#"{"op":"set","layer":"key","param":"mute","value":true}"#,
        ],
        true,
    );
    same_pcm(&stem(dir, "muted"), &dry[44..]);
}

fn stem(dir: &Path, name: &str) -> Vec<u8> {
    stem_frames(dir, name, 48000)
}

fn stem_frames(dir: &Path, name: &str, frames: usize) -> Vec<u8> {
    let print = cli(dir, &["render", "p", name], true);
    assert_eq!(print["tail_seconds"], 0);
    let cues = cli(dir, &["cues", "p"], true);
    assert_eq!(cues["print"]["frames"], frames);
    cli(dir, &["diagnose", "p", &format!("{name}/mix.wav")], true);
    let wav = fs::read(dir.join(name).join("stems/tape.wav")).unwrap();
    assert_eq!(wav.len(), 44 + frames * 6);
    assert_eq!(&wav[36..40], b"data");
    wav[44..].to_vec()
}

fn same_pcm(actual: &[u8], expected: &[u8]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual
        .as_chunks::<6>()
        .0
        .iter()
        .zip(expected.as_chunks::<6>().0)
        .enumerate()
    {
        assert_eq!(a, b, "PCM24 frame {i}");
    }
}

#[test]
fn dry_print_audition_and_delivery_keep_every_word_without_a_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1.0);
    let wav = source();
    same_pcm(&stem(dir, "print"), &wav[44..]);
    cli(dir, &["audition", "p", "listen.wav", "{}"], true);
    cli(
        dir,
        &[
            "deliver",
            "p",
            "send.wav",
            r#"{"seconds":1,"fade_seconds":0}"#,
        ],
        true,
    );
    for path in ["print/mix.wav", "listen.wav", "send.wav"] {
        let printed = fs::read(dir.join(path)).unwrap();
        assert_eq!(printed.len(), wav.len(), "{path}");
        same_pcm(&printed[44..], &wav[44..]);
    }
}

#[test]
fn seconds_and_beats_place_the_first_and_last_frames() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.25);
    let wav = source();
    for (name, change, first) in [
        (
            "seconds",
            json!({"action":"move","index":0,"start":0.125}),
            6000,
        ),
        (
            "beats",
            json!({"action":"move","index":0,"beat":1.25}),
            30_000,
        ),
    ] {
        edit(dir, change, true);
        let pcm = stem(dir, name);
        let end = (first + 12_000) * 6;
        assert!(pcm[..first * 6].iter().all(|&b| b == 0));
        same_pcm(&pcm[first * 6..end], &wav[44..44 + 12_000 * 6]);
        assert!(pcm[end..].iter().all(|&b| b == 0));
    }
}

fn word(pcm: &[u8], frame: usize, channel: usize) -> i32 {
    let i = frame * 6 + channel * 3;
    i32::from_le_bytes([0, pcm[i], pcm[i + 1], pcm[i + 2]]) >> 8
}

#[test]
fn reverse_double_speed_and_linear_fades() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1.0);
    let wav = source();
    edit(dir, json!({"action":"set","index":0,"reverse":true}), true);
    let reversed = stem(dir, "backward");
    for (out, input) in reversed
        .as_chunks::<6>()
        .0
        .iter()
        .zip(wav[44..].rchunks_exact(6))
    {
        assert_eq!(out, input);
    }
    edit(
        dir,
        json!({"action":"set","index":0,"speed":2,"fade_in":0.1,"fade_out":0.05}),
        true,
    );
    let pcm = stem(dir, "fast");
    assert!(pcm[24_000 * 6..].iter().all(|&b| b == 0));
    // Within a millisecond of either end of the recording the filter has frames
    // on one side only, so a slope comes out a little off there.
    for i in 48..24_000 - 48 {
        let fade = (i as f64 / 4800.0)
            .min((23_999 - i) as f64 / 2400.0)
            .min(1.0);
        for ch in 0..2 {
            let sample = word(&wav[44..], 47_999 - 2 * i, ch);
            let expected = (f64::from(sample) * fade).round() as i32;
            assert!((word(&pcm, i, ch) - expected).abs() <= 1, "frame {i}");
        }
    }
}

/// Twice as fast, 18 kHz would be 36 kHz, which no file holds. It must not come
/// back as 12 kHz. What stays in range keeps its level, forward and backward.
#[test]
fn a_faster_tape_does_not_fold_what_is_too_high_back_down() {
    let tone = |hz: f64| {
        let mut wav = source();
        for (i, frame) in wav[44..].as_chunks_mut::<6>().0.iter_mut().enumerate() {
            let x = (std::f64::consts::TAU * hz * i as f64 / 48_000.).sin();
            let word = ((0.4 * 8_388_608. * x).round() as i32).to_le_bytes();
            frame[..3].copy_from_slice(&word[..3]);
            frame[3..].copy_from_slice(&word[..3]);
        }
        wav
    };
    for (hz, speed, kept) in [
        (18_000., 2., false),
        (23_000., 1.25, false),
        (7_000., 7., false),
        (5_000., 2., true),
        (15_000., 1.25, true),
        (220., 16., true),
    ] {
        for reverse in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            setup_with(dir, 1., tone(hz));
            edit(
                dir,
                json!({"action":"set","index":0,"speed":speed,"reverse":reverse}),
                true,
            );
            let pcm = stem(dir, "fast");
            let len = (48_000. / speed) as usize;
            let middle = 100..len - 100;
            let level = middle
                .clone()
                .map(|i| (f64::from(word(&pcm, i, 0)) / 8_388_608.).powi(2))
                .sum::<f64>()
                / middle.len() as f64;
            let level = 10. * (2. * level).max(1e-20).log10() - 20. * 0.4_f64.log10();
            let what = format!("{hz} Hz at {speed}, reverse {reverse}: {level:.2} dB");
            assert!(
                if kept {
                    level.abs() < 0.1
                } else {
                    level < -60.
                },
                "{what}"
            );
        }
    }
}

/// A room that still rings when the print ends is faded, not cut.
#[test]
fn a_recording_with_a_room_ends_at_zero() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1.);
    let lanes: Vec<_> = [("room_send", 1.), ("room_decay", 8.), ("room_level", 4.)]
        .map(|(param, value)| json!({"param":param,"points":[{"beat":0,"value":value}]}))
        .into();
    let mut score: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    score["layers"][0]["lanes"] = json!(lanes);
    fs::write(dir.join("p"), score.to_string()).unwrap();
    let request = r#"{"seconds":5.0,"ceiling_dbtp":0.0}"#;
    let reply = cli(dir, &["deliver", "p", "d.wav", request], true);
    assert_eq!(reply["ending"]["kind"], "print");
    assert_eq!(reply["ending"]["ends_at_zero"], true);
}

#[test]
fn each_clip_edit_undoes_to_identical_project_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut extra = setup(dir, 0.25);
    extra["start"] = json!(0.5);
    let original = fs::read(dir.join("p")).unwrap();
    for (change, count) in [
        (json!({"action":"add","clip":extra}), 2),
        (json!({"action":"remove","index":0}), 0),
        (json!({"action":"move","index":0,"beat":1}), 1),
        (json!({"action":"trim","index":0,"from":0.1,"to":0.2}), 1),
        (json!({"action":"split","index":0,"at":0.125}), 2),
        (json!({"action":"repeat","index":0,"count":3}), 4),
        (json!({"action":"set","index":0,"gain":0.5}), 1),
    ] {
        edit(dir, change, true);
        let modified = fs::read(dir.join("p")).unwrap();
        assert_ne!(modified, original);
        let score: Value = serde_json::from_slice(&modified).unwrap();
        let clips = score["layers"][0]["clips"].as_array();
        assert_eq!(clips.map_or(0, Vec::len), count);
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
}

#[test]
fn invalid_edits_leave_the_score_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.5);
    let original = fs::read(dir.join("p")).unwrap();
    for change in [
        json!({"action":"move","index":0,"beat":0,"start":0}),
        json!({"action":"move","index":0,"start":0.75}),
        json!({"action":"trim","index":0,"from":0.2,"to":0.2}),
        json!({"action":"split","index":0,"at":0.5}),
        json!({"action":"repeat","index":0,"count":0}),
        json!({"action":"remove","index":1}),
        json!({"action":"set","index":0,"speed":0}),
        json!({"action":"set","index":0,"gain":5}),
        json!({"action":"set","index":0,"fade_in":-0.1}),
        json!({"action":"set","index":0,"fade_out":0.6}),
        json!({"action":"set","index":0,"reverse":1}),
    ] {
        edit(dir, change, false);
        assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    }
}

#[test]
fn warm_cache_cannot_hide_missing_or_corrupt_assets() {
    for (field, extension) in [("source", "wav"), ("converted", "f32")] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let clip = setup(dir, 1.0);
        stem(dir, "cold");
        // common::phyzome sets PHYZOME_CACHE_DIR inside this tempdir.
        let warm = common::phyzome(dir)
            .env("PHYZOME_CACHE_LOG", "1")
            .args(["render", "p", "warm"])
            .output()
            .unwrap();
        assert!(warm.status.success());
        let log: Value = serde_json::from_slice(&warm.stderr).unwrap();
        assert_eq!(log["phyzome_cache"]["hits"], 1);

        let hash = clip[field].as_str().unwrap();
        let asset = dir.join("p.audio").join(format!("{hash}.{extension}"));
        let saved = dir.join("saved");
        fs::rename(&asset, &saved).unwrap();
        cli(dir, &["render", "p", "missing"], false);
        let mut changed = fs::read(saved).unwrap();
        changed[100] ^= 1;
        fs::write(asset, changed).unwrap();
        cli(dir, &["render", "p", "changed"], false);
    }
}

#[test]
fn restoring_a_take_restores_the_clip_and_its_audio() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 1.0);
    let original = fs::read(dir.join("p")).unwrap();
    cli(dir, &["take", "p", "save", "forward"], true);
    edit(dir, json!({"action":"set","index":0,"reverse":true}), true);
    let backward = stem(dir, "backward");
    cli(dir, &["take", "p", "restore", "forward"], true);
    assert_eq!(fs::read(dir.join("p")).unwrap(), original);
    let restored = stem(dir, "restored");
    assert!(restored != backward);
    same_pcm(&restored, &source()[44..]);
}

// Split and repeat pieces of a beat-placed clip keep its beat plus a frame
// offset, so a later tempo edit moves them together.
const OFFSET: &str = "beat_offset_frames";

// `None` keeps 120 BPM.
fn tempo_edits() -> [Option<Value>; 4] {
    [
        None,
        Some(json!({"op":"tempo","bpm":100})),
        Some(json!({"op":"tempo","bpm":150})),
        Some(json!({"op":"tempo","bpm":120,"tempo_map":[
            {"beat":0,"bpm":120,"curve":"ramp"},{"beat":2,"bpm":90}]})),
    ]
}

fn cut(dir: &Path, index: usize, frame: f64) {
    edit(
        dir,
        json!({"action":"split","index":index,"at":frame/48000.}),
        true,
    );
}

fn clips(dir: &Path, file: &str) -> Vec<Value> {
    let score: Value = serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap();
    score["layers"][0]["clips"].as_array().unwrap().clone()
}

/// Applies `tempo`, prints the tape stem and its clip cue rows, then undoes.
fn retimed(dir: &Path, tempo: &Option<Value>, name: &str) -> (Vec<u8>, Vec<Value>) {
    if let Some(tempo) = tempo {
        cli(dir, &["edit", "p", &tempo.to_string()], true);
    }
    let frames = cli(dir, &["cues", "p"], true)["print"]["frames"]
        .as_u64()
        .unwrap();
    let pcm = stem_frames(dir, name, frames as usize);
    let req = json!({"beats_per_bar":4,"export":{}});
    let reply = cli(dir, &["cues", "p", &req.to_string()], true);
    let mut rows = reply["export"]["events"].as_array().unwrap().clone();
    rows.sort_by_key(|row| row["index"].as_u64());
    if tempo.is_some() {
        cli(dir, &["undo", "p"], true);
    }
    (pcm, rows)
}

fn joined(rows: &[Value], count: usize, first: &Value, end: u64) {
    assert_eq!(rows.len(), count, "{rows:?}");
    for pair in rows.windows(2) {
        assert_eq!(pair[0]["end_frame"], pair[1]["frame"], "{rows:?}");
    }
    assert_eq!(rows[0]["frame"], *first, "{rows:?}");
    assert_eq!(rows[count - 1]["end_frame"], end, "{rows:?}");
}

#[test]
fn beat_split_and_repeat_stay_joined_when_the_tempo_changes() {
    for (speed, reverse, stretch) in [
        (1., false, 1.),
        (1., true, 1.),
        (1.25, false, 1.),
        (1., false, 1.5),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        setup(dir, 0.125);
        edit(
            dir,
            json!({"action":"set","index":0,"speed":speed,"reverse":reverse,"stretch":stretch}),
            true,
        );
        edit(dir, json!({"action":"move","index":0,"beat":0.5}), true);
        let placed = fs::read(dir.join("p")).unwrap();
        // The split prints at 120 BPM. A transformed split never nulled
        // against the unsplit clip; it must print the same, only moved.
        let mut base: Vec<(usize, Vec<u8>)> = Vec::new();
        for tempo in tempo_edits() {
            eprintln!("speed {speed} reverse {reverse} stretch {stretch} {tempo:?}");
            let (whole, rows) = retimed(dir, &tempo, "whole");
            let (first, end) = (&rows[0]["frame"], rows[0]["end_frame"].as_u64().unwrap());
            let (s, e) = (first.as_u64().unwrap() as usize, end as usize);
            assert!(whole[s * 6..e * 6].iter().any(|&b| b != 0), "silent clip");
            // One cut, then a second cut inside the offset piece.
            cut(dir, 0, 14500.);
            let (split, rows) = retimed(dir, &tempo, "split");
            joined(&rows, 2, first, end);
            cut(dir, 1, 16000.);
            let (twice, rows) = retimed(dir, &tempo, "twice");
            joined(&rows, 3, first, end);
            if tempo.is_none() {
                base = vec![(s, split.clone()), (s, twice.clone())];
            }
            for (printed, (from, at_120)) in [split, twice].iter().zip(&base) {
                assert!(
                    printed[s * 6..e * 6].iter().any(|&b| b != 0),
                    "silent split"
                );
                if stretch == 1. {
                    same_pcm(printed, &whole);
                }
                let mut moved = vec![0; whole.len()];
                moved[s * 6..e * 6].copy_from_slice(&at_120[from * 6..(from + e - s) * 6]);
                same_pcm(printed, &moved);
            }
            for _ in 0..2 {
                cli(dir, &["undo", "p"], true);
            }
            assert_eq!(fs::read(dir.join("p")).unwrap(), placed);
            edit(dir, json!({"action":"repeat","index":0,"count":2}), true);
            let (tiled, rows) = retimed(dir, &tempo, "repeat");
            let n = e - s;
            joined(&rows, 3, first, (s + 3 * n) as u64);
            let mut expected = whole.clone();
            for copy in 1..=2 {
                expected[(s + copy * n) * 6..(s + (copy + 1) * n) * 6]
                    .copy_from_slice(&whole[s * 6..e * 6]);
            }
            same_pcm(&tiled, &expected);
            cli(dir, &["undo", "p"], true);
            assert_eq!(fs::read(dir.join("p")).unwrap(), placed);
        }
    }
}

#[test]
fn beat_offset_frames_refusals_leave_the_project_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // The score is 48000 frames; the clip plays 12000.
    let seconds = setup(dir, 0.25);
    let original = fs::read(dir.join("p")).unwrap();
    let mut unplaced = seconds.clone();
    unplaced.as_object_mut().unwrap().remove("start");
    let mut beat = unplaced.clone();
    beat["beat"] = json!(0);
    let mut late = unplaced.clone();
    late["beat"] = json!(1);
    // (clip, offset, whether the refusal must name the field)
    for (base, offset, named) in [
        (&seconds, json!(0), true),
        (&seconds, json!(10), true),
        (&unplaced, json!(10), false),
        (&beat, json!(-1), false),
        (&beat, json!(1.5), false),
        (&beat, json!(null), false),
        (&beat, json!("10"), false),
        (&beat, json!(17280000), true),
        (&beat, json!(u64::MAX), false),
        (&beat, json!(36001), false),
        (&late, json!(12001), false),
    ] {
        let mut bad = base.clone();
        bad[OFFSET] = offset;
        let request = json!([{"op":"clip","layer":"tape","change":{"action":"add","clip":bad}}]);
        let refusal = cli(dir, &["edit", "p", &request.to_string()], false);
        let error = refusal["error"].as_str().unwrap();
        assert!(!named || error.contains(OFFSET), "{error}");
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
    }
    // The last frame that still fits is accepted, at beat 0 and at beat 1.
    for (base, offset) in [(&beat, 36000), (&late, 12000)] {
        let mut good = base.clone();
        good[OFFSET] = json!(offset);
        edit(dir, json!({"action":"add","clip":good}), true);
        let req = json!({"beats_per_bar":4,"export":{}});
        let reply = cli(dir, &["cues", "p", &req.to_string()], true);
        let row = &reply["export"]["events"][1];
        assert_eq!(
            (row["frame"].clone(), row["end_frame"].clone()),
            (json!(36000), json!(48000))
        );
        cli(dir, &["undo", "p"], true);
        assert_eq!(original, fs::read(dir.join("p")).unwrap());
    }
    // A repeat of a beat-placed clip that runs past the end is refused whole.
    edit(dir, json!({"action":"add","clip":beat}), true);
    let added = fs::read(dir.join("p")).unwrap();
    edit(dir, json!({"action":"repeat","index":1,"count":4}), false);
    assert_eq!(added, fs::read(dir.join("p")).unwrap());
}

#[test]
fn split_and_repeat_store_the_offset_and_move_clears_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.125);
    edit(dir, json!({"action":"move","index":0,"beat":0.5}), true);
    let placed = fs::read(dir.join("p")).unwrap();
    cut(dir, 0, 14500.);
    cut(dir, 1, 16000.);
    let pieces = clips(dir, "p");
    for (piece, offset) in pieces.iter().zip([None, Some(2500), Some(4000)]) {
        assert_eq!(piece["beat"], 0.5);
        assert!(piece.get("start").is_none());
        assert_eq!(piece.get(OFFSET).and_then(Value::as_u64), offset);
    }
    for (place, beat) in [(json!({"beat":1}), Some(1.)), (json!({"start":0.5}), None)] {
        let mut change = json!({"action":"move","index":1});
        change
            .as_object_mut()
            .unwrap()
            .extend(place.as_object().unwrap().clone());
        edit(dir, change, true);
        let moved = &clips(dir, "p")[1];
        assert!(moved.get(OFFSET).is_none(), "{moved}");
        assert_eq!(moved.get("beat").and_then(Value::as_f64), beat);
        cli(dir, &["undo", "p"], true);
    }
    for _ in 0..2 {
        cli(dir, &["undo", "p"], true);
    }
    assert_eq!(fs::read(dir.join("p")).unwrap(), placed);
    edit(dir, json!({"action":"repeat","index":0,"count":3}), true);
    for (n, copy) in clips(dir, "p").iter().enumerate() {
        assert_eq!(copy["beat"], 0.5);
        let offset = copy.get(OFFSET).and_then(Value::as_u64);
        assert_eq!(offset, (n > 0).then_some(6000 * n as u64));
    }
}

#[test]
fn offset_split_undoes_redoes_and_prints_identically() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.125);
    edit(dir, json!({"action":"move","index":0,"beat":0.5}), true);
    for change in [
        json!({"action":"split","index":0,"at":14500./48000.}),
        json!({"action":"repeat","index":1,"count":2}),
    ] {
        let before = fs::read(dir.join("p")).unwrap();
        edit(dir, change, true);
        let after = fs::read(dir.join("p")).unwrap();
        assert!(clips(dir, "p")[1].get(OFFSET).is_some());
        cli(dir, &["undo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), before);
        cli(dir, &["redo", "p"], true);
        assert_eq!(fs::read(dir.join("p")).unwrap(), after);
    }
    // Each command reloads the saved file: two prints give the same bytes.
    let saved = fs::read(dir.join("p")).unwrap();
    stem(dir, "a");
    stem(dir, "b");
    assert_eq!(fs::read(dir.join("p")).unwrap(), saved);
    for file in ["stems/tape.wav", "mix.wav"] {
        let first = fs::read(dir.join("a").join(file)).unwrap();
        assert_eq!(first, fs::read(dir.join("b").join(file)).unwrap(), "{file}");
    }
}

#[test]
fn seconds_placed_pieces_from_earlier_builds_print_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir, 0.125);
    edit(dir, json!({"action":"move","index":0,"beat":0.5}), true);
    cut(dir, 0, 14500.);
    stem(dir, "new");
    // Earlier builds stored the right piece in seconds at the cut.
    let mut score: Value = serde_json::from_slice(&fs::read(dir.join("p")).unwrap()).unwrap();
    let right = score["layers"][0]["clips"][1].as_object_mut().unwrap();
    assert_eq!(right.remove(OFFSET), Some(json!(2500)));
    assert_eq!(right.remove("beat"), Some(json!(0.5)));
    right.insert("start".into(), json!(14500. / 48000.));
    fs::write(dir.join("p"), score.to_string()).unwrap();
    stem(dir, "old");
    for file in ["stems/tape.wav", "mix.wav"] {
        assert_eq!(
            fs::read(dir.join("new").join(file)).unwrap(),
            fs::read(dir.join("old").join(file)).unwrap(),
            "{file}"
        );
    }
}
