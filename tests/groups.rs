//! Groups: layers that play through one more layer, with voice `group`.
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

fn setup(dir: &Path) {
    let new = json!({"title":"Groups","bpm":120,"beats":8,"layers":[
        {"id":"kick","voice":"thump","gain":0.5},{"id":"snare","voice":"rim","gain":0.4},
        {"id":"pad","voice":"poly","gain":0.2},{"id":"drums","voice":"group"}]});
    cli(dir, &["new", "p", &new.to_string()], true);
    let ops = json!([
        {"op":"notes","layer":"kick","rows":[[0,0.5,36,110],[2,0.5,36,110],[4,0.5,36,110]]},
        {"op":"notes","layer":"snare","rows":[[1,0.5,57,110],[3,0.5,57,110],[5,0.5,57,90]]},
        {"op":"notes","layer":"pad","rows":[[0,6,[60,67],80]]}
    ]);
    cli(dir, &["edit", "p", &ops.to_string()], true);
}

fn edit(dir: &Path, ops: Value) {
    cli(dir, &["edit", "p", &ops.to_string()], true);
}

fn words(path: &Path) -> Vec<i32> {
    fs::read(path).unwrap()[44..]
        .as_chunks::<3>()
        .0
        .iter()
        .map(|w| i32::from_le_bytes([0, w[0], w[1], w[2]]) >> 8)
        .collect()
}

fn stems(dir: &Path, out: &str) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir.join(out).join("stems"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn group(dir: &Path) {
    edit(
        dir,
        json!({"op":"group","layers":["kick","snare"],"group":"drums"}),
    );
}

fn lane(layer: &str, param: &str, value: f64) -> Value {
    json!({"op":"lane","layer":layer,"lane":{"param":param,"points":[{"beat":0,"value":value}]}})
}

#[test]
fn a_plain_group_is_the_sum_of_its_layers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    cli(dir, &["render", "p", "apart"], true);
    group(dir);
    let reply = cli(dir, &["render", "p", "together"], true);
    assert_eq!(stems(dir, "together"), ["drums.wav", "pad.wav"]);
    let listed: Vec<_> = reply["stems"].as_array().unwrap().iter().collect();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|s| s["peak_dbfs"].is_number()));
    let stem = |out: &str, id: &str| words(&dir.join(out).join(format!("stems/{id}.wav")));
    let (kick, snare) = (stem("apart", "kick"), stem("apart", "snare"));
    let drums = stem("together", "drums");
    // The last quarter second fades once more, in the tail.
    let body = drums.len() - 2 * 12_000;
    assert!(drums.iter().any(|x| x.abs() > 100_000));
    for i in 0..body {
        assert!((drums[i] - kick[i] - snare[i]).abs() <= 1, "word {i}");
    }
    let (mix, pad) = (
        words(&dir.join("together/mix.wav")),
        stem("together", "pad"),
    );
    assert!((0..mix.len()).all(|i| mix[i] == drums[i] + pad[i]));
}

#[test]
fn a_group_is_compressed_and_driven_as_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    edit(
        dir,
        json!({"op":"insert","layer":"snare","note":{"beat":0,"len":0.5,"key":57,"vel":110}}),
    );
    let mute = |id: &str, on: bool| json!({"op":"set","layer":id,"param":"mute","value":on});
    // How far the group of both is from the two alone, over the loudest word.
    let apart = |name: &str| {
        let print = |part: &str| {
            let out = format!("{name}-{part}");
            cli(dir, &["render", "p", &out], true);
            words(&dir.join(out).join("stems/drums.wav"))
        };
        let both = print("both");
        edit(dir, mute("snare", true));
        let kick = print("kick");
        edit(dir, json!([mute("snare", false), mute("kick", true)]));
        let snare = print("snare");
        edit(dir, mute("kick", false));
        let gap = (0..both.len()).map(|i| (kick[i] + snare[i] - both[i]).abs());
        f64::from(gap.max().unwrap()) / f64::from(both.iter().map(|x| x.abs()).max().unwrap())
    };
    assert!(apart("plain") < 1e-5);
    let squeeze = [
        ("comp_mix", 1.),
        ("threshold_db", -40.),
        ("ratio", 8.),
        ("comp_attack_ms", 1.),
    ];
    edit(
        dir,
        squeeze.iter().map(|(p, v)| lane("drums", p, *v)).collect(),
    );
    let gap = apart("squeezed");
    assert!(gap > 0.1, "{gap}");
    edit(
        dir,
        json!([lane("drums", "comp_mix", 0.), lane("drums", "color", 1.)]),
    );
    let gap = apart("driven");
    assert!(gap > 0.03, "{gap}");
}

