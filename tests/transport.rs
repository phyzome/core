mod common;

use serde_json::{Value, json};
use std::{fs, path::Path};

fn run(dir: &Path, args: &[&str], ok: bool) -> Value {
    let out = common::phyzome(dir).args(args).output().unwrap();
    assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
    assert!(if ok { &out.stderr } else { &out.stdout }.is_empty());
    serde_json::from_slice(if ok { &out.stdout } else { &out.stderr }).unwrap()
}

fn step(dir: &Path, p: &Value, action: &str, tick: &str, frame: Option<&str>, ok: bool) -> Value {
    let mut args = vec![
        "transport",
        "p",
        action,
        p["render_id"].as_str().unwrap(),
        p["token"].as_str().unwrap(),
        tick,
    ];
    args.extend(frame);
    run(dir, &args, ok)
}

fn setup(dir: &Path) -> Value {
    let project =
        json!({"title":"Clock","beats":4,"bpm":120,"layers":[{"id":"pad","voice":"pad"}]});
    run(dir, &["new", "p", &project.to_string()], true);
    run(dir, &["transport", "p", "prepare", "cached.wav"], true)
}

#[test]
fn full_print_identity_and_client_timeline() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    common::copy_score(d, "analog", "p");
    let before = fs::read(d.join("p")).unwrap();
    let mix = run(d, &["audition", "p", "original.wav", "{}"], true);
    let p = run(d, &["transport", "p", "prepare", "cached.wav"], true);
    let wav = fs::read(d.join("cached.wav")).unwrap();
    assert!(wav == fs::read(d.join("original.wav")).unwrap());
    assert_eq!(p["render_id"], blake3::hash(&wav).to_hex().as_str());
    assert_eq!(p["revision"], mix["revision"]);
    assert_eq!(p["total_frames"], (wav.len() - 44) / 6);
    assert_eq!(p["total_seconds"], mix["seconds"]);
    assert_eq!(p["playing"], false);
    let play = step(d, &p, "play", "200", None, true);
    let first = step(d, &play, "position", "125200", None, true);
    assert_eq!(first, step(d, &play, "position", "125200", None, true));
    assert_eq!(first["elapsed_frames"], 6000);
    assert_eq!(first["elapsed_seconds"], 0.125);
    let pause = step(d, &first, "pause", "250200", None, true);
    let held = step(d, &pause, "position", "500200", None, true);
    assert_eq!(held["elapsed_frames"], 12000);
    let back = step(d, &held, "seek", "500200", Some("1"), true);
    assert_eq!(back["playing"], false);
    let resumed = step(d, &back, "play", "500200", None, true);
    let next = step(d, &resumed, "position", "500221", None, true);
    assert_eq!(next["elapsed_frames"], 2);
    let end = step(d, &next, "position", &u64::MAX.to_string(), None, true);
    assert_eq!(end["elapsed_frames"], p["total_frames"]);
    assert_eq!(end["elapsed_seconds"], p["total_seconds"]);
    assert_eq!(end["playing"], false);
    assert_eq!(end["render_id"], p["render_id"]);
    assert_eq!(fs::read(d.join("p")).unwrap(), before);
    let poll = run(
        d,
        &["watch", "p", "--since", p["cursor"].as_str().unwrap()],
        true,
    );
    assert_eq!(poll["events"], json!([]));
    assert_eq!(poll["resync"], false);
}

