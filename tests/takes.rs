//! Takes, redo and the A/B audition through the real CLI, on throwaway copies.
mod common;

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn fixture() -> Value {
    json!({"version":1,"title":"Return","seed":9,"beats":8,"bpm":90,"layers":[
        {"id":"bed","voice":"poly","gain":0.2,"pan":0,"tone":0.4,"space":0.1,
         "mute":false,"automation":[],"notes":[
            {"beat":0,"len":8,"key":50,"vel":72},{"beat":0,"len":8,"key":57,"vel":66}]},
        {"id":"line","voice":"velvet","gain":0.2,"pan":0,"tone":0.4,"space":0,
         "mute":false,"automation":[],"notes":[
            {"beat":0.5,"len":0.5,"key":69,"vel":80},{"beat":1.5,"len":0.5,"key":64,"vel":72},
            {"beat":2.5,"len":0.5,"key":66,"vel":76},{"beat":4.5,"len":0.5,"key":62,"vel":70}]},
        {"id":"low","voice":"round","gain":0.25,"pan":0,"tone":0.4,"space":0,
         "mute":false,"automation":[],"notes":[
            {"beat":0,"len":2,"key":38,"vel":90},{"beat":4,"len":2,"key":43,"vel":90}]}
    ]})
}

/// A one-layer project for `new`, where a test needs a new project file.
const PIECE: &str = r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"bass","voice":"bass"}]}"#;

struct T(tempfile::TempDir);

impl T {
    fn new(project: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("p"), project.to_string()).unwrap();
        Self(dir)
    }
    fn dir(&self) -> &Path {
        self.0.path()
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir().join(name)
    }
    fn run(&self, args: &[&str]) -> Result<Value, Value> {
        let out = common::phyzome(self.dir()).args(args).output().unwrap();
        if out.status.success() {
            Ok(serde_json::from_slice(&out.stdout).unwrap())
        } else {
            assert!(out.stdout.is_empty());
            Err(serde_json::from_slice(&out.stderr).unwrap())
        }
    }
    fn ok(&self, args: &[&str]) -> Value {
        self.run(args).unwrap_or_else(|e| panic!("{args:?}: {e}"))
    }
    /// A refusal that leaves every file (project, journal, redo, takes) as it was.
    fn refuse(&self, args: &[&str]) -> String {
        let before = self.files();
        let err = self.run(args).expect_err(&format!("{args:?} should fail"));
        assert_eq!(self.files(), before, "{args:?} changed files");
        err["error"].as_str().unwrap().into()
    }
    fn edit(&self, op: Value) -> Value {
        self.ok(&["edit", "p", &op.to_string()])
    }
    fn edit_file(&self, file: &str, op: Value) -> Value {
        self.ok(&["edit", file, &op.to_string()])
    }
    fn project(&self) -> Vec<u8> {
        fs::read(self.path("p")).unwrap()
    }
    fn take(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(&format!(".p.phyzome-takes/{name}.json"))).unwrap()
    }
    fn revision(&self) -> String {
        self.ok(&["inspect", "p", "--revision"])["revision"]
            .as_str()
            .unwrap()
            .into()
    }
    /// Every file under the directory except the stem cache.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path.strip_prefix(root).unwrap().display().to_string();
                if rel == ".phyzome-cache" {
                    continue;
                }
                let kind = path.symlink_metadata().unwrap().file_type();
                if kind.is_dir() {
                    out.insert(rel + "/", vec![]);
                    walk(root, &path, out);
                } else if kind.is_file() {
                    out.insert(rel, fs::read(&path).unwrap());
                } else if kind.is_symlink() {
                    let target = fs::read_link(&path).unwrap();
                    let bytes = target.as_os_str().as_encoded_bytes().to_vec();
                    out.insert(rel + "/link", bytes);
                } else {
                    // Record special entries without opening a FIFO for reading.
                    out.insert(rel + "/special", vec![]);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(self.dir(), self.dir(), &mut out);
        out
    }
    /// The project, journal and redo file, as they are on disk.
    fn history(&self) -> [Option<Vec<u8>>; 3] {
        ["p", ".p.phyzome-undo", ".p.phyzome-redo"].map(|f| fs::read(self.path(f)).ok())
    }
    fn put(&self, state: &[Option<Vec<u8>>; 3]) {
        for (name, bytes) in ["p", ".p.phyzome-undo", ".p.phyzome-redo"]
            .iter()
            .zip(state)
        {
            match bytes {
                Some(b) => fs::write(self.path(name), b).unwrap(),
                None => {
                    let _ = fs::remove_file(self.path(name));
                }
            }
        }
    }
}

fn gain(layer: &str, value: f64) -> Value {
    json!({"op":"set","layer":layer,"param":"gain","value":value})
}

#[test]
fn summary_is_stable_in_score_order_and_includes_the_print_tail() {
    let mut p = fixture();
    p["layers"].as_array_mut().unwrap().swap(0, 2);
    let t = T::new(&p);
    let revision = t.revision();
    let before = t.files();
    // Eight beats at 90 bpm = 256,000 frames, plus four seconds at 48 kHz.
    let expected = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "ok": true, "command": "summary", "summary_version": 1, "revision": revision,
        "title": "Return", "bpm": 90.0, "beats": 8.0, "layers": ["low", "line", "bed"],
        "sample_rate": 48_000, "duration_frames": 448_000,
        "duration_seconds": 448_000.0 / 48_000.0, "active_take": null
    });
    let summary = || {
        let out = common::phyzome(t.dir())
            .args(["summary", "p"])
            .output()
            .unwrap();
        assert!(out.status.success());
        out.stdout
    };
    let bytes = summary();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
    assert_eq!(summary(), bytes);
    let schema = &t.ok(&["schema"])["outputs"]["summary"];
    assert_eq!(schema["properties"]["summary_version"]["const"], 1);
    assert_eq!(
        schema["required"].as_array().unwrap().len(),
        expected.as_object().unwrap().len()
    );
    for key in schema["required"].as_array().unwrap() {
        assert!(expected.get(key.as_str().unwrap()).is_some());
    }
    assert_eq!(t.files(), before);
}

fn assert_selection(t: &T, current: &[&str], active: Option<&str>) -> Value {
    let list = t.ok(&["take", "p", "list"]);
    let summary = t.ok(&["summary", "p"]);
    assert_eq!(list.get("active_take"), Some(&json!(active)));
    assert_eq!(summary.get("active_take"), Some(&json!(active)));
    let mut matches = Vec::new();
    for take in list["takes"].as_array().unwrap() {
        let name = take["name"].as_str().unwrap();
        assert_eq!(take["active"], active == Some(name), "{name}");
        assert_eq!(take["current"], current.contains(&name), "{name}");
        if take["current"] == true {
            matches.push(name);
        }
    }
    assert_eq!(matches, current);
    list
}

