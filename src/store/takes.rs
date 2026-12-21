//! Takes: named, immutable copies of a project's exact bytes, one file each in
//! `.NAME.phyzome-takes/` beside the project. Saving never touches the project
//! or its undo journal; restoring or mixing is an ordinary guarded edit (see
//! `store::change`), so the project file and its journal stay the only state.
use super::{
    Output, PROJECT_LIMIT, TAKES, digest, exists, parse, persist_fresh, read, sidecar, too_long,
};
use crate::model::{Layer, MAX_LAYERS, Object, Project, valid_id};
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// The current project in a request that names versions. Not a valid take name.
pub(crate) const CURRENT: &str = "@current";
const MAX_TAKES: usize = 64;
const MAX_TOTAL: u64 = 64 << 20;
const MAX_REQUEST: usize = 64 << 10;
/// Prefix of a take being written. One left behind was never published.
const PARTIAL: &str = ".partial-";
const ACTIVE: &str = ".active-v1";
pub(crate) const SUMMARY_VERSION: u32 = 1;

// Preferences, not musical state. Keying by byte revision lets old undo and
// redo journals keep working without rewriting any snapshots.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Selection {
    phyzome_active_v1: BTreeMap<String, String>,
}

impl Selection {
    fn checked_destination(dir: &Path) -> Result<PathBuf, String> {
        let path = dir.join(ACTIVE);
        if !exists(&path)? {
            super::check_companion(&path)?;
        }
        Ok(path)
    }

    fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join(ACTIVE);
        if !exists(&path)? {
            return Ok(Self::default());
        }
        let data: Self = serde_json::from_slice(&read(&path, 8192)?)
            .map_err(|e| format!("invalid {ACTIVE}: {e}"))?;
        if data.phyzome_active_v1.len() > MAX_TAKES
            || data
                .phyzome_active_v1
                .iter()
                .any(|(hash, name)| blake3::Hash::from_hex(hash).is_err() || !valid_id(name))
        {
            return Err(format!("invalid {ACTIVE}"));
        }
        Ok(data)
    }

    pub(super) fn prepare(
        dir: &Path,
        revision: &str,
        name: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut data = Self::read(dir)?;
        let map = &mut data.phyzome_active_v1;
        if map.get(revision).is_some_and(|n| n == name) {
            return Ok(None);
        }
        // Forget deleted/reused names, never a different live selection.
        map.retain(|_, n| n != name);
        if map.len() >= MAX_TAKES && !map.contains_key(revision) {
            let mut stale = map.clone();
            for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
                let file = entry.map_err(|e| e.to_string())?.file_name();
                if let Some(name) = take_name(&file) {
                    stale.retain(|_, old| old != name);
                }
            }
            map.retain(|hash, _| !stale.contains_key(hash));
        }
        map.insert(revision.to_owned(), name.to_owned());
        if map.len() > MAX_TAKES {
            return Err(format!("too many entries in {ACTIVE}"));
        }
        // Refuse a known companion collision before saving/restoring a take.
        Self::checked_destination(dir)?;
        serde_json::to_vec(&data)
            .map(Some)
            .map_err(|e| e.to_string())
    }

    pub(super) fn store(dir: &Path, data: Option<Vec<u8>>) -> Result<(), String> {
        if let Some(data) = data {
            Self::checked_destination(dir)
                .and_then(|path| publish(dir, &path, &data, true))
                .map_err(|e| {
                    format!("take committed, but selection write failed: {e}; check take list")
                })?;
        }
        Ok(())
    }
}

fn check_name(name: &str) -> Result<(), String> {
    if !valid_id(name) {
        return Err(format!(
            "invalid take name {name:?}: use [a-z][a-z0-9_]{{0,31}}, for example a or bass_up"
        ));
    }
    Ok(())
}

/// The takes directory of `file`, through its real parent (as `Output` does).
pub(super) fn dir_of(file: &Path) -> Result<PathBuf, String> {
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|e| format!("project parent: {e}"))?;
    if file.file_name().is_none() {
        return Err("expected a project file name".into());
    }
    Ok(sidecar(&parent, file, TAKES))
}

