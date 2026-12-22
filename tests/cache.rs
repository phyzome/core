//! The stem cache through the real CLI: cached prints are the same bytes as
//! clean ones, and every layer's hit, miss or rejection is reported.
mod common;

use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

/// The test ensemble's seven layers, three notes each in two beats.
fn score(dir: &Path) {
    let mut p = common::project("ensemble");
    p.beats = 2.;
    for layer in &mut p.layers {
        layer.notes.truncate(3);
        for (i, note) in layer.notes.iter_mut().enumerate() {
            note.beat = i as f64 * 0.5;
            note.len = 0.4;
        }
        layer.automation.clear();
    }
    fs::write(dir.join("p"), serde_json::to_vec(&p).unwrap()).unwrap();
}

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

/// Render with the cache log on; return the log.
fn render(dir: &Path, env: &[(&str, &str)], out: &str) -> Value {
    let mut env = env.to_vec();
    env.push(("PHYZOME_CACHE_LOG", "1"));
    let (_, stderr) = run(dir, &env, &["render", "p", out]).unwrap();
    let log: Value = serde_json::from_slice(&stderr).unwrap();
    log["phyzome_cache"].clone()
}

fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            for (inner, data) in tree(&path) {
                files.insert(format!("{name}/{inner}"), data);
            }
        } else {
            files.insert(name, fs::read(&path).unwrap());
        }
    }
    files
}

fn results(log: &Value) -> Vec<(String, String)> {
    log["layers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["layer"].as_str().unwrap().into(),
                e["result"].as_str().unwrap().into(),
            )
        })
        .collect()
}