#[test]
fn active_take_follows_each_revision_without_editing_history() {
    let t = T::new(&fixture());
    t.edit(gain("line", 0.3));
    for name in ["a", "b", "c"] {
        t.ok(&["take", "p", "save", name]);
    }
    let first = &["a", "b", "c"];
    assert_selection(&t, first, Some("c"));
    t.edit(gain("bed", 0.4));
    assert_selection(&t, &[], None);
    let second_revision = t.revision();
    for name in ["d", "e"] {
        t.ok(&["take", "p", "save", name]);
    }
    t.ok(&["undo", "p"]);
    assert_selection(&t, first, Some("c"));

    // Both undo and redo have entries. Selecting another byte match touches neither.
    let history = t.history();
    let err = t.refuse(&["take", "p", "restore", "b", "--if-match", &second_revision]);
    assert!(err.contains("stale revision"), "{err}");
    assert_selection(&t, first, Some("c"));
    let selected = t.ok(&["take", "p", "restore", "b", "--if-match", &t.revision()]);
    assert_eq!(selected["changed"], false);
    assert_eq!(t.history(), history);
    assert_selection(&t, first, Some("b"));
    t.ok(&["redo", "p"]);
    assert_selection(&t, &["d", "e"], Some("e"));
    t.ok(&["undo", "p"]);
    assert_selection(&t, first, Some("b"));
    assert_eq!(t.ok(&["take", "p", "restore", "d"])["changed"], true);
    assert_selection(&t, &["d", "e"], Some("d"));
}

fn assert_damaged_preference(t: &T, file: &str) {
    let before = t.files();
    let list = assert_selection(t, &[], None);
    assert_eq!(list["takes"], json!([]));
    assert_eq!(list["damaged"].as_array().unwrap().len(), 1);
    assert_eq!(list["damaged"][0]["file"], file);
    assert_eq!(t.files(), before);
    for args in [
        ["take", "p", "restore", "b"],
        ["take", "p", "mix", r#"{"layers":{"line":"b"}}"#],
    ] {
        let err = t.refuse(&args);
        if file == "B.json" {
            assert!(err.contains("unknown take b"), "{err}");
        }
    }

    // A valid byte match sorts after the rejected name. Neither lookup may pick b.
    fs::copy(t.path("p"), t.path(".p.phyzome-takes/z.json")).unwrap();
    let list = assert_selection(t, &["z"], Some("z"));
    assert_eq!(list["damaged"][0]["file"], file);
    fs::remove_file(t.path(".p.phyzome-takes/.active-v1")).unwrap();
    assert_selection(t, &["z"], Some("z"));
}

#[test]
fn case_only_rename_invalidates_the_preferred_take_with_folding_probe() {
    use std::io::Write;

    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "b"]);
    let dir = t.path(".p.phyzome-takes");
    fs::rename(dir.join("b.json"), dir.join("intermediate")).unwrap();
    fs::rename(dir.join("intermediate"), dir.join("B.json")).unwrap();
    // Probe the actual takes directory, not the OS default. Keep the result
    // visible in successful test logs even under libtest output capture.
    let folding = dir.join("b.json").try_exists().unwrap();
    if folding {
        assert_eq!(t.take("b"), t.project());
    }
    // Written to stdout directly on purpose (see above): `println!` would be captured.
    #[allow(clippy::explicit_write)]
    writeln!(std::io::stdout(), "B.json resolves as b.json: {folding}").unwrap();
    assert_damaged_preference(&t, "B.json");
}

fn assert_non_file_take(create: impl FnOnce(&Path)) {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "x"]);
    let path = t.path(".p.phyzome-takes/x.json");
    fs::rename(&path, t.path("original")).unwrap();
    create(&path);
    let before = t.files();
    let list = assert_selection(&t, &[], None);
    assert_eq!(list["takes"], json!([]));
    assert_eq!(list["damaged"].as_array().unwrap().len(), 1);
    assert_eq!(list["damaged"][0]["file"], "x.json");
    assert_eq!(t.files(), before);
    t.refuse(&["take", "p", "restore", "x"]);
}

#[test]
fn directory_is_not_a_take() {
    assert_non_file_take(|path| fs::create_dir(path).unwrap());
}

#[cfg(unix)]
#[test]
fn fifo_is_not_a_take() {
    assert_non_file_take(|path| {
        let status = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success());
    });
}

#[cfg(unix)]
#[test]
fn symlink_to_identical_bytes_is_not_a_take() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "b"]);
    let path = t.path(".p.phyzome-takes/b.json");
    fs::rename(&path, t.path("original")).unwrap();
    std::os::unix::fs::symlink(t.path("original"), path).unwrap();
    assert_eq!(t.take("b"), t.project());
    assert_damaged_preference(&t, "b.json");
}

#[test]
fn interrupted_selection_after_save_and_restore_can_be_repaired_without_edits() {
    let t = T::new(&fixture());
    let path = t.path(".p.phyzome-takes/.active-v1");
    t.ok(&["take", "p", "save", "z"]);
    for command in ["save", "restore"] {
        if command == "restore" {
            t.ok(&["take", "p", "restore", "z"]);
            t.edit(gain("bed", 0.4));
            t.ok(&["take", "p", "save", "other"]);
        }
        let stale = fs::read(&path).unwrap();
        let result = t.ok(&["take", "p", command, "a"]);
        if command == "restore" {
            assert_eq!(result["changed"], true);
        }
        // The musical write landed, but publication of the preference did not.
        fs::write(&path, &stale).unwrap();
        let history = t.history();
        assert_eq!(t.project(), t.take("a"));
        assert_selection(&t, &["a", "z"], Some("z"));
        assert_eq!(fs::read(&path).unwrap(), stale);
        assert_eq!(t.ok(&["take", "p", "restore", "a"])["changed"], false);
        assert_selection(&t, &["a", "z"], Some("a"));
        assert_eq!(t.history(), history);
    }
}

#[test]
fn saving_after_deletion_prunes_only_the_missing_preference_from_a_full_map() {
    let mut project = fixture();
    let t = T::new(&project);
    let dir = t.path(".p.phyzome-takes");
    let mut save_revision = |i| {
        let name = format!("t{i}");
        project["title"] = json!(name);
        fs::write(t.path("p"), project.to_string()).unwrap();
        let saved = t.ok(&["take", "p", "save", &name]);
        (saved["revision"].as_str().unwrap().to_owned(), name)
    };
    let preferences = || {
        let bytes = fs::read(dir.join(".active-v1")).unwrap();
        let metadata: Value = serde_json::from_slice(&bytes).unwrap();
        metadata["phyzome_active_v1"].clone()
    };
    let mut expected: BTreeMap<_, _> = (0..64).map(&mut save_revision).collect();
    assert_eq!(expected.len(), 64);
    assert_eq!(preferences(), json!(expected));
    fs::remove_file(dir.join("t31.json")).unwrap();
    expected.retain(|_, name| name.as_str() != "t31");
    let (revision, name) = save_revision(64);
    expected.insert(revision, name);
    assert_eq!(expected.len(), 64);
    assert_eq!(preferences(), json!(expected));
    assert_selection(&t, &["t64"], Some("t64"));
}

#[test]
fn damaged_selection_cannot_clobber_a_project_or_take() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    t.edit(gain("bed", 0.4));
    fs::write(t.path(".p.phyzome-takes/.active-v1"), b"unrelated").unwrap();
    for args in [
        &["summary", "p"][..],
        &["take", "p", "list"],
        &["take", "p", "save", "b"],
        &["take", "p", "restore", "a"],
    ] {
        assert!(t.refuse(args).contains("invalid .active-v1"));
    }
}

