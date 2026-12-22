//! `render` holds the output folder's lock only while it publishes, so renders
//! into one folder run side by side. These run real processes.
mod common;

use std::{
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::{Child, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

fn score(dir: &Path, file: &str, layer: &str) {
    let mut p = common::project("ensemble");
    p.layers.retain(|l| l.id == layer);
    fs::write(dir.join(file), serde_json::to_vec(&p).unwrap()).unwrap();
}

fn start(dir: &Path, source: &str, out: &str) -> Child {
    common::phyzome(dir)
        .env("PHYZOME_CACHE", "off")
        .args(["render", source, out])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn finish(child: Child) -> Output {
    child.wait_with_output().unwrap()
}

fn success(out: &Output) -> serde_json::Value {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn refusal(out: &Output) -> String {
    assert!(!out.status.success() && out.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&out.stderr).unwrap();
    error["error"].as_str().unwrap().to_owned()
}

/// The export holds exactly the files its manifest names, byte for byte.
fn intact(export: &Path) -> Vec<u8> {
    let manifest = fs::read(export.join(".phyzome-export")).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    let files = json["phyzome_export_v1"].as_object().unwrap();
    for (name, hash) in files {
        let bytes = fs::read(export.join(name)).unwrap();
        assert_eq!(
            blake3::hash(&bytes).to_hex().as_str(),
            hash.as_str().unwrap()
        );
    }
    let count = |dir: &Path| fs::read_dir(dir).unwrap().count();
    assert_eq!(count(export), 4);
    assert_eq!(count(&export.join("stems")), files.len() - 2);
    manifest
}

fn stages(dir: &Path) -> Vec<std::path::PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with(".phyzome-stage-")
        })
        .collect()
}

/// Lock `dir` as another writer would, start a render into it and return once
/// its audio is staged and it is left waiting to publish.
fn waiting(dir: &Path, source: &str, out: &str) -> (fs::File, Child) {
    let lock = fs::File::open(dir).unwrap();
    lock.try_lock().unwrap();
    let mut child = start(dir, source, out);
    let begun = Instant::now();
    while !stages(dir)
        .iter()
        .any(|s| s.join(".phyzome-export").exists())
    {
        assert!(child.try_wait().unwrap().is_none(), "render ended early");
        assert!(begun.elapsed() < Duration::from_secs(120), "no stage");
        sleep(Duration::from_millis(10));
    }
    sleep(Duration::from_millis(300));
    assert!(child.try_wait().unwrap().is_none(), "render did not wait");
    (lock, child)
}

#[test]
fn renders_to_two_destinations_of_one_folder_both_succeed() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    score(dir, "b", "kick");
    for round in 0..3 {
        let a = start(dir, "a", "one");
        let b = start(dir, "b", "two");
        let (a, b) = (finish(a), finish(b));
        assert_eq!(success(&a)["replaced"], round > 0);
        assert_eq!(success(&b)["replaced"], round > 0);
        intact(&dir.join("one"));
        intact(&dir.join("two"));
        assert!(stages(dir).is_empty());
    }
}

#[test]
fn renders_to_one_destination_leave_one_whole_export() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    score(dir, "b", "kick");
    success(&finish(start(dir, "a", "ref-a")));
    success(&finish(start(dir, "b", "ref-b")));
    let whole = [intact(&dir.join("ref-a")), intact(&dir.join("ref-b"))];
    for round in 0..4 {
        let out = format!("out-{}", round / 2);
        let a = start(dir, "a", &out);
        let b = start(dir, "b", &out);
        let (a, b) = (finish(a), finish(b));
        let replaced = [success(&a), success(&b)]
            .iter()
            .filter(|r| r["replaced"] == true)
            .count();
        assert_eq!(replaced, if round % 2 == 0 { 1 } else { 2 });
        assert!(whole.contains(&intact(&dir.join(&out))));
        assert!(stages(dir).is_empty());
    }
}

#[test]
fn foreign_folder_is_refused_and_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    fs::create_dir(dir.join("mine")).unwrap();
    fs::write(dir.join("mine/keep"), b"unique").unwrap();
    let error = refusal(&finish(start(dir, "a", "mine")));
    assert!(error.contains("new directory"), "{error}");
    assert_eq!(fs::read(dir.join("mine/keep")).unwrap(), b"unique");
    assert_eq!(fs::read_dir(dir.join("mine")).unwrap().count(), 1);
    assert!(stages(dir).is_empty());
}