/// Whether the directory exists; it must be a real directory, not a link. A
/// name too long to exist (the project's own name is near the limit) cannot.
fn present(dir: &Path) -> Result<bool, String> {
    match dir.symlink_metadata() {
        Ok(m) if m.is_dir() => Ok(true),
        Err(e) if too_long(&e) => Ok(false),
        Ok(_) => Err(format!(
            "{} is not a directory; takes need it",
            dir.display()
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", dir.display())),
    }
}

/// A take's exact bytes and its project, or why it can't be used.
pub(super) fn load(dir: &Path, name: &str) -> Result<(Vec<u8>, Project), String> {
    if name == CURRENT {
        return Err(format!("{CURRENT} is the project itself, not a take"));
    }
    check_name(name)?;
    // A path lookup alone may resolve b.json to a damaged B.json.
    if present(dir)? {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if take_name(&entry.file_name()) == Some(name) {
                return load_entry(&entry.path(), name);
            }
        }
    }
    Err(format!(
        "unknown take {name}; `take FILE list` shows the saved takes"
    ))
}

/// Both callers have admitted the exact spelling from a directory entry.
fn load_entry(path: &Path, name: &str) -> Result<(Vec<u8>, Project), String> {
    let bytes = read(path, PROJECT_LIMIT).map_err(|e| format!("take {name} is damaged: {e}"))?;
    let project = parse(&bytes).map_err(|e| format!("take {name} is damaged: {e}"))?;
    Ok((bytes, project))
}

fn entry_names(dir: &Path) -> Result<Vec<OsString>, String> {
    let mut names = fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .map(|e| e.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    names.sort_unstable();
    Ok(names)
}

/// All directory entries and bytes except selection and its or a take's
/// confirmed filesystem metadata. Unexpected entries still use both budgets.
fn usage(dir: &Path) -> Result<(usize, u64), String> {
    let mut count = 0;
    let mut bytes = 0;
    let names = entry_names(dir)?;
    for file in &names {
        if file == ACTIVE {
            continue;
        }
        #[cfg(target_os = "macos")]
        if appledouble_companion(dir, file, &names) {
            continue;
        }
        let meta = fs::symlink_metadata(dir.join(file)).map_err(|e| e.to_string())?;
        count += 1;
        bytes += meta.len();
    }
    Ok((count, bytes))
}

/// `take FILE save NAME`: the project's current bytes, validated, as a new take.
pub(crate) fn save(path: &Path, name: &str, expected: Option<&str>) -> Result<Value, String> {
    if name == CURRENT {
        return Err(format!(
            "{CURRENT} names the project itself; choose a take name"
        ));
    }
    check_name(name)?;
    // The project's lock: no edit or other take command runs meanwhile.
    let out = Output::lock_file(path)?;
    let bytes = read(&out.path, PROJECT_LIMIT)?;
    let revision = digest(&bytes);
    if expected.is_some_and(|hash| hash != revision) {
        return Err("stale revision: inspect the project before retrying".into());
    }
    parse(&bytes)?;
    let dir = out.sidecar(TAKES);
    let target = dir.join(format!("{name}.json"));
    if present(&dir)? {
        if exists(&target)? {
            return Err(format!(
                "take {name} already exists; takes are immutable, so choose a new name"
            ));
        }
        let (count, total) = usage(&dir)?;
        if count >= MAX_TAKES {
            return Err(format!(
                "at most {MAX_TAKES} takes (the directory holds {count} entries); remove one by hand to save another"
            ));
        }
        if total + bytes.len() as u64 > MAX_TOTAL {
            return Err(format!(
                "takes are limited to {MAX_TOTAL} bytes in all; this one would make {}",
                total + bytes.len() as u64
            ));
        }
    } else {
        super::check_companion(&dir)?;
        fs::create_dir(&dir).map_err(|e| {
            if too_long(&e) {
                format!(
                    "the project's file name is too long for a takes directory (.NAME{TAKES} would \
                     exceed the system's name limit); nothing was saved. Use a shorter file name to keep takes"
                )
            } else {
                format!("cannot create {}: {e}", dir.display())
            }
        })?;
        out.sync()?;
    }
    let selection = Selection::prepare(&dir, &revision, name)?;
    publish(&dir, &target, &bytes, false)?;
    Selection::store(&dir, selection)?;
    Ok(json!({
        "ok": true,
        "command": "take save",
        "take": name,
        "revision": revision,
        "bytes": bytes.len(),
    }))
}

/// Only selection metadata can replace an existing file.
fn publish(dir: &Path, target: &Path, bytes: &[u8], replace: bool) -> Result<(), String> {
    let mut tmp = tempfile::Builder::new()
        .prefix(PARTIAL)
        .tempfile_in(dir)
        .map_err(|e| e.to_string())?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    if replace {
        tmp.persist(target)
            .map_err(|e| format!("cannot save {}: {}", target.display(), e.error))?;
    } else {
        persist_fresh(tmp, target, bytes, 0o600)?;
    }
    File::from(
        rustix::fs::open(
            dir,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    )
    .sync_all()
    .map_err(|e| format!("saved, but directory sync failed: {e}"))
}

#[test]
fn fresh_save_take_uses_shared_fallback_without_clobbering() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a.json");
    super::fresh_tests::unsupported_next_publish();
    publish(dir.path(), &target, b"snapshot", false).unwrap();
    super::fresh_tests::unsupported_next_publish();
    assert!(publish(dir.path(), &target, b"different bytes", false).is_err());
    assert_eq!(fs::read(target).unwrap(), b"snapshot");
}

/// Ids of layers in both whose content differs, in `a`'s order.
pub(super) fn changed_layers(a: &Project, b: &Project) -> Vec<String> {
    a.layers
        .iter()
        .filter(|l| find(b, &l.id).is_some_and(|other| other != *l))
        .map(|l| l.id.clone())
        .collect()
}

/// Ids of `a`'s layers that `b` lacks, in `a`'s order.
fn only(a: &Project, b: &Project) -> Vec<String> {
    a.layers
        .iter()
        .filter(|l| find(b, &l.id).is_none())
        .map(|l| l.id.clone())
        .collect()
}

/// How the layers of `after` differ from `before`: changed in place, added
/// and removed. For the responses of restore and mix.
pub(super) fn layer_changes(before: &Project, after: &Project) -> Value {
    json!({
        "layers_changed": changed_layers(before, after),
        "layers_added": only(after, before),
        "layers_removed": only(before, after),
    })
}

fn find<'p>(project: &'p Project, id: &str) -> Option<&'p Layer> {
    project.layers.iter().find(|l| l.id == id)
}