#[test]
fn legacy_takes_choose_first_lexical_byte_match_without_migration() {
    let t = T::new(&fixture());
    let dir = t.path(".p.phyzome-takes");
    fs::create_dir(&dir).unwrap();
    for name in ["z.json", "b.json"] {
        fs::copy(t.path("p"), dir.join(name)).unwrap();
    }
    // Same score but different bytes: not a candidate, even though it sorts first.
    let pretty = serde_json::to_vec_pretty(&fixture()).unwrap();
    fs::write(dir.join("a.json"), pretty).unwrap();
    let before = t.files();
    assert_selection(&t, &["b", "z"], Some("b"));
    assert_eq!(t.files(), before);
}

#[test]
fn takes_are_exact_copies_that_never_change() {
    let t = T::new(&fixture());
    let original = t.project();
    let saved = t.ok(&["take", "p", "save", "a"]);
    assert_eq!(saved["revision"], t.revision());
    assert_eq!(t.take("a"), original);
    // Saving touches neither the project nor the journal.
    assert_eq!(t.history(), [Some(original.clone()), None, None]);
    t.edit(gain("line", 0.3));
    t.edit(json!({"op":"set","layer":"low","param":"tone","value":0.7}));
    let edited = t.project();
    t.ok(&["take", "p", "save", "b", "--if-match", &t.revision()]);
    let err = t.refuse(&["take", "p", "save", "a"]);
    assert!(
        err.contains("take a already exists; takes are immutable"),
        "{err}"
    );
    let err = t.refuse(&["take", "p", "save", "c", "--if-match", &"0".repeat(64)]);
    assert!(err.contains("stale revision"), "{err}");
    for bad in ["A", "../a", ".a", "a/b", "a.json", "@current", ""] {
        let err = t.refuse(&["take", "p", "save", bad]);
        assert!(
            err.contains("take name") || err.contains("@current"),
            "{bad}: {err}"
        );
    }
    let list = t.ok(&["take", "p", "list"]);
    let takes = list["takes"].as_array().unwrap();
    assert_eq!(takes.len(), 2);
    assert_eq!(takes[0]["name"], "a");
    assert_eq!(takes[0]["current"], false);
    assert_eq!(takes[0]["differs"]["layers"], json!(["line", "low"]));
    assert_eq!(takes[0]["mixable"], true);
    assert_eq!(takes[0]["layers"], json!(["bed", "line", "low"]));
    assert_eq!(takes[1]["current"], true);
    assert_eq!(takes[1]["revision"], t.revision());
    assert_eq!(takes[1]["bytes"], edited.len());
    assert_eq!(list["damaged"], json!([]));
    // Restore, undo, redo, mix: the takes never change.
    t.ok(&["take", "p", "restore", "a"]);
    assert_eq!(t.project(), original);
    t.ok(&["undo", "p"]);
    t.ok(&["redo", "p"]);
    t.ok(&["take", "p", "mix", r#"{"layers":{"low":"b"}}"#]);
    t.ok(&["take", "p", "restore", "b"]);
    assert_eq!(t.project(), edited);
    assert_eq!(t.take("a"), original);
    assert_eq!(t.take("b"), edited);
}

#[test]
fn list_reports_damaged_entries_and_limits_hold() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    let dir = t.path(".p.phyzome-takes");
    fs::write(dir.join("bad.json"), b"{\"version\":1}").unwrap();
    fs::write(dir.join("notes.txt"), b"hello").unwrap();
    fs::write(dir.join(".partial-abc"), b"{").unwrap();
    fs::create_dir(dir.join("sub")).unwrap();
    let list = t.ok(&["take", "p", "list"]);
    assert_eq!(list["takes"].as_array().unwrap().len(), 1);
    let damaged: Vec<&str> = list["damaged"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["file"].as_str().unwrap())
        .collect();
    assert_eq!(damaged, [".partial-abc", "bad.json", "notes.txt", "sub"]);
    assert!(
        list["damaged"][1]["error"]
            .as_str()
            .unwrap()
            .contains("take bad is damaged")
    );
    let err = t.refuse(&["take", "p", "restore", "bad"]);
    assert!(err.contains("take bad is damaged"), "{err}");
    let err = t.refuse(&["take", "p", "restore", "nope"]);
    assert!(err.contains("unknown take nope"), "{err}");
    // A take of more than 64 MiB in all is refused (a sparse file is enough).
    let big = fs::File::create(dir.join("big.json")).unwrap();
    big.set_len(64 << 20).unwrap();
    let err = t.refuse(&["take", "p", "save", "c"]);
    assert!(err.contains("limited to 67108864 bytes"), "{err}");
    fs::remove_file(dir.join("big.json")).unwrap();
    for i in 0..59 {
        fs::write(dir.join(format!("x{i}.json")), b"").unwrap();
    }
    let err = t.refuse(&["take", "p", "save", "c"]);
    assert!(err.contains("at most 64 takes"), "{err}");
    // The takes directory must be a directory.
    let u = T::new(&fixture());
    fs::write(u.path(".p.phyzome-takes"), b"").unwrap();
    let err = u.refuse(&["take", "p", "save", "a"]);
    assert!(err.contains("is not a directory"), "{err}");
}

#[cfg(target_os = "macos")]
const APPLEDOUBLE: &[u8] = b"\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X        \x00\x02\
    \x00\x00\x00\x09\x00\x00\x00\x32\x00\x00\x00\x20\
    \x00\x00\x00\x02\x00\x00\x00\x52\x00\x00\x00\x00\
    \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
    \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";

#[cfg(target_os = "macos")]
#[test]
fn appledouble_take_list_ignores_only_confirmed_companions() {
    use std::os::unix::fs::symlink;
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    let dir = t.path(".p.phyzome-takes");
    for name in ["._a.json", "._.active-v1"] {
        fs::write(dir.join(name), APPLEDOUBLE).unwrap();
    }
    let list = t.ok(&["take", "p", "list"]);
    assert_eq!(list["damaged"], json!([]));
    assert_eq!(list["takes"][0]["name"], "a");
    assert_eq!(list["active_take"], "a");
    for name in ["._a.json", "._.active-v1"] {
        assert_eq!(fs::read(dir.join(name)).unwrap(), APPLEDOUBLE);
    }

    for name in [
        "broken.json",
        "hard.json",
        "UPPER.json",
        "notes.txt",
        "short.json",
        "range.json",
    ] {
        fs::write(dir.join(name), t.take("a")).unwrap();
    }
    fs::write(dir.join("._broken.json"), b"not AppleDouble").unwrap();
    fs::write(dir.join("._short.json"), &APPLEDOUBLE[..8]).unwrap();
    let mut out_of_range = APPLEDOUBLE.to_vec();
    out_of_range[49] = 1;
    fs::write(dir.join("._range.json"), out_of_range).unwrap();
    for name in [
        "._orphan.json",
        "._notes.txt",
        "._upper.json",
        "._linked.json",
        "._hardbase.json",
    ] {
        fs::write(dir.join(name), APPLEDOUBLE).unwrap();
    }
    symlink("a.json", dir.join("linked.json")).unwrap();
    fs::write(t.path("other.json"), t.take("a")).unwrap();
    fs::hard_link(t.path("other.json"), dir.join("hardbase.json")).unwrap();
    t.ok(&["take", "p", "save", "sym"]);
    symlink("._.active-v1", dir.join("._sym.json")).unwrap();
    fs::write(t.path("metadata"), APPLEDOUBLE).unwrap();
    fs::hard_link(t.path("metadata"), dir.join("._hard.json")).unwrap();
    let list = t.ok(&["take", "p", "list"]);
    let damaged: Vec<_> = list["damaged"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["file"].as_str().unwrap())
        .filter(|name| name.starts_with("._"))
        .collect();
    assert_eq!(
        damaged,
        [
            "._broken.json",
            "._hard.json",
            "._hardbase.json",
            "._linked.json",
            "._notes.txt",
            "._orphan.json",
            "._range.json",
            "._short.json",
            "._sym.json",
            "._upper.json",
        ]
    );
}

#[cfg(target_os = "macos")]
#[test]
fn appledouble_take_quota_excludes_only_confirmed_companions() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    let dir = t.path(".p.phyzome-takes");
    for name in ["._a.json", "._.active-v1"] {
        fs::write(dir.join(name), APPLEDOUBLE).unwrap();
    }
    let filler = fs::File::create(dir.join("big.json")).unwrap();
    for i in 0..61 {
        fs::write(dir.join(format!("x{i}.json")), b"").unwrap();
    }
    let full = (64 << 20) - 2 * t.project().len() as u64;
    filler.set_len(full).unwrap();
    // An orphan is still an entry. Once removed, b fits exactly at both caps.
    let orphan = dir.join("._orphan.json");
    fs::write(&orphan, APPLEDOUBLE).unwrap();
    let err = t.run(&["take", "p", "save", "b"]).unwrap_err();
    assert!(err["error"].as_str().unwrap().contains("at most 64 takes"));
    fs::remove_file(orphan).unwrap();
    t.ok(&["take", "p", "save", "b"]);
    let err = t.run(&["take", "p", "save", "c"]).unwrap_err();
    assert!(err["error"].as_str().unwrap().contains("at most 64 takes"));
}