#[test]
fn cached_prints_are_clean_prints_and_report_every_layer() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let cold = render(dir, &[], "cold");
    assert_eq!(cold["mode"], "on");
    assert_eq!(cold["hits"], 0);
    assert_eq!(cold["synthesized"].as_array().unwrap().len(), 7);
    assert!(
        cold["layers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["stored"] == true)
    );
    let clean = tree(&dir.join("cold"));
    assert!(clean.contains_key("stems/pad.wav") && clean.contains_key(".phyzome-export"));

    let warm = render(dir, &[], "warm");
    assert_eq!(warm["hits"], 7);
    assert_eq!(warm["synthesized"], json!([]));
    assert_eq!(tree(&dir.join("warm")), clean);

    let verify = render(dir, &[("PHYZOME_CACHE", "verify")], "verify");
    assert!(
        verify["layers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["verified"] == true)
    );
    assert_eq!(tree(&dir.join("verify")), clean);

    let off = render(dir, &[("PHYZOME_CACHE", "off")], "off");
    assert_eq!(off["mode"], "off");
    assert_eq!(off["layers"], json!([]));
    assert_eq!(tree(&dir.join("off")), clean);

    // Only the edited layer is synthesized; undo brings back every hit.
    let gain = json!({"op":"set","layer":"bass","param":"gain","value":0.5}).to_string();
    run(dir, &[], &["edit", "p", &gain]).unwrap();
    let edited = render(dir, &[], "edited");
    assert_eq!(edited["synthesized"], json!(["bass"]));
    assert_eq!(edited["hits"], 6);
    let mute = json!({"op":"set","layer":"pad","param":"mute","value":true}).to_string();
    run(dir, &[], &["edit", "p", &mute]).unwrap();
    let muted = render(dir, &[], "muted");
    assert!(results(&muted).contains(&("pad".into(), "silent".into())));
    run(dir, &[], &["undo", "p"]).unwrap();
    run(dir, &[], &["undo", "p"]).unwrap();
    let undone = render(dir, &[], "undone");
    assert_eq!(undone["hits"], 7);
    assert_eq!(tree(&dir.join("undone")), clean);

    // A damaged entry is rejected, synthesized again and replaced.
    let cache = dir.join(".phyzome-cache");
    let key = cold["layers"][4]["key"].as_str().unwrap();
    let entry = cache.join(format!("{key}.stem"));
    let mut bytes = fs::read(&entry).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&entry, bytes).unwrap();
    let repaired = render(dir, &[], "repaired");
    assert_eq!(
        results(&repaired)[4],
        (
            cold["layers"][4]["layer"].as_str().unwrap().into(),
            "rejected".into()
        )
    );
    assert!(
        repaired["layers"][4]["reason"]
            .as_str()
            .unwrap()
            .contains("payload hash")
    );
    assert_eq!(tree(&dir.join("repaired")), clean);

    let (status, _) = run(dir, &[], &["cache", "status"]).unwrap();
    assert_eq!(
        status["dir"],
        cache.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(status["entries"], 8);
    assert_eq!(status["usable"], true);
    assert_eq!(status["max_bytes"], 1_000_000_000);
    let (cleared, _) = run(dir, &[], &["cache", "clear"]).unwrap();
    assert_eq!(cleared["removed"], 8);
    let (status, _) = run(dir, &[], &["cache", "status"]).unwrap();
    assert_eq!(status["entries"], 0);

    // Without the log, stderr stays empty.
    let (_, stderr) = run(dir, &[], &["render", "p", "quiet"]).unwrap();
    assert!(stderr.is_empty());
    assert_eq!(tree(&dir.join("quiet")), clean);
}

/// A bed ducked by two later layers and a group ducked by a third, hot enough
/// for a common trim: every trigger is needed before its own turn, twice.
#[test]
fn a_duck_reuses_its_triggers_and_prints_the_same_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let edits = json!([
        {"op":"add_layer","id":"bus","voice":"group","gain":1,"pan":0,"tone":0.5,"space":0},
        {"op":"group","layers":["pad"],"group":"bus"},
        {"op":"duck","layer":"kick","settings":{"layer":"pluck","also":["hat"],
            "drop_db":12,"attack_ms":5,"release_ms":80}},
        {"op":"duck","layer":"bus","settings":{"layer":"hat","drop_db":9,
            "attack_ms":5,"release_ms":80}},
        {"op":"set","layer":"snare","values":{"gain":2.0}},
        {"op":"set","layer":"lead","values":{"gain":2.0}},
    ]);
    run(dir, &[], &["edit", "p", &edits.to_string()]).unwrap();
    let env = [("PHYZOME_CACHE", "off"), ("PHYZOME_CACHE_LOG", "1")];
    let (off, _) = run(dir, &env, &["render", "p", "off"]).unwrap();
    assert!(off["common_trim_db"].as_f64().unwrap() < 0.);
    let clean = tree(&dir.join("off"));

    let cold = render(dir, &[], "cold");
    assert_eq!(tree(&dir.join("cold")), clean);
    // Each layer is made once, however many ducks and passes read it.
    let mut made = BTreeMap::new();
    for (layer, result) in results(&cold) {
        *made.entry(layer).or_insert(0) += usize::from(result == "miss");
    }
    assert!(made.values().all(|n| *n == 1), "{made:?}");
    // A trigger is asked for with the first layer it ducks, so it comes before
    // its own turn, in the log and in every reply. Pass two only reads.
    let order = ["kick", "pluck", "hat", "bass", "snare", "lead", "pad"];
    let asked = [
        "kick", "pluck", "hat", "bass", "snare", "hat", "pluck", "lead", "pad", "hat",
    ];
    let passes = asked.iter().chain(&asked).map(|l| l.to_string());
    assert!(results(&cold).into_iter().map(|(l, _)| l).eq(passes));
    assert!(results(&cold)[10..].iter().all(|(_, r)| r == "hit"));
    assert_eq!(cold["synthesized"], json!(order));
    assert_eq!(off["synthesized"], json!(order));

    let warm = render(dir, &[], "warm");
    assert_eq!(warm["synthesized"], json!([]));
    assert_eq!(tree(&dir.join("warm")), clean);
    render(dir, &[("PHYZOME_CACHE", "verify")], "verify");
    assert_eq!(tree(&dir.join("verify")), clean);

    // Another trigger only makes that trigger again; the ducks still follow it.
    let tone = json!({"op":"set","layer":"hat","values":{"tone":0.9}}).to_string();
    run(dir, &[], &["edit", "p", &tone]).unwrap();
    let edited = render(dir, &[], "edited");
    assert_eq!(edited["synthesized"], json!(["hat"]));
    render(dir, &[("PHYZOME_CACHE", "off")], "edited-off");
    assert_eq!(tree(&dir.join("edited")), tree(&dir.join("edited-off")));

    // A muted trigger ducks nothing, and is neither made nor kept.
    let mute = json!({"op":"set","layer":"hat","values":{"mute":true}}).to_string();
    run(dir, &[], &["edit", "p", &mute]).unwrap();
    let muted = render(dir, &[], "muted");
    assert_eq!(muted["synthesized"], json!([]));
    let hats = results(&muted).into_iter().filter(|(l, _)| l == "hat");
    assert!(hats.map(|(_, r)| r).eq(["silent"; 6]));
    render(dir, &[("PHYZOME_CACHE", "off")], "muted-off");
    assert_eq!(tree(&dir.join("muted")), tree(&dir.join("muted-off")));
}