/// Tempo, length and seed: what every layer's sound depends on.
fn timing_differs(a: &Project, b: &Project) -> Vec<&'static str> {
    let mut out = vec![];
    if a.bpm != b.bpm {
        out.push("bpm");
    }
    if a.tempo_map != b.tempo_map {
        out.push("tempo_map");
    }
    if a.beats != b.beats {
        out.push("beats");
    }
    if a.seed != b.seed {
        out.push("seed");
    }
    out
}

fn summary(name: &str, bytes: &[u8], take: &Project, current: (&[u8], &Project)) -> Value {
    let (current_bytes, project) = current;
    let mut fields = timing_differs(take, project);
    if take.title != project.title {
        fields.insert(0, "title");
    }
    if take.memory != project.memory {
        fields.push("memory");
    }
    if take.video != project.video {
        fields.push("video");
    }
    json!({
        "name": name,
        "revision": digest(bytes),
        "bytes": bytes.len(),
        "current": bytes == current_bytes,
        "title": take.title,
        "bpm": take.bpm,
        "beats": take.beats,
        "seed": take.seed,
        "layers": take.layers.iter().map(|l| &l.id).collect::<Vec<_>>(),
        "locks": take.memory.iter().flat_map(|m| &m.locks).map(|l| &l.id).collect::<Vec<_>>(),
        "differs": {
            "layers": changed_layers(take, project),
            "only_in_take": only(take, project),
            "only_in_project": only(project, take),
            "project": fields,
        },
        "mixable": timing_differs(take, project).is_empty(),
    })
}