#[cfg(target_os = "macos")]
#[test]
fn appledouble_take_refuses_foreign_selection_companion_before_saving() {
    let t = T::new(&fixture());
    let dir = t.path(".p.phyzome-takes");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("._.active-v1"), b"foreign bytes").unwrap();
    let before = t.files();
    let err = t.run(&["take", "p", "save", "a"]).unwrap_err();
    assert!(err["error"].as_str().unwrap().contains("._.active-v1"));
    assert_eq!(t.files(), before);
}

#[test]
fn restore_is_one_guarded_reversible_edit() {
    let t = T::new(&fixture());
    let original = t.project();
    t.ok(&["take", "p", "save", "a"]);
    t.edit(gain("line", 0.3));
    let edited = t.project();
    let journal = fs::read(t.path(".p.phyzome-undo")).unwrap();
    let err = t.refuse(&["take", "p", "restore", "a", "--if-match", &"f".repeat(64)]);
    assert!(err.contains("stale revision"), "{err}");
    let done = t.ok(&["take", "p", "restore", "a", "--if-match", &t.revision()]);
    assert_eq!(
        (done["changed"].clone(), done["layers_changed"].clone()),
        (json!(true), json!(["line"]))
    );
    assert_eq!(t.project(), original);
    // Restoring the state the project has is a no-op that writes nothing.
    let files = t.files();
    let again = t.ok(&["take", "p", "restore", "a"]);
    assert_eq!(again["changed"], false);
    assert_eq!(t.files(), files);
    t.ok(&["undo", "p"]);
    assert_eq!(t.project(), edited);
    assert_eq!(fs::read(t.path(".p.phyzome-undo")).unwrap(), journal);
    t.ok(&["redo", "p"]);
    assert_eq!(t.project(), original);
    assert_eq!(
        t.run(&["redo", "p"]).unwrap_err()["error"],
        "nothing to redo"
    );
}