#[test]
fn continuous_seed_color_and_filter_lane_invalidate_a_noted_stem() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let score = json!({"title":"Air","beats":2,"bpm":120,
        "layers":[{"id":"air","voice":"round","space":0}]});
    run(dir, &[], &["new", "p", &score.to_string()]).unwrap();
    let note = json!({"op":"insert","layer":"air","note":{"beat":0,"len":1,"key":60,"vel":72}});
    run(dir, &[], &["edit", "p", &note.to_string()]).unwrap();

    let bed = |color: &str, seed: u32| json!({"op":"continuous","layer":"air","settings":{"color":color,"seed":seed}});
    let filter = json!({"op":"lane","layer":"air","lane":{"param":"noise_lowpass_hz",
        "points":[{"beat":0,"value":400},{"beat":2,"value":12000}]}});
    let mut previous = None;
    for (case, edit) in [
        ("pink42", bed("pink", 42)),
        ("pink43", bed("pink", 43)),
        ("white43", bed("white", 43)),
        ("filtered", filter),
    ] {
        run(dir, &[], &["edit", "p", &edit.to_string()]).unwrap();
        let cold = format!("{case}-cold");
        let warm = format!("{case}-warm");
        let off = format!("{case}-off");
        let miss = render(dir, &[], &cold);
        assert_eq!(results(&miss), [("air".into(), "miss".into())], "{case}");
        let hit = render(dir, &[], &warm);
        assert_eq!(results(&hit), [("air".into(), "hit".into())], "{case}");
        let disabled = render(dir, &[("PHYZOME_CACHE", "off")], &off);
        assert_eq!(disabled["mode"], "off");

        let mut clean = tree(&dir.join(off));
        assert!(
            tree(&dir.join(cold)) == clean,
            "{case}: cold differs from off"
        );
        assert!(
            tree(&dir.join(warm)) == clean,
            "{case}: warm differs from off"
        );
        let stem = clean.remove("stems/air.wav").unwrap();
        assert!(previous.as_ref() != Some(&stem), "{case}: unchanged stem");
        previous = Some(stem);
    }
}