#[test]
fn gain_mute_and_ducks_work_on_the_group_and_inside_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    let print = |name: &str| {
        cli(dir, &["render", "p", name], true);
        words(&dir.join(name).join("stems/drums.wav"))
    };
    let full = print("a");
    edit(
        dir,
        json!({"op":"set","layer":"drums","param":"gain","value":0.5}),
    );
    let half = print("b");
    assert!(full.iter().zip(&half).all(|(a, b)| (a - 2 * b).abs() <= 2));
    edit(
        dir,
        json!([{"op":"set","layer":"drums","param":"gain","value":1},
        {"op":"set","layer":"kick","param":"mute","value":true}]),
    );
    let snare = print("c");
    assert!(snare[..40_000].iter().all(|x| *x == 0) && snare.iter().any(|x| *x != 0));
    edit(
        dir,
        json!({"op":"set","layer":"drums","param":"mute","value":true}),
    );
    assert!(print("d").iter().all(|x| *x == 0));
    // A bed ducks under a drum inside the group; the group under the pad.
    edit(
        dir,
        json!([{"op":"set","layer":"drums","param":"mute","value":false},
        {"op":"set","layer":"kick","param":"mute","value":false},
        {"op":"duck","layer":"drums","settings":{"layer":"pad","drop_db":60,"attack_ms":1,"release_ms":50}},
        {"op":"set","layer":"pad","param":"gain","value":1}]),
    );
    let ducked = print("e");
    let loud = |x: &[i32]| x[60_000..].iter().map(|x| x.abs()).max().unwrap();
    assert!(
        loud(&ducked) * 20 < loud(&full),
        "{} {}",
        loud(&ducked),
        loud(&full)
    );
}