#[test]
fn undo_cannot_revalidate_a_stale_render() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let p = setup(d);
    let edit = |gain| {
        run(
            d,
            &[
                "edit",
                "p",
                &json!({"op":"set","layer":"pad","param":"gain","value":gain}).to_string(),
            ],
            true,
        )
    };
    edit(0.27);
    assert!(
        step(d, &p, "play", "0", None, false)["error"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    run(d, &["undo", "p"], true);
    assert_eq!(run(d, &["watch", "p"], true)["revision"], p["revision"]);
    assert!(
        step(d, &p, "position", "0", None, false)["error"]
            .as_str()
            .unwrap()
            .contains("stale")
    );
    let fresh = run(d, &["transport", "p", "prepare", "again.wav"], true);
    assert_eq!(fresh["render_id"], p["render_id"]);
    assert_ne!(fresh["cursor"], p["cursor"]);
    step(d, &fresh, "play", "0", None, true);
    run(d, &["redo", "p"], true);
    step(d, &fresh, "seek", "1", Some("0"), false);
}

#[test]
fn sketch_note_cues_drive_transport_and_undo_restores_note_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let project = json!({
        "title":"Sketch","bpm":120,"beats":4,
        "layers":[{"id":"keys","voice":"velvet"}]
    });
    run(d, &["new", "p", &project.to_string()], true);
    let insert = json!({
        "op":"insert","layer":"keys",
        "note":{"beat":1.5,"len":0.5,"key":60,"vel":96}
    });
    let sketch = run(d, &["edit", "p", &insert.to_string()], true);
    assert_eq!(sketch["changed"], true);
    let original = fs::read(d.join("p")).unwrap();
    assert_eq!(
        sketch["revision"],
        blake3::hash(&original).to_hex().as_str()
    );

    let req = r#"{"beats_per_bar":4,"export":{}}"#;
    let cues = run(d, &["cues", "p", req], true);
    assert_eq!(cues["score"]["frames"], 96_000);
    assert_eq!(cues["print"]["frames"], 288_000);
    let note = &cues["export"]["events"][0];
    assert_eq!(note["kind"], "note");
    assert_eq!(note["frame"], 36_000);
    assert_eq!(note["end_frame"], 48_000);
    let cue = note["frame"].as_u64().unwrap();
    let total = cues["print"]["frames"].as_u64().unwrap();

    let p = run(d, &["transport", "p", "prepare", "sketch.wav"], true);
    let wav = fs::read(d.join("sketch.wav")).unwrap();
    assert_eq!(wav.len() as u64, 44 + total * 6);
    assert_eq!(p["revision"], sketch["revision"]);
    assert_eq!(p["revision"], cues["export"]["revision"]);
    let pcm = &wav[44..];
    assert!(pcm[..36_001 * 6].iter().all(|&b| b == 0));
    assert!(pcm[36_001 * 6..36_010 * 6].iter().any(|&b| b != 0));
    assert_eq!(p["render_id"], blake3::hash(&wav).to_hex().as_str());
    assert_eq!(p["total_frames"], total);
    assert_eq!(p["elapsed_frames"], 0);
    assert_eq!(p["playing"], false);

    // A tick is a microsecond; this is the first one reaching a cue frame.
    let tick = |frame: u64| ((u128::from(frame) * 125).div_ceil(6)) as u64;
    let playing = step(d, &p, "play", "0", None, true);
    assert_eq!(playing["elapsed_frames"], 0);
    assert_eq!(playing["playing"], true);
    let cue_tick = tick(cue).to_string();
    let at_cue = step(d, &playing, "position", &cue_tick, None, true);
    assert_eq!(at_cue["elapsed_frames"], cue);
    assert_eq!(at_cue["elapsed_seconds"], cue as f64 / 48_000.);
    assert_eq!(at_cue["playing"], true);

    // Pausing at the cue holds that frame while the client clock moves on.
    let paused = step(d, &at_cue, "pause", &cue_tick, None, true);
    assert_eq!(paused["elapsed_frames"], cue);
    assert_eq!(paused["playing"], false);
    let later_us = tick(cue + 4_000);
    let later = later_us.to_string();
    let held = step(d, &paused, "position", &later, None, true);
    assert_eq!(held["elapsed_frames"], cue);
    assert_eq!(held["playing"], false);

    // Rewind while paused, then seek back to the note onset while playing.
    let rewound = step(d, &held, "seek", &later, Some("0"), true);
    assert_eq!(rewound["elapsed_frames"], 0);
    assert_eq!(rewound["playing"], false);
    let replay = step(d, &rewound, "play", &later, None, true);
    assert_eq!(replay["elapsed_frames"], 0);
    assert_eq!(replay["playing"], true);
    let cue_text = cue.to_string();
    let sought = step(d, &replay, "seek", &later, Some(cue_text.as_str()), true);
    assert_eq!(sought["elapsed_frames"], cue);
    assert_eq!(sought["playing"], true);
    let req = json!({"beats_per_bar":4,"export":{"seek_frame":sought["elapsed_frames"]}});
    let resumed = run(d, &["cues", "p", &req.to_string()], true);
    assert_eq!(resumed["export"]["events"][0]["frame"], 0);
    let moved = step(
        d,
        &sought,
        "position",
        &(later_us + 125_000).to_string(),
        None,
        true,
    );
    assert_eq!(moved["elapsed_frames"], cue + 6_000);
    assert_eq!(moved["playing"], true);

    // Editing the built-in sound changes the project and invalidates the token.
    let tone = json!({"op":"set","layer":"keys","param":"tone","value":0.6});
    let edited = run(d, &["edit", "p", &tone.to_string()], true);
    assert_eq!(edited["changed"], true);
    let edited_bytes = fs::read(d.join("p")).unwrap();
    assert_ne!(edited_bytes, original);
    assert_eq!(
        edited["revision"],
        blake3::hash(&edited_bytes).to_hex().as_str()
    );
    let stale_tick = (later_us + 125_001).to_string();
    let stale = step(d, &moved, "position", &stale_tick, None, false);
    assert!(
        stale["error"].as_str().unwrap().contains("stale"),
        "{stale}"
    );

    // Undo restores the sketch with its note, not the empty new project, but
    // the old transport generation stays stale.
    let undo = run(d, &["undo", "p"], true);
    assert_eq!(undo["revision"], p["revision"]);
    assert_eq!(fs::read(d.join("p")).unwrap(), original);
    let still_stale = step(d, &moved, "position", &stale_tick, None, false);
    assert!(
        still_stale["error"].as_str().unwrap().contains("stale"),
        "{still_stale}"
    );
}

