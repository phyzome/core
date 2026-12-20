//! Synthetic CLI to PCM, including the preroll snapshot and exact undo.
mod common;

use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

fn run(dir: &Path, args: &[&str]) -> Value {
    let out = common::phyzome(dir)
        .args(args)
        .env("PHYZOME_CACHE", "off")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn gear_cli_repeats_previews_refuses_and_undoes() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let score = json!({"title":"Gears","beats":4,"bpm":120,
        "layers":[{"id":"solo","voice":"poly","space":0}]});
    run(d, &["new", "p", &score.to_string()]);
    let insert = json!({"op":"insert","layer":"solo","note":{"key":69,"beat":0,"len":4,"vel":96}});
    run(d, &["edit", "p", &insert.to_string()]);
    let original = fs::read(d.join("p")).unwrap();
    let edit = |p: Value| json!({"op":"performance","layer":"solo","performance":p}).to_string();
    for bad in [
        json!({"gear_den":0}),
        json!({"gear_num":17}),
        json!({"gear_den":1.5}),
        json!({"gear_num":"7"}),
        json!({"gear_phase":-0.1}),
        json!({"gear_mix":1.1}),
    ] {
        let output = common::phyzome(d)
            .args(["edit", "p", &edit(bad)])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(original, fs::read(d.join("p")).unwrap());
    }
    let print = |name: &str| {
        let now = Instant::now();
        let report = run(d, &["render", "p", name]);
        let mix = fs::read(d.join(name).join("mix.wav")).unwrap();
        assert!(mix == fs::read(d.join(name).join("stems/solo.wav")).unwrap());
        let peak = report["stems"][0]["peak_dbfs"].as_f64().unwrap();
        assert!((-60.0..0.).contains(&peak));
        println!(
            "{name} {:?} mix=stem {} {peak} dBFS",
            now.elapsed(),
            blake3::hash(&mix)
        );
        mix
    };
    let dry = print("dry");
    let p = json!({"gear_num":7,"gear_den":3,"gear_phase":0.125,"gear_mix":0.4});
    run(d, &["edit", "p", &edit(p.clone())]);
    let stored: Value = serde_json::from_slice(&fs::read(d.join("p")).unwrap()).unwrap();
    assert_eq!(stored["layers"][0]["performance"], p);
    let linked = print("linked");
    assert!(dry != linked && linked == print("repeat"));
    run(
        d,
        &[
            "preview",
            "p",
            "loop.wav",
            r#"{"layer":"solo","start":1,"end":2,"loops":2,"join_ms":0}"#,
        ],
    );
    let capture = fs::read(d.join("loop.wav")).unwrap();
    assert!(capture[44..] == linked[44 + 24000 * 6..44 + 48000 * 6].repeat(2));
    run(d, &["undo", "p"]);
    assert_eq!(original, fs::read(d.join("p")).unwrap());
}

#[test]
fn gear_fields_are_not_lane_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let score = json!({"title":"Gears","beats":4,"bpm":120,
        "layers":[{"id":"solo","voice":"poly","space":0}]});
    run(d, &["new", "p", &score.to_string()]);
    let original = fs::read(d.join("p")).unwrap();
    let lane = |param: &str, value: Value| {
        json!({"op":"lane","layer":"solo",
            "lane":{"param":param,"points":[{"beat":0,"value":value}]}})
        .to_string()
    };
    for (param, value) in [
        ("gear_num", json!(7)),
        ("gear_den", json!(3)),
        ("gear_phase", json!(0.125)),
        ("gear_mix", json!(0.4)),
    ] {
        let output = common::phyzome(d)
            .args(["edit", "p", &lane(param, value)])
            .output()
            .unwrap();
        assert!(!output.status.success(), "accepted {param} lane");
        assert_eq!(original, fs::read(d.join("p")).unwrap(), "{param}");
    }
    // Confirm the same lane shape works for an automatable parameter.
    run(d, &["edit", "p", &lane("ring_mix", json!(0.4))]);
}