#[test]
fn audition_levels_and_a_cached_print_hear_the_group() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    edit(dir, lane("drums", "color", 0.5));
    // Uncached, then from a cold and a warm cache.
    for (name, mode) in [("a", Some("off")), ("b", None), ("c", None)] {
        let mut run = common::phyzome(dir);
        if let Some(mode) = mode {
            run.env("PHYZOME_CACHE", mode);
        }
        assert!(run.args(["render", "p", name]).status().unwrap().success());
        for file in ["mix.wav", "stems/drums.wav"] {
            let read = |out: &str| fs::read(dir.join(out).join(file)).unwrap();
            assert!(read("a") == read(name), "{name}/{file}");
        }
    }
    // The reply names what is summed: the group, not the layers in it.
    for (name, request, layers) in [
        ("solo.wav", r#"{"solo":["drums"]}"#, json!(["drums"])),
        ("rest.wav", r#"{"mute":["drums"]}"#, json!(["pad"])),
        ("all.wav", "{}", json!(["pad", "drums"])),
    ] {
        let reply = cli(dir, &["audition", "p", name, request], true);
        assert_eq!(reply["layers"], layers, "{request}");
    }
    assert_eq!(
        words(&dir.join("solo.wav")),
        words(&dir.join("a/stems/drums.wav"))
    );
    for request in [r#"{"solo":["kick"]}"#, r#"{"mute":["snare"]}"#] {
        let e = cli(dir, &["audition", "p", "no.wav", request], false);
        assert!(
            e["error"]
                .as_str()
                .unwrap()
                .contains("use drums in solo or mute")
        );
    }
    let e = cli(
        dir,
        &["audition", "p", "no.wav", r#"{"mute":["drums","pad"]}"#],
        false,
    );
    assert!(e["error"].as_str().unwrap().contains("leave no layer"));
    let levels = cli(dir, &["levels", "p"], true);
    let peak = |i: usize| levels["layers"][i]["outline"][0]["peak"].as_f64().unwrap();
    assert!(levels["layers"][3]["id"] == "drums" && peak(3) > 0.);
}

#[test]
fn refusals_say_what_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    edit(dir, json!({"op":"add_layer","id":"all","voice":"group"}));
    for (op, why) in [
        (
            json!({"op":"group","layers":["pad"],"group":"kick"}),
            "must name a layer with voice group",
        ),
        (
            json!({"op":"group","layers":["drums"],"group":"all"}),
            "cannot be inside another",
        ),
        (
            json!({"op":"group","layers":[],"group":"all"}),
            "expected 1..=",
        ),
        (
            json!({"op":"group","layers":["nope"],"group":"all"}),
            "nope",
        ),
        (
            json!({"op":"clear_group","layers":["pad"]}),
            "pad is in no group",
        ),
        (json!({"op":"remove_layer","layer":"drums"}), "clear_group"),
        (
            json!({"op":"notes","layer":"drums","rows":[[0,1,60,90]]}),
            "a group has no notes",
        ),
        (
            json!({"op":"set","layer":"drums","param":"voice","value":"poly"}),
            "clear_group",
        ),
        (
            json!({"op":"duck","layer":"pad","settings":{"layer":"drums","drop_db":6,"attack_ms":5,"release_ms":50}}),
            "duck.layer cannot be a group",
        ),
    ] {
        let before = fs::read(dir.join("p")).unwrap();
        let e = cli(dir, &["edit", "p", &op.to_string()], false);
        assert!(e["error"].as_str().unwrap().contains(why), "{op}: {e}");
        assert_eq!(before, fs::read(dir.join("p")).unwrap());
    }
}

#[test]
fn a_muted_group_silences_its_layers_in_the_reports_too() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    let heard = |dir: &Path| {
        let cues = cli(dir, &["cues", "p"], true).to_string();
        let read = cli(dir, &["diagnose", "p"], true);
        (cues.matches("\"audible\":false").count(), read.to_string())
    };
    let (before, read) = heard(dir);
    edit(
        dir,
        json!({"op":"set","layer":"drums","param":"mute","value":true}),
    );
    let (after, muted) = heard(dir);
    assert!(after > before, "{before} {after}");
    assert_ne!(read, muted);
}

#[test]
fn a_group_adds_no_tail_or_fade_to_recordings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let new = json!({"title":"Tape","bpm":120,"beats":4,"layers":[{"id":"tape","voice":"audio"}]});
    cli(dir, &["new", "p", &new.to_string()], true);
    let mut wav =
        b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data"
            .to_vec();
    let data: Vec<u8> = (0..96_000)
        .flat_map(|i| {
            ((i as f64 * 0.05).sin() * 9000.)
                .round()
                .to_string()
                .parse::<i16>()
                .unwrap()
                .to_le_bytes()
        })
        .collect();
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(&data);
    let size = (wav.len() as u32 - 8).to_le_bytes();
    wav[4..8].copy_from_slice(&size);
    fs::write(dir.join("a.wav"), wav).unwrap();
    let asset = cli(dir, &["audio", "import", "p", "a.wav"], true);
    edit(
        dir,
        json!({"op":"clip","layer":"tape","change":{"action":"add","clip":{"source":asset["source"],
            "converted":asset["converted"],"start":0,"to":2}}}),
    );
    cli(dir, &["render", "p", "plain"], true);
    edit(
        dir,
        json!({"op":"add_layer","id":"bus","voice":"group","gain":0.5}),
    );
    edit(dir, json!({"op":"group","layers":["tape"],"group":"bus"}));
    cli(dir, &["render", "p", "half"], true);
    let words = |name: &str| -> Vec<i32> {
        fs::read(dir.join(name)).unwrap()[44..]
            .chunks(3)
            .map(|b| i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8)
            .collect()
    };
    let (plain, half) = (words("plain/mix.wav"), words("half/mix.wav"));
    assert_eq!(plain.len(), half.len());
    let end = plain.len() - 2000;
    assert!(plain[end..].iter().any(|x| x.abs() > 1000));
    for (a, b) in plain.iter().zip(&half) {
        assert!((a - 2 * b).abs() <= 2, "{a} {b}");
    }
}