#[test]
fn malformed_or_mismatched_commands_refuse_without_advancing() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let p = setup(d);
    let p = step(d, &p, "play", "123", None, true);
    for (op, tick, target) in [
        ("position", "122", None),
        ("pause", "-1", None),
        ("seek", "124", Some("1.5")),
        ("seek", "124", Some("288001")),
        ("seek", "124", None),
        ("play", "124", Some("0")),
        ("position", "18446744073709551616", None),
        ("stop", "123", None),
    ] {
        step(d, &p, op, tick, target, false);
    }
    for (key, bad) in [
        ("render_id", "0".repeat(64)),
        ("token", "x".repeat(1025)),
        ("token", format!("{}x", p["token"].as_str().unwrap())),
    ] {
        let mut wrong = p.clone();
        wrong[key] = json!(bad);
        step(d, &wrong, "play", "123", None, false);
    }
    run(d, &["transport", "p", "prepare", "cached.wav"], false);
    run(d, &["transport", "p", "prepare", "out.txt"], false);
    fs::copy(d.join("p"), d.join("q")).unwrap();
    run(
        d,
        &[
            "transport",
            "q",
            "play",
            p["render_id"].as_str().unwrap(),
            p["token"].as_str().unwrap(),
            "123",
        ],
        false,
    );
    assert_eq!(step(d, &p, "position", "123", None, true), p);
}