// A successful path lookup is not proof of spelling on case-folding volumes.
fn take_name(file: &std::ffi::OsStr) -> Option<&str> {
    file.to_str()?.strip_suffix(".json").filter(|n| valid_id(n))
}

/// Confirm the macOS AppleDouble layout seen on FAT-family volumes. Neither a
/// `._` name nor the magic alone is enough, and a case-folded lookup cannot
/// prove the exact spelling of the companion's base.
#[cfg(target_os = "macos")]
fn appledouble_companion(dir: &Path, file: &OsString, names: &[OsString]) -> bool {
    use std::io::Read;

    let Some(base) = file.to_str().and_then(|s| s.strip_prefix("._")) else {
        return false;
    };
    let limit = if base == ACTIVE {
        8192
    } else if take_name(base.as_ref()).is_some() {
        PROJECT_LIMIT
    } else {
        return false;
    };
    if names
        .binary_search_by(|name| name.as_os_str().cmp(base.as_ref()))
        .is_err()
        || super::regular(&dir.join(base), limit).is_err()
    {
        return false;
    }

    let Ok(mut metadata) = super::regular(&dir.join(file), 1 << 20) else {
        return false;
    };
    let Ok(size) = metadata.metadata().map(|m| m.len()) else {
        return false;
    };
    // Header, then Finder info (9) and resource fork (2) descriptors.
    let mut header = [0u8; 50];
    if metadata.read_exact(&mut header).is_err()
        || &header[..26] != b"\x00\x05\x16\x07\x00\x02\x00\x00Mac OS X        \x00\x02"
    {
        return false;
    }
    let word = |at| u64::from(u32::from_be_bytes(header[at..at + 4].try_into().unwrap()));
    word(26) == 9
        && word(38) == 2
        && word(30) == header.len() as u64
        && word(34) >= 32
        && word(30) + word(34) == word(42)
        && word(42) + word(46) == size
}

#[derive(Default)]
struct Active {
    preferred: Option<String>,
    chosen: Option<String>,
}

impl Active {
    fn read(dir: &Path, revision: &str) -> Result<Self, String> {
        Ok(Self {
            preferred: Selection::read(dir)?.phyzome_active_v1.remove(revision),
            chosen: None,
        })
    }

    fn candidate(&self, name: &str) -> bool {
        self.preferred.as_deref() == Some(name)
            || self
                .chosen
                .as_deref()
                .is_none_or(|old| Some(old) != self.preferred.as_deref() && name < old)
    }

    fn consider(&mut self, name: &str, bytes: &[u8], current: &[u8]) {
        if bytes == current && self.candidate(name) {
            self.chosen = Some(name.to_owned());
        }
    }
}

fn selected(dir: &Path, bytes: &[u8], revision: &str) -> Result<Option<String>, String> {
    if !present(dir)? {
        return Ok(None);
    }
    let mut active = Active::read(dir, revision)?;
    // Exact equality with an already validated project needs no second parse.
    for file in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let file = file.map_err(|e| e.to_string())?.file_name();
        if let Some(name) = take_name(&file)
            && active.candidate(name)
            && let Ok(take) = read(&dir.join(&file), bytes.len())
        {
            active.consider(name, &take, bytes);
            if active.chosen.is_some() && active.chosen == active.preferred {
                break;
            }
        }
    }
    Ok(active.chosen)
}

pub(crate) fn project_summary(path: &Path) -> Result<Value, String> {
    let bytes = read(path, PROJECT_LIMIT)?;
    let project = parse(&bytes)?;
    let revision = digest(&bytes);
    let active = selected(&dir_of(path)?, &bytes, &revision)?;
    let (_, frames) = crate::audio::grid(&project);
    Ok(json!({
        "summary_version": SUMMARY_VERSION,
        "revision": revision, "active_take": active,
        "title": project.title, "bpm": project.bpm, "beats": project.beats,
        "layers": project.layers.iter().map(|l| &l.id).collect::<Vec<_>>(),
        "sample_rate": crate::timing::RATE as usize, "duration_frames": frames,
        "duration_seconds": frames as f64 / crate::timing::RATE,
    }))
}