#[test]
fn a_group_is_one_room_and_one_echo_for_its_layers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    group(dir);
    let flat = |id: &str| json!({"op":"set","layer":id,"values":{"pan":0,"space":0}});
    edit(dir, json!([flat("kick"), flat("snare")]));
    let print = |name: &str| {
        cli(dir, &["render", "p", name], true);
        words(&dir.join(name).join("stems/drums.wav"))
    };
    let plain = print("plain");
    let start = fs::read(dir.join("p")).unwrap();
    // The same room on each layer, and once on the group, are the same sound:
    // the members play into one space.
    for (name, sends) in [
        ("room", json!({"room_send":0.8,"room_decay":2})),
        (
            "echo",
            json!({"delay_send":0.8,"delay_ms":180,"delay_feedback":0.5}),
        ),
        ("space", json!({"space":0.6})),
    ] {
        let on = |id: &str| json!({"op":"set","layer":id,"values":sends});
        fs::write(dir.join("p"), &start).unwrap();
        edit(dir, on("drums"));
        let shared = print(&format!("{name}-shared"));
        fs::write(dir.join("p"), &start).unwrap();
        edit(dir, json!([on("kick"), on("snare")]));
        let each = print(&format!("{name}-each"));
        let far = |a: &[i32], b: &[i32]| {
            let body = a.len() - 2 * 12_000;
            (0..body).map(|i| (a[i] - b[i]).abs()).max().unwrap()
        };
        assert!(far(&shared, &plain) > 20_000, "{name} is not heard");
        assert!(far(&shared, &each) < 40, "{name}: {}", far(&shared, &each));
    }
    // With no direct sound left, the group is the room alone.
    fs::write(dir.join("p"), &start).unwrap();
    edit(
        dir,
        json!({"op":"set","layer":"drums","values":{"room_send":0.8,"dry":0}}),
    );
    let room = print("only");
    let peak = |x: &[i32]| x[..2_000].iter().map(|x| x.abs()).max().unwrap();
    assert!(peak(&room) * 20 < peak(&plain));
    assert!(room.iter().any(|x| x.abs() > 1_000));
}

#[test]
fn a_filter_on_the_group_comes_after_the_distortion_inside_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup(dir);
    let bright = |name: &str, id: &str| {
        cli(dir, &["render", "p", name], true);
        let x = words(&dir.join(name).join(format!("stems/{id}.wav")));
        let square = |x: f64| x * x;
        let edges: f64 = x.windows(3).map(|w| square(f64::from(w[2] - w[0]))).sum();
        edges / x.iter().map(|&x| square(f64::from(x))).sum::<f64>()
    };
    edit(
        dir,
        json!({"op":"set","layer":"kick","values":{"space":0,"hard_clip":1,"low_pass_hz":400}}),
    );
    let before = bright("before", "kick");
    edit(
        dir,
        json!([
            {"op":"remove_lane","layer":"kick","param":"low_pass_hz"},
            {"op":"group","layers":["kick"],"group":"drums"},
            {"op":"set","layer":"drums","param":"low_pass_hz","value":400}
        ]),
    );
    let after = bright("after", "drums");
    assert!(after * 2. < before, "{after} {before}");
}