#[test]
fn tempo_map_step_and_ramp_print_extents_and_positions_match_cues() {
    // Score frames are known independently: 120 BPM for four beats, then 90
    // BPM for four beats, or 96_000 ln(1 + beat / 4) over a 120 -> 240 ramp
    // followed by 240 BPM. The fixed instrument tail is 4 s (192_000 frames).
    let cases = [
        (
            json!([{"beat":4,"bpm":90}]),
            224_000,
            416_000,
            [0, 24_000, 48_000, 72_000, 96_000, 128_000, 160_000, 192_000],
            84_000,
            112_000,
        ),
        (
            json!([{"beat":0,"bpm":120,"curve":"ramp"},{"beat":4,"bpm":240}]),
            114_542,
            306_542,
            [0, 21_422, 38_925, 53_723, 66_542, 78_542, 90_542, 102_542],
            60_346,
            72_542,
        ),
    ];
    for (map, score_frames, print_frames, beat_frames, note_frame, note_end) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let project = json!({
            "title":"Mapped clock","bpm":120,"beats":8,
            "layers":[{"id":"hit","voice":"pluck","space":0}]
        });
        run(d, &["new", "p", &project.to_string()], true);
        let ops = json!([
            {"op":"insert","layer":"hit","note":{"beat":3.5,"len":1,"key":60,"vel":98}},
            {"op":"tempo","bpm":120,"tempo_map":map}
        ]);
        run(d, &["edit", "p", &ops.to_string()], true);

        let cues = run(d, &["cues", "p"], true);
        assert_eq!(cues["score"]["frames"], score_frames);
        assert_eq!(cues["print"]["frames"], print_frames);
        let cue_beats: Vec<u64> = cues["beats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|beat| beat["frame"].as_u64().unwrap())
            .collect();
        assert_eq!(cue_beats, beat_frames);
        let note = &cues["layers"][0]["notes"][0];
        assert_eq!(note["frame"], note_frame);
        assert_eq!(note["end_frame"], note_end);

        let p = run(d, &["transport", "p", "prepare", "cached.wav"], true);
        let wav = fs::read(d.join("cached.wav")).unwrap();
        assert_eq!(wav.len(), 44 + print_frames as usize * 6);
        assert_eq!(p["render_id"], blake3::hash(&wav).to_hex().as_str());
        assert_eq!(p["total_frames"], print_frames);
        assert_eq!(p["total_seconds"], cues["print"]["seconds"]);
        assert_eq!(p["elapsed_frames"], 0);
        assert_eq!(p["elapsed_seconds"], 0.);
        assert_eq!(p["playing"], false);

        // A frame is 125/6 microseconds: the first tick reaching it plays to
        // that exact cue frame from the same play-at-zero token.
        let tick = |frame: u64| (u128::from(frame) * 125).div_ceil(6).to_string();
        let played = step(d, &p, "play", "0", None, true);
        // The last microsecond before ramp beat four must not round up.
        if beat_frames[4] == 66_542 {
            let before = step(d, &played, "position", "1386291", None, true);
            assert_eq!(before["elapsed_frames"], 66_541);
        }
        for &frame in beat_frames.iter().chain([note_frame, note_end].iter()) {
            let at = step(d, &played, "position", &tick(frame), None, true);
            assert_eq!(at["elapsed_frames"], frame, "cue frame {frame}");
            assert_eq!(at["elapsed_seconds"], frame as f64 / 48_000.);
            assert_eq!(at["playing"], true);
        }
        let reached_end = step(d, &played, "position", &tick(print_frames), None, true);
        assert_eq!(reached_end["elapsed_frames"], print_frames);
        assert_eq!(reached_end["elapsed_seconds"], cues["print"]["seconds"]);
        assert_eq!(reached_end["playing"], false);

        for &frame in beat_frames
            .iter()
            .chain([note_frame, note_end, print_frames].iter())
        {
            let text = frame.to_string();
            let sought = step(d, &played, "seek", &tick(frame), Some(text.as_str()), true);
            assert_eq!(sought["elapsed_frames"], frame);
            assert_eq!(sought["playing"], frame < print_frames);
        }
        let beyond = (print_frames + 1).to_string();
        step(
            d,
            &played,
            "seek",
            &tick(print_frames),
            Some(beyond.as_str()),
            false,
        );
    }
}