/// `take FILE list`: every take, with what tells it apart from the project.
/// Anything else, except selection and confirmed filesystem metadata, is
/// reported under `damaged`.
pub(crate) fn list(path: &Path) -> Result<Value, String> {
    let current = read(path, PROJECT_LIMIT)?;
    let project = parse(&current)?;
    let dir = dir_of(path)?;
    let revision = digest(&current);
    let mut selection = Active::default();
    let mut takes = vec![];
    let mut damaged = vec![];
    if present(&dir)? {
        selection = Active::read(&dir, &revision)?;
        let entries = entry_names(&dir)?;
        for file in &entries {
            if file == ACTIVE {
                continue;
            }
            #[cfg(target_os = "macos")]
            if appledouble_companion(&dir, file, &entries) {
                continue;
            }
            let label = file.to_string_lossy().into_owned();
            let Some(name) = take_name(file) else {
                let why = if label.starts_with(PARTIAL) {
                    "an interrupted take save left this temporary file; it is not a take and can be deleted"
                } else {
                    "not a take: take files are NAME.json, NAME matching [a-z][a-z0-9_]{0,31}"
                };
                damaged.push(json!({"file": label, "error": why}));
                continue;
            };
            match load_entry(&dir.join(file), name) {
                Ok((bytes, take)) => {
                    selection.consider(name, &bytes, &current);
                    takes.push(summary(name, &bytes, &take, (&current, &project)));
                }
                Err(e) => damaged.push(json!({"file": label, "error": e})),
            }
        }
    }
    // Resolve against the rows actually read, even during a concurrent save.
    let active = selection.chosen;
    for row in &mut takes {
        row["active"] = (row["name"].as_str() == active.as_deref()).into();
    }
    Ok(json!({
        "ok": true,
        "command": "take list",
        "revision": revision,
        "active_take": active,
        "directory": dir.display().to_string(),
        "takes": takes,
        "damaged": damaged,
        "limits": {"takes": MAX_TAKES, "bytes_per_take": PROJECT_LIMIT, "bytes_total": MAX_TOTAL},
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mix {
    #[serde(default = "current")]
    base: String,
    #[serde(deserialize_with = "pairs")]
    layers: Vec<(String, String)>,
}

fn current() -> String {
    CURRENT.into()
}

/// A JSON object's entries in order, refusing a repeated key (a map type would
/// keep only the last one silently).
fn pairs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
    struct Pairs;
    impl<'de> serde::de::Visitor<'de> for Pairs {
        type Value = Vec<(String, String)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an object from layer id to version name")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out: Self::Value = vec![];
            while let Some((layer, from)) = map.next_entry::<String, String>()? {
                if out.iter().any(|(l, _)| *l == layer) {
                    return Err(serde::de::Error::custom(format!(
                        "layer {layer} is listed twice"
                    )));
                }
                out.push((layer, from));
            }
            Ok(out)
        }
    }
    d.deserialize_map(Pairs)
}

/// `take FILE mix JSON`: the base version with whole layers replaced by the
/// same layers of other versions. Memory, tempo, length and seed are the
/// base's. The caller checks locks against the current project and commits.
pub(super) fn mix(dir: &Path, project: &Project, input: &str) -> Result<(Project, Value), String> {
    if input.len() > MAX_REQUEST {
        return Err("mix request exceeds 64 KiB".into());
    }
    let Object(req) = serde_json::from_str::<Object<Mix>>(input).map_err(|e| {
        format!(
            "invalid mix request: {}",
            crate::schema::explain("take_mix", input, &e)
        )
    })?;
    if req.layers.is_empty() {
        return Err(
            "name at least one layer to take from a version; `take restore` returns to a take as it was"
                .into(),
        );
    }
    if req.layers.len() > MAX_LAYERS {
        return Err(format!(
            "layers: at most {MAX_LAYERS} layers, got {}",
            req.layers.len()
        ));
    }
    let version = |name: &str| -> Result<Project, String> {
        if name == CURRENT {
            Ok(project.clone())
        } else {
            load(dir, name).map(|(_, p)| p)
        }
    };
    let mut result = version(&req.base)?;
    let base = req.base.as_str();
    let mut loaded: Vec<(&str, Project)> = vec![];
    for (id, from) in &req.layers {
        if !loaded.iter().any(|(n, _)| n == from) {
            loaded.push((from, version(from)?));
        }
        let source = &loaded.iter().find(|(n, _)| n == from).unwrap().1;
        let differ = timing_differs(source, &result);
        if !differ.is_empty() {
            let show = |p: &Project| {
                differ
                    .iter()
                    .map(|f| match *f {
                        "bpm" => format!("bpm {}", p.bpm),
                        "tempo_map" => format!("tempo_map ({} points)", p.tempo_map.len()),
                        "beats" => format!("beats {}", p.beats),
                        _ => format!("seed {}", p.seed),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            return Err(format!(
                "cannot take {id} from {from}: its {} {} from the base {base} ({} against {}). A layer's \
                 sound depends on the score's tempo, length and seed, so it would not sound as it did in {from}",
                differ.join(" and "),
                if differ.len() == 1 {
                    "differs"
                } else {
                    "differ"
                },
                show(source),
                show(&result)
            ));
        }
        let layers = |p: &Project| {
            p.layers
                .iter()
                .map(|l| l.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let layer = find(source, id).ok_or_else(|| {
            format!(
                "unknown layer {id} in {from}; its layers are {}",
                layers(source)
            )
        })?;
        let known = layers(&result);
        let slot = result
            .layers
            .iter_mut()
            .find(|l| l.id == *id)
            .ok_or_else(|| {
                format!("unknown layer {id} in the base {base}; its layers are {known}")
            })?;
        *slot = layer.clone();
    }
    result.validate()?;
    let from: serde_json::Map<String, Value> = req
        .layers
        .iter()
        .map(|(id, v)| (id.clone(), Value::from(v.as_str())))
        .collect();
    let mut report = layer_changes(project, &result);
    report["base"] = base.into();
    report["from"] = from.into();
    Ok((result, report))
}

/// For the `musician` discovery output.
pub(crate) fn catalog() -> Value {
    json!({
        "usage": [
            "take FILE save NAME [--if-match HASH]",
            "take FILE list",
            "take FILE restore NAME [--if-match HASH]",
            "take FILE mix JSON [--if-match HASH]",
            "redo FILE [--if-match HASH]"
        ],
        "stored": ".FILE.phyzome-takes/NAME.json beside the project: its exact bytes when saved. Never overwritten; no delete command",
        "summary": {"usage":"summary FILE","summary_version":SUMMARY_VERSION,"schema":"schema.outputs.summary","duration":"print including tail, in frames and seconds","layers":"ordered layer ids"},
        "identity": "name is the stable id. current means byte equality; active_take names the active match (last saved/restored for this revision, otherwise first by name), null if none. Selection alone does not change revision or history.",
        "name": "[a-z][a-z0-9_]{0,31}; @current names the project itself in mix and audition requests",
        "limits": {"takes": MAX_TAKES, "bytes_per_take": PROJECT_LIMIT, "bytes_total": MAX_TOTAL},
        "restore": "one guarded, reversible edit to the take's exact bytes; refused where a lock of the current project forbids the change, including dropping a lock",
        "mix": {
            "request": {"base": "a take or @current (default)", "layers": "object: layer id -> take or @current"},
            "rules": "a named layer replaces the whole base layer of that id; memory, tempo, length and seed are the base's; a version whose bpm, tempo_map, beats or seed differ from the base is refused; locks of the current project are checked; one guarded, reversible edit",
            "example": {"base": "a", "layers": {"bass": "b"}}
        },
        "redo": "re-applies the state the last undo left; any edit, restore or mix clears it; refused as stale if the project changed in between",
        "audition": "audition FILE OUT.wav with compare:[A,B] writes A then B at matched loudness",
        "unchanged_by_save": "the project, its undo journal and the stem cache"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Mix>("take_mix", "", json!({}));
        let all = crate::schema::command(None).unwrap();
        assert_eq!(
            all["limits"]["request_bytes"]["take_mix"].as_u64(),
            Some(MAX_REQUEST as u64)
        );
        let layers = &all["inputs"]["take_mix"]["schema"]["properties"]["layers"];
        assert_eq!(layers["maxProperties"].as_u64(), Some(MAX_LAYERS as u64));
    }

    fn request(json: &str) -> Result<Mix, String> {
        serde_json::from_str::<Object<Mix>>(json)
            .map(|Object(m)| m)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn names_follow_the_id_rule() {
        for ok in ["a", "take_2", "abcdefghijklmnopqrstuvwxyz012345"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "A",
            "2a",
            "a-b",
            "a/b",
            "../a",
            ".a",
            "a.json",
            "@current",
            "a b",
            "abcdefghijklmnopqrstuvwxyz0123456",
            "é",
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mix_requests_are_strict() {
        let m = request(r#"{"layers":{"bass":"b","kick":"@current"}}"#).unwrap();
        assert_eq!(m.base, CURRENT);
        assert_eq!(
            m.layers,
            [("bass".into(), "b".into()), ("kick".into(), CURRENT.into())]
        );
        for bad in [
            r#"{"layers":{"bass":"b","bass":"a"}}"#,
            r#"{"base":null,"layers":{"bass":"b"}}"#,
            r#"{"layers":{"bass":null}}"#,
            r#"{"layers":[["bass","b"]]}"#,
            r#"{"layers":{"bass":"b"},"extra":1}"#,
            r#"{"base":"a"}"#,
            r#"["a"]"#,
        ] {
            assert!(request(bad).is_err(), "{bad}");
        }
    }

    fn project() -> Project {
        crate::testing::ensemble()
    }

    #[test]
    fn mix_replaces_whole_layers_and_keeps_base_memory_and_timing() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = project();
        a.video = Some(crate::video::VideoReference {
            path: "base.mov".into(),
            offset_ms: -500,
        });
        let mut b = project();
        b.video = Some(crate::video::VideoReference {
            path: "take.mov".into(),
            offset_ms: 250,
        });
        b.layers[1].gain = 0.11;
        b.layers[1].notes.truncate(2);
        b.layers[2].tone = 0.2;
        b.title = "B".into();
        std::fs::write(
            dir.path().join("b.json"),
            super::super::serialize(&b).unwrap(),
        )
        .unwrap();
        let bass = a.layers[1].id.clone();
        let (got, report) =
            mix(dir.path(), &a, &format!(r#"{{"layers":{{"{bass}":"b"}}}}"#)).unwrap();
        let mut want = a.clone();
        want.layers[1] = b.layers[1].clone();
        assert_eq!(got.video, a.video);
        assert_eq!(got, want);
        assert_eq!(report["layers_changed"], json!([bass]));
        // Tempo, length or seed differing from the base: refused, naming them.
        for (field, change) in [
            (
                "bpm",
                Box::new(|p: &mut Project| p.bpm += 1.) as Box<dyn Fn(&mut Project)>,
            ),
            ("beats", Box::new(|p: &mut Project| p.beats += 1.)),
            ("seed", Box::new(|p: &mut Project| p.seed += 1)),
        ] {
            let mut c = b.clone();
            change(&mut c);
            std::fs::write(
                dir.path().join("c.json"),
                super::super::serialize(&c).unwrap(),
            )
            .unwrap();
            let err =
                mix(dir.path(), &a, &format!(r#"{{"layers":{{"{bass}":"c"}}}}"#)).unwrap_err();
            assert!(err.contains(&format!("its {field} differ")), "{err}");
        }
        for (json, why) in [
            (r#"{"layers":{"nope":"b"}}"#, "unknown layer nope in b"),
            (r#"{"layers":{"bass":"zz"}}"#, "unknown take zz"),
            (r#"{"base":"zz","layers":{"bass":"b"}}"#, "unknown take zz"),
            (r#"{"layers":{"bass":"B"}}"#, "invalid take name"),
            (r#"{"layers":{}}"#, "at least one layer"),
        ] {
            let err = mix(dir.path(), &a, json).unwrap_err();
            assert!(err.contains(why), "{json}: {err}");
        }
    }
}