#[test]
fn bad_settings_and_unsafe_locations_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    for env in [
        ("PHYZOME_CACHE", "maybe"),
        ("PHYZOME_CACHE_LOG", "true"),
        ("PHYZOME_CACHE_MAX_BYTES", "1 GB"),
        ("PHYZOME_CACHE_DIR", "relative/cache"),
    ] {
        let error = run(dir, &[env], &["render", "p", "out"]).unwrap_err();
        assert!(error["error"].as_str().unwrap().contains(env.0), "{error}");
        assert!(run(dir, &[env], &["cache", "status"]).is_err());
    }
    assert!(!dir.join("out").exists() && !dir.join(".phyzome-cache").exists());

    run(dir, &[], &["render", "p", "out"]).unwrap();
    let before = tree(&dir.join("out"));
    let inside = dir.join("out/stems/cache");
    for cache in [inside.as_path(), &dir.join("out"), dir] {
        let env = [("PHYZOME_CACHE_DIR", cache.to_str().unwrap())];
        assert!(
            run(dir, &env, &["render", "p", "out"]).is_err(),
            "{cache:?}"
        );
    }
    let env = [("PHYZOME_CACHE_DIR", inside.to_str().unwrap())];
    assert!(run(dir, &env, &["cache", "clear"]).is_err());
    assert_eq!(tree(&dir.join("out")), before, "export untouched");

    // A cache that cannot be created never fails or alters the print.
    fs::write(dir.join("file"), b"").unwrap();
    let blocked = dir.join("file/cache");
    let log = render(
        dir,
        &[("PHYZOME_CACHE_DIR", blocked.to_str().unwrap())],
        "again",
    );
    assert!(log["notes"][0].as_str().unwrap().contains("uncached"));
    assert_eq!(tree(&dir.join("again")), before);
}

fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn only_a_private_dedicated_directory_holds_the_cache() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir);
    let clean = {
        let env = [("PHYZOME_CACHE", "off")];
        run(dir, &env, &["render", "p", "clean"]).unwrap();
        tree(&dir.join("clean"))
    };

    // Someone's documents: used for nothing, and nothing written there.
    let docs = dir.join("docs");
    fs::create_dir(&docs).unwrap();
    chmod(&docs, 0o755);
    fs::write(docs.join("letter.txt"), b"keep").unwrap();
    // A directory others can write to, even if empty.
    let shared = dir.join("shared");
    fs::create_dir(&shared).unwrap();
    chmod(&shared, 0o775);
    for (cache, why) in [
        (&docs, "not empty"),
        (&shared, "writable by group or others"),
    ] {
        let env = [("PHYZOME_CACHE_DIR", cache.to_str().unwrap())];
        let name = format!("out-{}", cache.file_name().unwrap().to_str().unwrap());
        let log = render(dir, &env, &name);
        assert!(log["notes"][0].as_str().unwrap().contains(why), "{log}");
        assert!(results(&log).iter().all(|(_, r)| r == "uncached"));
        assert_eq!(tree(&dir.join(name)), clean);
        let (status, _) = run(dir, &env, &["cache", "status"]).unwrap();
        assert_eq!(status["usable"], false);
        assert!(status["reason"].as_str().unwrap().contains(why));
        let error = run(dir, &env, &["cache", "clear"]).unwrap_err();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains("refusing to clear")
        );
    }
    assert_eq!(names(&docs), ["letter.txt"]);
    assert!(names(&shared).is_empty());
    assert_eq!(fs::metadata(&shared).unwrap().mode() & 0o7777, 0o775);

    // A symlinked location is checked and used at its private target.
    let real = dir.join("scratch-cache");
    fs::create_dir(&real).unwrap();
    chmod(&real, 0o700);
    let link = dir.join("link");
    symlink(&real, &link).unwrap();
    let env = [("PHYZOME_CACHE_DIR", link.to_str().unwrap())];
    render(dir, &env, "first");
    let second = render(dir, &env, "second");
    assert_eq!(second["hits"], 7);
    assert_eq!(tree(&dir.join("second")), clean);
    let (status, _) = run(dir, &env, &["cache", "status"]).unwrap();
    assert_eq!(status["usable"], true);
    assert_eq!(
        status["real_dir"],
        real.canonicalize().unwrap().to_str().unwrap()
    );
    assert_eq!(status["entries"], 7);
    let (cleared, _) = run(dir, &env, &["cache", "clear"]).unwrap();
    assert_eq!(cleared["removed"], 7);

    // A cache directory the CLI creates is private.
    let created = dir.join(".phyzome-cache");
    render(dir, &[], "default");
    assert_eq!(fs::metadata(&created).unwrap().mode() & 0o7777, 0o700);
}