/// The reply lists the files, stems and length of the export in `dir/out`.
fn describes(reply: &serde_json::Value, of: &serde_json::Value) {
    for key in ["stems", "frames", "seconds", "tail_seconds"] {
        let text = of[key].to_string().replace("ref/", "out/");
        assert_eq!(reply[key].to_string(), text, "{key}");
    }
}

#[test]
fn a_lock_released_during_the_wait_lets_the_render_publish() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    let reference = success(&finish(start(dir, "a", "ref")));
    let (lock, child) = waiting(dir, "a", "out");
    assert!(!dir.join("out").exists());
    // An edit made meanwhile reaches neither the export nor the reply: one
    // layer removed, another added and the score made longer.
    let mut edited = common::project("ensemble");
    edited.layers.retain(|l| l.id == "kick");
    edited.beats += 4.;
    fs::write(dir.join("a"), serde_json::to_vec(&edited).unwrap()).unwrap();
    drop(lock);
    let reply = success(&finish(child));
    assert_eq!(reply["replaced"], false);
    describes(&reply, &reference);
    assert_eq!(intact(&dir.join("out")), intact(&dir.join("ref")));
    assert!(stages(dir).is_empty());
}

#[test]
fn a_score_moved_during_the_render_does_not_fail_it() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    let reference = success(&finish(start(dir, "a", "ref")));
    let (lock, child) = waiting(dir, "a", "out");
    fs::rename(dir.join("a"), dir.join("moved")).unwrap();
    drop(lock);
    describes(&success(&finish(child)), &reference);
    assert_eq!(intact(&dir.join("out")), intact(&dir.join("ref")));
}

#[test]
fn a_stage_name_is_refused_as_a_destination() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");
    // A finished export, as another render's stage is just before it publishes.
    success(&finish(start(dir, "a", "ref")));
    let stage = dir.join(".phyzome-stage-other");
    fs::rename(dir.join("ref"), &stage).unwrap();
    let before = intact(&stage);
    score(dir, "a", "kick");
    for name in [".phyzome-stage-other", ".PHYZOME-STAGE-new/"] {
        let error = refusal(&finish(start(dir, "a", name)));
        assert!(error.contains("reserved output path"), "{error}");
    }
    assert_eq!(intact(&stage), before);
    assert_eq!(stages(dir), [stage]);
}

#[test]
fn what_took_the_destination_during_the_render_is_left_alone() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    score(dir, "a", "bass");

    let (lock, child) = waiting(dir, "a", "folder");
    fs::create_dir(dir.join("folder")).unwrap();
    drop(lock);
    let error = refusal(&finish(child));
    assert!(error.contains("new directory"), "{error}");
    assert_eq!(fs::read_dir(dir.join("folder")).unwrap().count(), 0);

    success(&finish(start(dir, "a", "old")));
    let (lock, child) = waiting(dir, "a", "old");
    fs::write(dir.join("old/notes"), b"unique").unwrap();
    drop(lock);
    let error = refusal(&finish(child));
    assert!(error.contains("new directory"), "{error}");
    assert_eq!(fs::read(dir.join("old/notes")).unwrap(), b"unique");

    let (lock, child) = waiting(dir, "a", "link");
    symlink("folder", dir.join("link")).unwrap();
    drop(lock);
    refusal(&finish(child));
    assert_eq!(
        fs::read_link(dir.join("link")).unwrap(),
        Path::new("folder")
    );
    assert_eq!(fs::read_dir(dir.join("folder")).unwrap().count(), 0);
    assert!(stages(dir).is_empty());
}

#[test]
fn a_parent_swapped_during_the_render_receives_nothing() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (parent, away) = (dir.join("parent"), dir.join("away"));
    fs::create_dir(&parent).unwrap();
    score(&parent, "a", "bass");
    let (lock, child) = waiting(&parent, "a", "out");
    fs::rename(&parent, &away).unwrap();
    fs::create_dir(&parent).unwrap();
    drop(lock);
    let error = refusal(&finish(child));
    assert!(error.contains("output parent"), "{error}");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    assert!(!away.join("out").exists());
}