#[test]
fn tempo_map_alone_makes_a_take_incompatible_until_undo() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "flat"]);
    t.edit(json!({"op":"tempo","bpm":90,"tempo_map":[{"beat":4,"bpm":120}]}));
    let list = t.ok(&["take", "p", "list"]);
    let flat = &list["takes"][0];
    assert_eq!(flat["differs"]["project"], json!(["tempo_map"]));
    assert_eq!(flat["mixable"], false);
    let err = t.refuse(&["take", "p", "mix", r#"{"layers":{"line":"flat"}}"#]);
    assert!(err.contains("its tempo_map differs"), "{err}");
    t.ok(&["undo", "p"]);
    assert_eq!(t.ok(&["take", "p", "list"])["takes"][0]["mixable"], true);
}

#[test]
fn mix_takes_whole_layers_from_versions_with_the_same_timing() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    t.edit(gain("line", 0.3));
    let line_only = t.project();
    t.edit(json!({"op":"set","layer":"low","param":"tone","value":0.7}));
    t.edit(json!({"op":"section","section":{"id":"call","start":0,"end":4}}));
    t.ok(&["take", "p", "save", "b"]);
    t.ok(&["take", "p", "restore", "a"]);
    let journal = fs::read(t.path(".p.phyzome-undo")).unwrap();
    // "line from b, everything else from a" is a's bytes with only that edit.
    let mixed = t.ok(&["take", "p", "mix", r#"{"base":"a","layers":{"line":"b"}}"#]);
    assert_eq!(mixed["layers_changed"], json!(["line"]));
    assert_eq!(mixed["from"], json!({"line":"b"}));
    assert_eq!(t.project(), line_only);
    // Memory is the base's: b's section did not come along.
    assert!(t.ok(&["inspect", "p"]).get("memory").is_none());
    // One undo step.
    t.ok(&["undo", "p"]);
    assert_eq!(t.project(), t.take("a"));
    assert_eq!(fs::read(t.path(".p.phyzome-undo")).unwrap(), journal);
    t.ok(&["redo", "p"]);
    // A mix that changes nothing writes nothing.
    let files = t.files();
    let same = t.ok(&[
        "take",
        "p",
        "mix",
        r#"{"layers":{"line":"@current","bed":"b"}}"#,
    ]);
    assert_eq!(same["changed"], false);
    assert_eq!(t.files(), files);
    // A version at another tempo, length or seed is refused, naming them.
    t.edit(json!({"op":"tempo","bpm":96}));
    t.ok(&["take", "p", "save", "fast"]);
    t.ok(&["undo", "p"]);
    let err = t.refuse(&["take", "p", "mix", r#"{"layers":{"line":"fast"}}"#]);
    assert!(
        err.contains("cannot take line from fast: its bpm differs from the base @current (bpm 96 against bpm 90)"),
        "{err}"
    );
    for (req, why) in [
        (r#"{"layers":{"kick":"b"}}"#, "unknown layer kick in b"),
        (r#"{"layers":{"line":"zz"}}"#, "unknown take zz"),
        (r#"{"layers":{}}"#, "at least one layer"),
        (r#"{"layers":{"line":"b","line":"a"}}"#, "listed twice"),
        (r#"{"layers":{"line":"b"},"memory":"b"}"#, "unknown field"),
        (
            r#"{"base":null,"layers":{"line":"b"}}"#,
            "invalid mix request",
        ),
    ] {
        let err = t.refuse(&["take", "p", "mix", req]);
        assert!(err.contains(why), "{req}: {err}");
    }
    let err = t.refuse(&[
        "take",
        "p",
        "mix",
        r#"{"layers":{"low":"b"}}"#,
        "--if-match",
        &"0".repeat(64),
    ]);
    assert!(err.contains("stale revision"), "{err}");
}

/// For each kind of lock: a take that changes what the lock protects is
/// refused by restore and mix, naming the lock; one that changes only what it
/// allows is accepted.
#[test]
fn locks_guard_restore_and_mix_like_an_edit() {
    let cases = [
        (
            json!({"id":"keep","kind":"layer","layer":"low"}),
            json!({"op":"set","layer":"low","param":"tone","value":0.7}),
            gain("line", 0.3),
            "lock keep protects layer low",
        ),
        (
            json!({"id":"keep","kind":"notes","layer":"line","start":0,"end":4}),
            json!({"op":"modify","layer":"line","index":0,"note":{"beat":0.5,"len":0.5,"key":71,"vel":80}}),
            gain("line", 0.3),
            "lock keep protects layer line",
        ),
        (
            json!({"id":"keep","kind":"harmony","layer":"line"}),
            json!({"op":"modify","layer":"line","index":1,"note":{"beat":1.5,"len":0.5,"key":65,"vel":72}}),
            json!({"op":"modify","layer":"line","index":1,"note":{"beat":1.5,"len":0.5,"key":64,"vel":99}}),
            "lock keep protects layer line",
        ),
        (
            json!({"id":"keep","kind":"time","start":0,"end":2}),
            gain("bed", 0.3),
            json!({"op":"modify","layer":"line","index":3,"note":{"beat":4.5,"len":0.5,"key":64,"vel":70}}),
            "lock keep protects layer bed",
        ),
    ];
    for (lock, forbidden, allowed, why) in cases {
        let mut p = fixture();
        p["memory"] = json!({"locks":[lock.clone()]});
        let t = T::new(&p);
        // A take that keeps the lock but changes what it protects.
        let batch = json!([{"op":"unlock","id":"keep"}, forbidden, {"op":"lock","lock":lock}]);
        t.ok(&["edit", "p", &batch.to_string()]);
        t.ok(&["take", "p", "save", "forbidden"]);
        t.ok(&["undo", "p"]);
        let err = t.refuse(&["take", "p", "restore", "forbidden"]);
        assert!(
            err.contains(why) && err.contains("nothing was written"),
            "{lock}: {err}"
        );
        let layer = why.rsplit(' ').next().unwrap();
        let req = json!({"layers":{layer:"forbidden"}}).to_string();
        let err = t.refuse(&["take", "p", "mix", &req]);
        assert!(
            err.starts_with("mix refused") && err.contains(why),
            "{lock}: {err}"
        );
        // A take without the lock: restoring it would drop the lock.
        t.edit(json!({"op":"unlock","id":"keep"}));
        t.ok(&["take", "p", "save", "unlocked"]);
        t.ok(&["undo", "p"]);
        let err = t.refuse(&["take", "p", "restore", "unlocked"]);
        assert!(err.contains("explicit unlock required: keep"), "{err}");
        // What the lock allows goes through.
        t.edit(allowed.clone());
        t.ok(&["take", "p", "save", "allowed"]);
        let target = t.project();
        t.ok(&["undo", "p"]);
        let layer = allowed["layer"].as_str().unwrap();
        let req = json!({"layers":{layer:"allowed"}}).to_string();
        assert_eq!(t.ok(&["take", "p", "mix", &req])["changed"], true, "{lock}");
        assert_eq!(t.project(), target);
        t.ok(&["undo", "p"]);
        assert_eq!(t.ok(&["take", "p", "restore", "allowed"])["changed"], true);
        assert_eq!(t.project(), target);
    }
}

#[test]
fn undo_and_redo_walk_any_path_through_the_history() {
    let t = T::new(&fixture());
    let mut states = vec![t.project()];
    for i in 1..=5 {
        t.edit(gain("line", 0.2 + 0.01 * i as f64));
        states.push(t.project());
    }
    let mut at = 5;
    // u = undo, r = redo; '!' marks the expected refusal at either end.
    for step in "uururuuuu!rrrrr!uurruuuuu!rrrrr!".chars() {
        match step {
            'u' => {
                t.ok(&["undo", "p"]);
                at -= 1;
            }
            'r' => {
                t.ok(&["redo", "p"]);
                at += 1;
            }
            _ => {
                let cmd = if at == 0 { "undo" } else { "redo" };
                let err = t.refuse(&[cmd, "p"]);
                assert_eq!(err, format!("nothing to {cmd}"));
            }
        }
        assert_eq!(t.project(), states[at], "after {step} at {at}");
    }
    // A new edit clears the redo history.
    t.ok(&["undo", "p"]);
    t.ok(&["undo", "p"]);
    assert!(t.path(".p.phyzome-redo").exists());
    t.edit(gain("bed", 0.3));
    assert!(!t.path(".p.phyzome-redo").exists());
    assert_eq!(t.refuse(&["redo", "p"]), "nothing to redo");
    t.ok(&["undo", "p"]);
    assert_eq!(t.project(), states[3]);
    let err = t.refuse(&["redo", "p", "--if-match", &"0".repeat(64)]);
    assert!(err.contains("stale revision"), "{err}");
    t.ok(&["redo", "p", "--if-match", &t.revision()]);
    // Both histories stay within 16 snapshots.
    for i in 0..20 {
        t.edit(gain("low", 0.1 + 0.01 * i as f64));
    }
    for _ in 0..16 {
        t.ok(&["undo", "p"]);
    }
    assert_eq!(t.refuse(&["undo", "p"]), "nothing to undo");
    let redo: Value =
        serde_json::from_slice(&fs::read(t.path(".p.phyzome-redo")).unwrap()).unwrap();
    assert_eq!(redo["phyzome_redo_v1"].as_array().unwrap().len(), 16);
    for _ in 0..16 {
        t.ok(&["redo", "p"]);
    }
    let undo: Value =
        serde_json::from_slice(&fs::read(t.path(".p.phyzome-undo")).unwrap()).unwrap();
    assert_eq!(undo["phyzome_undo_v1"].as_array().unwrap().len(), 16);
    assert!(!t.path(".p.phyzome-redo").exists());
}

#[test]
fn a_stale_or_damaged_redo_file_is_refused_and_kept() {
    let t = T::new(&fixture());
    t.edit(gain("line", 0.3));
    t.edit(gain("line", 0.31));
    t.ok(&["undo", "p"]);
    // Another program changes the project: the redo history no longer applies.
    let mut p: Value = serde_json::from_slice(&t.project()).unwrap();
    p["layers"][0]["gain"] = json!(0.25);
    fs::write(t.path("p"), serde_json::to_vec_pretty(&p).unwrap()).unwrap();
    let err = t.refuse(&["redo", "p"]);
    assert!(
        err.contains("redo history is stale") && err.contains("Nothing was applied"),
        "{err}"
    );
    // An older phyzome edits with a consistent journal but leaves the redo
    // file alone (simulated by putting it back after an edit).
    let v = T::new(&fixture());
    v.edit(gain("line", 0.3));
    v.ok(&["undo", "p"]);
    let redo = fs::read(v.path(".p.phyzome-redo")).unwrap();
    v.edit(gain("bed", 0.3));
    fs::write(v.path(".p.phyzome-redo"), &redo).unwrap();
    let err = v.refuse(&["redo", "p"]);
    assert!(err.contains("redo history is stale"), "{err}");
    v.ok(&["undo", "p"]);
    v.ok(&["redo", "p"]);
    // Damaged: refused, kept.
    let u = T::new(&fixture());
    u.edit(gain("line", 0.3));
    u.ok(&["undo", "p"]);
    for junk in [&b"{"[..], b"{\"phyzome_redo_v1\":[],\"head\":\"x\"}", b"[]"] {
        fs::write(u.path(".p.phyzome-redo"), junk).unwrap();
        let err = u.refuse(&["redo", "p"]);
        assert!(
            err.contains("redo file") && err.contains("damaged"),
            "{err}"
        );
    }
    // The next undo or edit replaces it.
    u.edit(gain("bed", 0.3));
    assert!(!u.path(".p.phyzome-redo").exists());
}

/// Every on-disk state a kill can leave between the writes of `undo`, `redo`,
/// `edit`, `take restore` and `take mix` (see `store::change`). Killed after
/// the first write, repeating the command completes it exactly. Killed after
/// the second, the command is complete: the next undo gives exactly what it
/// gives after an uninterrupted run, and redo never re-applies a snapshot.
#[test]
fn every_interrupted_state_recovers() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    for i in 1..=3 {
        t.edit(gain("line", 0.2 + 0.01 * i as f64));
    }
    t.ok(&["take", "p", "save", "b"]);
    t.ok(&["undo", "p"]);
    t.ok(&["undo", "p"]);
    let start = t.history();
    type Cmd<'a> = (&'a str, Vec<&'a str>, [usize; 3]);
    // Write order, as indexes of [project, journal, redo].
    let commands: [Cmd; 5] = [
        ("undo", vec!["undo", "p"], [2, 0, 1]),
        ("redo", vec!["redo", "p"], [1, 0, 2]),
        (
            "edit",
            vec![
                "edit",
                "p",
                r#"{"op":"set","layer":"bed","param":"gain","value":0.3}"#,
            ],
            [1, 0, 2],
        ),
        ("restore", vec!["take", "p", "restore", "b"], [1, 0, 2]),
        (
            "mix",
            vec!["take", "p", "mix", r#"{"layers":{"line":"b"}}"#],
            [1, 0, 2],
        ),
    ];
    for (name, args, order) in commands {
        t.put(&start);
        let before = t.history();
        t.ok(&args);
        let after = t.history();
        assert_ne!(before, after, "{name}");
        for written in 1..3 {
            let mut mid = before.clone();
            for &file in &order[..written] {
                mid[file] = after[file].clone();
            }
            if written == 1 {
                t.put(&mid);
                t.ok(&args);
                assert_eq!(t.history(), after, "{name} killed after one write");
                continue;
            }
            // Complete: the next redo or undo does what it does after an
            // uninterrupted run, or refuses and changes nothing.
            for follow in ["redo", "undo"] {
                t.put(&after);
                let want = t.run(&[follow, "p"]).is_ok();
                let want_history = t.history();
                t.put(&mid);
                let got = t.run(&[follow, "p"]).is_ok();
                assert_eq!(got, want, "{name} killed after two writes, then {follow}");
                let expected = if got { &want_history } else { &mid };
                assert_eq!(&t.history(), expected, "{name} then {follow}");
            }
        }
    }
}

#[test]
fn sidecar_names_are_reserved_and_takes_cannot_be_written() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    for out in [".q.phyzome-takes", ".q.phyzome-redo", ".q.phyzome-undo"] {
        let err = t.refuse(&["new", out, PIECE]);
        assert!(err.contains("reserved"), "{out}: {err}");
    }
    let err = t.refuse(&["new", ".p.phyzome-takes/new.json", PIECE]);
    assert!(err.contains("inside a takes directory"), "{err}");
    // At any depth.
    fs::create_dir_all(t.path(".p.phyzome-takes/sub/deeper")).unwrap();
    for out in [
        ".p.phyzome-takes/sub/new.json",
        ".p.phyzome-takes/sub/deeper/new.json",
    ] {
        let err = t.refuse(&["new", out, PIECE]);
        assert!(err.contains("inside a takes directory"), "{out}: {err}");
    }
    let err = t.refuse(&[
        "edit",
        ".p.phyzome-takes/a.json",
        &gain("line", 0.3).to_string(),
    ]);
    assert!(err.contains("inside a takes directory"), "{err}");
    // A new file never inherits another file's history.
    fs::create_dir(t.path(".n.phyzome-takes")).unwrap();
    fs::write(t.path(".m.phyzome-redo"), b"{}").unwrap();
    for (name, what) in [("n", "the takes folder"), ("m", "the redo file")] {
        let err = t.refuse(&["new", name, PIECE]);
        assert!(
            err.contains("redo file or takes directory already exists")
                && err.contains(what)
                && err.contains("choose a fresh filename"),
            "{err}"
        );
    }
    // Reading a take is fine, for example to audition or inspect it.
    t.ok(&["inspect", ".p.phyzome-takes/a.json"]);
}

/// The 24-bit words of a WAV this binary wrote.
fn words(path: &Path) -> Vec<i32> {
    let bytes = fs::read(path).unwrap();
    assert_eq!(&bytes[36..40], b"data");
    bytes[44..]
        .chunks(3)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8 >> 8)
        .collect()
}

#[test]
fn ab_audition_writes_a_then_b_at_matched_loudness() {
    let t = T::new(&fixture());
    t.ok(&["take", "p", "save", "a"]);
    t.edit(gain("low", 0.4));
    t.edit(json!({"op":"set","layer":"line","param":"tone","value":0.6}));
    t.ok(&["take", "p", "save", "b"]);
    let range = json!({"start":0,"end":8,"mute":["bed"]});
    let plain = |take: &str, out: &str| {
        let file = format!(".p.phyzome-takes/{take}.json");
        t.ok(&["audition", &file, out, &range.to_string()]);
        words(&t.path(out))
    };
    let (wa, wb) = (plain("a", "a.wav"), plain("b", "b.wav"));
    // Unmatched: two print-exact halves around the gap.
    let mut req = range.clone();
    req["compare"] = json!(["a", "@current"]);
    req["match"] = json!(false);
    req["gap_seconds"] = json!(0.25);
    let r = t.ok(&["audition", "p", "raw.wav", &req.to_string()]);
    assert_eq!(r["print_exact"], true);
    assert_eq!(r["gap_frames"], 12_000);
    let b_start = r["b_start_frame"].as_u64().unwrap() as usize;
    assert_eq!(b_start, wa.len() / 2 + 12_000);
    let raw = words(&t.path("raw.wav"));
    assert_eq!(raw[..wa.len()], wa);
    assert!(raw[wa.len()..2 * b_start].iter().all(|w| *w == 0));
    assert_eq!(raw[2 * b_start..], wb);
    assert_eq!(r["versions"][1]["version"], "@current");
    assert_eq!(r["versions"][1]["wav_start_frame"], b_start);
    // `@current` is take b, whose layers the plain audition of b.json just
    // cached: nothing is synthesized for it.
    assert_eq!(r["versions"][1]["synthesized"], json!([]));
    // Matched: the louder half is turned down to within 0.1 LU.
    req["compare"] = json!(["a", "b"]);
    req.as_object_mut().unwrap().remove("match");
    req.as_object_mut().unwrap().remove("gap_seconds");
    let m = t.ok(&["audition", "p", "matched.wav", &req.to_string()]);
    assert_eq!(m["match"], true);
    assert_eq!(m["gap_frames"], 24_000);
    assert!(m["difference_lu"].as_f64().unwrap() <= 0.1, "{m}");
    assert!(m["difference_lu_before"].as_f64().unwrap() > 1., "{m}");
    let loud = m["versions"]
        .as_array()
        .unwrap()
        .iter()
        .position(|v| v["gain_db"].as_f64().unwrap() < 0.)
        .unwrap();
    assert_eq!(m["versions"][1 - loud]["print_exact"], true);
    assert_eq!(m["print_exact"], false);
    assert!(m["note"].as_str().unwrap().contains("not print-exact"));
    let matched = words(&t.path("matched.wav"));
    let b_start = m["b_start_frame"].as_u64().unwrap() as usize;
    let (half_a, half_b) = (&matched[..wa.len()], &matched[2 * b_start..]);
    req["aligned"] = json!(true);
    let pair = t.ok(&["audition", "p", "pair", &req.to_string()]);
    assert_eq!(pair["difference_lu"], m["difference_lu"]);
    assert!(pair.get("gap_frames").is_none());
    assert!(words(&t.path("pair/A.wav")) == half_a);
    assert!(words(&t.path("pair/B.wav")) == half_b);
    let (quiet, gained, source) = if loud == 0 {
        (half_b, half_a, &wa)
    } else {
        (half_a, half_b, &wb)
    };
    assert_eq!(quiet, if loud == 0 { &wb[..] } else { &wa[..] });
    let g = 10f64.powf(m["versions"][loud]["gain_db"].as_f64().unwrap() / 20.);
    for (x, y) in source.iter().zip(gained) {
        assert!((f64::from(*x) * g - f64::from(*y)).abs() <= 0.5 + 1e-6);
    }
    // Refusals write nothing.
    for (req, why) in [
        (json!({"compare":["a"]}), "two versions"),
        (json!({"compare":["a","a"]}), "two different versions"),
        (json!({"compare":["a","zz"]}), "unknown take zz"),
        (
            json!({"compare":["a","b"],"gap_seconds":6}),
            "gap_seconds must be 0 to 5",
        ),
        (json!({"compare":["a","b"],"gap_seconds":-1}), "gap_seconds"),
        (
            json!({"compare":["a","b"],"end":9}),
            "a: expected 0 <= start < end <= 8",
        ),
        (
            json!({"compare":["a","b"],"start":0,"end":0.5}),
            "no measurable loudness",
        ),
        (
            json!({"compare":["a","b"],"solo":["nope"]}),
            "unknown layer",
        ),
        (json!({"match":false}), "only to an A/B audition"),
        (json!({"gap_seconds":1}), "only to an A/B audition"),
        (json!({"compare":null}), "invalid audition request"),
    ] {
        let err = t.refuse(&["audition", "p", "x.wav", &req.to_string()]);
        assert!(err.contains(why), "{req}: {err}");
    }
    // Too short to measure is fine without matching.
    let short = json!({"compare":["a","b"],"start":0,"end":0.5,"match":false});
    t.ok(&["audition", "p", "short.wav", &short.to_string()]);
}

/// A version of the fixture titled `title`, padded with newlines after the
/// object (valid JSON whitespace) so that, as a JSON string inside a journal
/// or redo file, it takes `escaped` bytes, or as close below as the 4 MiB
/// project limit allows.
fn padded(title: &str, escaped: usize) -> Vec<u8> {
    let mut p = fixture();
    p["title"] = json!(title);
    let mut bytes = p.to_string().into_bytes();
    let base = escaped_len(&bytes);
    let pad = (escaped.saturating_sub(base) / 2).min(PROJECT_LIMIT - bytes.len());
    bytes.resize(bytes.len() + pad, b'\n');
    bytes
}

const PROJECT_LIMIT: usize = 4 << 20;
const LOG_LIMIT: usize = 16 << 20;

fn escaped_len(bytes: &[u8]) -> usize {
    serde_json::to_string(std::str::from_utf8(bytes).unwrap())
        .unwrap()
        .len()
}

/// Make each state a take, then reach them in order by `restore`, so the
/// journal holds their exact bytes; undo everything and redo everything.
fn round_trip(states: &[Vec<u8>]) -> (usize, usize) {
    let t = T::new(&fixture());
    for (i, state) in states.iter().enumerate() {
        fs::write(t.path("p"), state).unwrap();
        t.ok(&["take", "p", "save", &format!("s{i}")]);
    }
    fs::write(t.path("p"), &states[0]).unwrap();
    for i in 1..states.len() {
        t.ok(&["take", "p", "restore", &format!("s{i}")]);
    }
    let last = t.project();
    assert_eq!(&last, states.last().unwrap());
    let journal = fs::metadata(t.path(".p.phyzome-undo")).unwrap().len() as usize;
    assert!(journal <= LOG_LIMIT);
    let mut undone = 0;
    while t.run(&["undo", "p"]).is_ok() {
        undone += 1;
    }
    let redo = fs::metadata(t.path(".p.phyzome-redo")).unwrap().len() as usize;
    for _ in 0..undone {
        t.ok(&["redo", "p"]);
    }
    assert_eq!(t.project(), last, "redo-all must return to the exact start");
    assert_eq!(t.refuse(&["redo", "p"]), "nothing to redo");
    (undone, redo)
}

#[test]
fn undo_all_then_redo_all_returns_exactly_at_the_size_bounds() {
    let small = fixture().to_string().into_bytes();
    let e0 = escaped_len(&small);
    // The worst case: a small oldest state, the journal filled to 16 MiB by
    // two large ones, and a project of 4 MiB that escapes to almost 8 MiB.
    let each = (LOG_LIMIT - 96 - e0 - 2) / 2;
    let states = vec![
        small.clone(),
        padded("one", each),
        padded("two", each),
        padded("three", usize::MAX),
    ];
    assert_eq!(states[3].len(), PROJECT_LIMIT);
    let (undone, redo) = round_trip(&states);
    assert_eq!(undone, 3);
    assert!(redo > LOG_LIMIT + PROJECT_LIMIT, "{redo}");
    // Sixteen entries: a small one, fifteen of about 1 MiB, then 4 MiB.
    let each = (LOG_LIMIT - 96 - e0 - 15) / 15;
    let mut states = vec![small.clone()];
    states.extend((1..16).map(|i| padded(&format!("s{i}"), each)));
    states.push(padded("last", usize::MAX));
    let (undone, redo) = round_trip(&states);
    assert_eq!(undone, 16);
    assert!(redo > LOG_LIMIT + PROJECT_LIMIT, "{redo}");
    // Every state at the maximum: the journal holds two of them.
    let states: Vec<_> = (0..4)
        .map(|i| padded(&format!("m{i}"), usize::MAX))
        .collect();
    assert_eq!(round_trip(&states).0, 2);
}

#[test]
fn undo_refuses_rather_than_drop_a_revived_redo_state() {
    // 16 redo states, then (as an older phyzome could) the project leaves
    // and comes back to the revision they were recorded for, with two more
    // journal entries: one more undo would need 17.
    let t = T::new(&fixture());
    for i in 1..=17 {
        t.edit(gain("line", 0.2 + 0.01 * i as f64));
    }
    for _ in 0..16 {
        t.ok(&["undo", "p"]);
    }
    let redo = fs::read(t.path(".p.phyzome-redo")).unwrap();
    t.edit(gain("bed", 0.31));
    t.edit(gain("bed", 0.2));
    fs::write(t.path(".p.phyzome-redo"), &redo).unwrap();
    let err = t.refuse(&["undo", "p"]);
    assert!(
        err.contains("would hold 17 states") && err.contains("Nothing was changed"),
        "{err}"
    );
    // A hand-made redo file too large to take the current state. Three
    // states of the maximum size fit (that is the bound); four do not.
    let big = |title: &str| padded(title, usize::MAX);
    let u = T::new(&fixture());
    fs::write(u.path("p"), big("now")).unwrap();
    let rev = u.revision();
    let journal = json!({"phyzome_undo_v1":[fixture().to_string()],"head":rev});
    fs::write(u.path(".p.phyzome-undo"), journal.to_string()).unwrap();
    let later = [big("a"), big("b"), big("c")].map(|b| String::from_utf8(b).unwrap());
    let redo = json!({"phyzome_redo_v1":later,"head":rev});
    fs::write(u.path(".p.phyzome-redo"), redo.to_string()).unwrap();
    let err = u.refuse(&["undo", "p"]);
    assert!(
        err.contains("would hold 4 states") && err.contains("bytes"),
        "{err}"
    );
}

#[test]
fn long_file_names_work_as_in_v03() {
    let t = T::new(&fixture());
    for len in [240, 241] {
        let name = "n".repeat(len);
        t.ok(&["new", &name, PIECE]);
        t.ok(&["midi", &name, &format!("{}.mid", "m".repeat(len - 4))]);
        t.ok(&[
            "import",
            &format!("{}.mid", "m".repeat(len - 4)),
            &"i".repeat(len),
        ]);
        let file = t.path(&name);
        let file = file.to_str().unwrap();
        t.edit_file(file, gain("bass", 0.5));
        t.edit_file(file, gain("bass", 0.4));
        t.ok(&["undo", file]);
        assert!(t.path(&format!(".{name}.phyzome-redo")).exists());
        t.ok(&["redo", file]);
        t.ok(&["undo", file]);
        if len == 240 {
            t.ok(&["take", file, "save", "a"]);
        } else {
            // `.NAME.phyzome-takes` would be 256 bytes: refused, nothing changed.
            let err = t.refuse(&["take", file, "save", "a"]);
            assert!(err.contains("too long for a takes directory"), "{err}");
            let list = t.ok(&["take", file, "list"]);
            assert_eq!(list["takes"], json!([]));
            let err = t.refuse(&["take", file, "restore", "a"]);
            assert!(err.contains("unknown take a"), "{err}");
        }
    }
    // 255 bytes: the undo journal's own name is too long, as in v0.3.
    let err = t.refuse(&["new", &"n".repeat(255), PIECE]);
    assert!(err.contains("too long"), "{err}");
}

#[test]
fn a_second_interruption_after_an_undo_never_leaves_a_mismatched_journal() {
    // First interruption: an edit killed after its journal write, or an undo
    // killed after its project write. Then an undo is killed at each write.
    for first in ["edit", "undo"] {
        let t = T::new(&fixture());
        for i in 1..=3 {
            t.edit(gain("line", 0.2 + 0.01 * i as f64));
        }
        t.ok(&["undo", "p"]);
        let before = t.history();
        if first == "edit" {
            t.edit(gain("bed", 0.3));
        } else {
            t.ok(&["undo", "p"]);
        }
        let after = t.history();
        // Edit: journal written. Undo: redo file and project written.
        let crashed = if first == "edit" {
            [before[0].clone(), after[1].clone(), before[2].clone()]
        } else {
            [after[0].clone(), before[1].clone(), after[2].clone()]
        };
        // The journal as reconciled: the edit never happened, or the undo did.
        let reconciled = if first == "edit" {
            &before[1]
        } else {
            &after[1]
        };
        // The undo stores the reconciled journal first. A directory in place
        // of the redo file stops it right after that write.
        t.put(&crashed);
        let _ = fs::remove_file(t.path(".p.phyzome-redo"));
        fs::create_dir(t.path(".p.phyzome-redo")).unwrap();
        assert!(t.run(&["undo", "p"]).is_err());
        assert_eq!(t.project(), crashed[0].clone().unwrap());
        assert_eq!(&fs::read(t.path(".p.phyzome-undo")).ok(), reconciled);
        fs::remove_dir(t.path(".p.phyzome-redo")).unwrap();
        // The complete undo from the crashed state.
        t.put(&crashed);
        t.ok(&["undo", "p"]);
        let done = t.history();
        // Killed after the journal, after the redo file, after the project.
        let mids = [
            [crashed[0].clone(), reconciled.clone(), crashed[2].clone()],
            [crashed[0].clone(), reconciled.clone(), done[2].clone()],
            [done[0].clone(), reconciled.clone(), done[2].clone()],
        ];
        for (k, mid) in mids.iter().enumerate() {
            if k < 2 {
                t.put(mid);
                t.ok(&["undo", "p"]);
                assert_eq!(t.history(), done, "{first}, then undo killed at {k}");
                continue;
            }
            for follow in ["undo", "redo", "edit"] {
                let args: Vec<String> = if follow == "edit" {
                    vec!["edit".into(), "p".into(), gain("low", 0.33).to_string()]
                } else {
                    vec![follow.into(), "p".into()]
                };
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                t.put(&done);
                let want = t.run(&args).map(|_| t.history());
                t.put(mid);
                let got = t.run(&args).map(|_| t.history());
                assert_eq!(got.is_ok(), want.is_ok(), "{first}, then {follow}");
                if let (Ok(got), Ok(want)) = (got, want) {
                    assert_eq!(got[..2], want[..2], "{first}, then {follow}");
                }
            }
        }
    }
}

#[test]
fn restore_and_mix_report_added_and_removed_layers() {
    let mut wide = fixture();
    let mut extra = wide["layers"][2].clone();
    extra["id"] = json!("extra");
    wide["layers"].as_array_mut().unwrap().push(extra);
    let t = T::new(&wide);
    t.ok(&["take", "p", "save", "wide"]);
    fs::write(t.path("p"), fixture().to_string()).unwrap();
    t.ok(&["take", "p", "save", "narrow"]);
    t.edit(gain("line", 0.3));
    let r = t.ok(&["take", "p", "restore", "wide"]);
    assert_eq!(r["layers_changed"], json!(["line"]));
    assert_eq!(r["layers_added"], json!(["extra"]));
    assert_eq!(r["layers_removed"], json!([]));
    let r = t.ok(&["take", "p", "restore", "narrow"]);
    assert_eq!(r["layers_removed"], json!(["extra"]));
    let r = t.ok(&[
        "take",
        "p",
        "mix",
        r#"{"base":"wide","layers":{"low":"narrow"}}"#,
    ]);
    assert_eq!(
        (
            &r["layers_added"],
            &r["layers_removed"],
            &r["layers_changed"]
        ),
        (&json!(["extra"]), &json!([]), &json!([]))
    );
}

#[test]
fn a_broken_state_in_the_redo_file_names_the_file() {
    let t = T::new(&fixture());
    t.edit(gain("line", 0.3));
    t.ok(&["undo", "p"]);
    let rev = t.revision();
    let redo = json!({"phyzome_redo_v1":["{\"version\":1}"],"head":rev});
    fs::write(t.path(".p.phyzome-redo"), redo.to_string()).unwrap();
    let err = t.refuse(&["redo", "p"]);
    assert!(
        err.contains(".p.phyzome-redo holds a state that is not a valid project")
            && err.contains("the undo journal is unaffected"),
        "{err}"
    );
}