#[test]
fn operators_repeat_and_preview_resumes_the_sounding_note() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path();
    let score = json!({"title":"Bell","beats":4,"bpm":120,
        "layers":[{"id":"solo","voice":"poly","space":0}]});
    run(d, &["new", "p", &score.to_string()]);
    let insert = json!({"op":"insert","layer":"solo","note":{"key":69,"beat":0,"len":4,"vel":96}});
    run(d, &["edit", "p", &insert.to_string()]);
    let original = fs::read(d.join("p")).unwrap();
    let print = |name: &str| {
        let now = Instant::now();
        let report = run(d, &["render", "p", name]);
        let dir = d.join(name);
        let mix = fs::read(dir.join("mix.wav")).unwrap();
        assert!(mix == fs::read(dir.join("stems/solo.wav")).unwrap());
        let peak = report["stems"][0]["peak_dbfs"].as_f64().unwrap();
        assert!((-60.0..0.).contains(&peak));
        println!(
            "{name}: {:?} mix=stem {} peak={peak} dBFS",
            now.elapsed(),
            blake3::hash(&mix)
        );
        mix
    };
    let mut prints = vec![print("dry")];
    for (mode, depth) in [("am_depth", 1.), ("fm_index", 2.), ("ring_mix", 1.)] {
        let batch = json!([
            {"op":"lane","layer":"solo","lane":{"param":"mod_ratio","points":[{"beat":0,"value":3.5},{"beat":4,"value":16}]}},
            {"op":"lane","layer":"solo","lane":{"param":mode,"points":[{"beat":0,"value":depth}]}}
        ]);
        run(d, &["edit", "p", &batch.to_string()]);
        let mix = print(mode);
        assert!(prints.iter().all(|prior| *prior != mix));
        assert!(mix == print(&format!("{mode}_repeat")));
        let preview = format!("{mode}.wav");
        run(
            d,
            &[
                "preview",
                "p",
                &preview,
                r#"{"layer":"solo","start":1,"end":2,"loops":2,"join_ms":0}"#,
            ],
        );
        let capture = fs::read(d.join(preview)).unwrap();
        assert!(capture[44..] == mix[44 + 24000 * 6..44 + 48000 * 6].repeat(2));
        prints.push(mix);
        run(d, &["undo", "p"]);
        assert!(original == fs::read(d.join("p")).unwrap());
    }
}

#[test]
fn fully_wet_operators_sum_independent_notes_through_release() {
    for voice in ["poly", "round", "velvet"] {
        for (mode, depth) in [("am_depth", 1.), ("fm_index", 2.), ("ring_mix", 1.)] {
            let tmp = tempfile::tempdir().unwrap();
            let d = tmp.path();
            // Print all arms together for identical trim and sample alignment.
            let ids = ["low", "high", "chord", "linked"];
            let layers = ids.map(|id| json!({"id":id,"voice":voice,"space":0,"gain":0.1}));
            let score = json!({"title":"Dyad","beats":2,"bpm":120,"layers":layers});
            run(d, &["new", "p", &score.to_string()]);
            let mut edits = Vec::new();
            for id in ids {
                for (solo, key, len) in [("low", 60, 1.), ("high", 67, 1.05)] {
                    if id == solo || id == "chord" || id == "linked" {
                        edits.push(json!({"op":"insert","layer":id,
                            "note":{"key":key,"beat":0,"len":len,"vel":96}}));
                    }
                }
                if id == "linked" {
                    edits.push(json!({"op":"gesture","layer":id,"gesture":{
                        "id":"wet","points":[{"beat":0,"value":1}],
                        "links":[{"param":mode,"from":0,"to":depth},
                                 {"param":"mod_ratio","from":1,"to":3.5}]}}));
                } else {
                    for (param, value) in [(mode, depth), ("mod_ratio", 3.5)] {
                        edits.push(json!({"op":"lane","layer":id,
                            "lane":{"param":param,"points":[{"beat":0,"value":value}]}}));
                    }
                }
            }
            run(d, &["edit", "p", &json!(edits).to_string()]);
            run(d, &["render", "p", "out"]);
            let [low, high, chord, linked] = ids.map(|id| {
                let wav = fs::read(d.join(format!("out/stems/{id}.wav"))).unwrap();
                wav[44..]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
                    .collect::<Vec<_>>()
            });
            assert!(
                linked == chord,
                "{voice} {mode}: gesture differs from lanes"
            );
            assert_eq!(low.len(), chord.len());
            assert_eq!(high.len(), chord.len());
            // Stereo frames: held, first key released, then both releasing
            // (25 ms between note-offs, even round has an 80 ms release).
            for frames in [12_000..24_000, 24_000..25_200, 25_200..26_400] {
                for solo in [&low, &high] {
                    assert!(
                        solo[2 * frames.start..2 * frames.end]
                            .iter()
                            .any(|x| x.abs() > 100),
                        "{voice} {mode}: missing contribution in {frames:?}"
                    );
                }
            }
            for (i, sample) in chord.iter().enumerate() {
                // Three independently rounded 24-bit words plus f32 summing/filtering.
                let error = sample - low[i] - high[i];
                assert!(
                    error.abs() <= 4,
                    "{voice} {mode}: word {i} differs by {error} LSB"
                );
            }
        }
    }
}
