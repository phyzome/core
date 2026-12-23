//! A bounded, opt-in change journal under the project writer's lock.
//! Project publication is the commit point, not the command's exit status.
use super::*;
use std::collections::BTreeSet;

const KEEP: usize = 64;
// Even disjoint projects contribute at most 2 * 16 ASCII IDs (35 bytes
// each with quotes and comma). Allow 512 bytes/event for 3 hashes, command
// and framing, plus 1 KiB for the envelope, publication and checksum.
const _: () = assert!(1024 + (KEEP + 1) * (512 + 2 * crate::model::MAX_LAYERS * 35) < LIMIT);
const LIMIT: usize = 1 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    cursor: String,
    previous_revision: String,
    revision: String,
    command: String,
    affected_layers: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Feed {
    base: String,
    revision: String,
    events: Vec<Event>,
    pending: Option<(Publication, Event)>,
}

// Rename preserves inode and mtime. A different writer putting identical
// bytes at the destination must not confirm our unpublished intent.
#[derive(Serialize, Deserialize, PartialEq)]
struct Publication(u64, u64, i64, i64);

fn publication(file: &File) -> Result<Publication, String> {
    let m = file.metadata().map_err(|e| e.to_string())?;
    Ok(Publication(m.dev(), m.ino(), m.mtime(), m.mtime_nsec()))
}

// Independent stream identities even for byte-identical projects and undo cycles.
fn token() -> Result<String, String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("cannot create watch cursor: {e}"))?;
    Ok(digest(&bytes))
}

impl Feed {
    fn new(revision: String) -> Result<Self, String> {
        Ok(Self {
            base: token()?,
            revision,
            events: vec![],
            pending: None,
        })
    }

    fn save(&self, out: &Output, replace: bool) -> Result<(), String> {
        let body = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        let mut bytes = format!("watch-v1 {}\n", digest(&body)).into_bytes();
        bytes.extend(body);
        if bytes.len() > LIMIT {
            return Err("watch feed exceeds size limit".into());
        }
        out.write(&out.sidecar(FEED), &bytes, replace)
    }

    fn open(out: &Output, revision: String) -> Result<(Self, bool), String> {
        let bytes = read(&out.sidecar(FEED), LIMIT)?;
        let bad = "invalid watch feed; preserve it and resync on a fresh project copy";
        let (header, body) = bytes
            .split_at_checked(b"watch-v1 \n".len() + 64)
            .ok_or(bad)?;
        if header != format!("watch-v1 {}\n", digest(body)).as_bytes() {
            return Err(bad.into());
        }
        let mut feed: Self = serde_json::from_slice(body).map_err(|_| bad)?;
        if feed.events.len() > KEEP {
            return Err(bad.into());
        }
        // An interrupted writer may have published only the intent. Never
        // evict a committed event until its replacement actually landed.
        let dirty = feed.pending.is_some();
        if let Some((expected, event)) = feed.pending.take()
            && event.revision == revision
            && publication(&regular(&out.path, PROJECT_LIMIT)?)? == expected
        {
            feed.revision = revision.clone();
            feed.events.push(event);
            if feed.events.len() > KEEP {
                feed.base = feed.events.remove(0).cursor;
            }
        }
        if feed.revision != revision {
            return Ok((Self::new(revision)?, true));
        }
        Ok((feed, dirty))
    }
}

fn globals(project: &Project) -> (f64, &[crate::tempo::TempoPoint], f64, u64) {
    // Classify new project fields here rather than silently missing them.
    let Project {
        bpm,
        tempo_map,
        beats,
        seed,
        version: _,
        saved_by: _,
        title: _,
        video: _,
        memory: _,
        layers: _,
    } = project;
    (*bpm, tempo_map, *beats, *seed)
}

fn affected(a: &Project, b: &Project) -> BTreeSet<String> {
    let global = globals(a) != globals(b);
    let mut ids = BTreeSet::new();
    for (from, to) in [(a, b), (b, a)] {
        for (i, layer) in from.layers.iter().enumerate() {
            if global || to.layers.get(i) != Some(layer) {
                ids.insert(layer.id.clone());
            }
        }
    }
    // Sidechains read the unducked source, never a chain of ducked outputs.
    let direct = ids.clone();
    for layer in a.layers.iter().chain(&b.layers) {
        if layer
            .duck
            .as_ref()
            .is_some_and(|d| d.triggers().any(|id| direct.contains(id)))
        {
            ids.insert(layer.id.clone());
        }
    }
    // A group's stem holds its layers, ducked. No duck listens to a group.
    let inner = ids.clone();
    for layer in a.layers.iter().chain(&b.layers) {
        if let Some(group) = &layer.group
            && inner.contains(&layer.id)
        {
            ids.insert(group.clone());
        }
    }
    ids
}

pub(super) fn stage(
    out: &Output,
    command: &str,
    current: &str,
    next: &[u8],
) -> Result<tempfile::NamedTempFile, String> {
    let tmp = out.prepare(next, 0o600)?;
    if !sidecar_exists(&out.sidecar(FEED))? || current.as_bytes() == next {
        return Ok(tmp);
    }
    let previous_revision = digest(current.as_bytes());
    let (mut feed, _) = Feed::open(out, previous_revision.clone())?;
    feed.pending = Some((
        publication(tmp.as_file())?,
        Event {
            cursor: token()?,
            previous_revision,
            revision: digest(next),
            command: command.into(),
            affected_layers: affected(&parse(current.as_bytes())?, &parse(next)?),
        },
    ));
    feed.save(out, true)?;
    Ok(tmp)
}

pub(crate) fn watch(path: &Path, since: Option<&str>) -> Result<Value, String> {
    if since
        .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f')))
    {
        return Err("expected a 64-character lowercase hex watch cursor".into());
    }
    let out = Output::lock_file(path)?;
    let bytes = read(&out.path, PROJECT_LIMIT)?;
    parse(&bytes)?;
    let revision = digest(&bytes);
    let exists = sidecar_exists(&out.sidecar(FEED))?;
    let (feed, dirty) = if exists {
        Feed::open(&out, revision)?
    } else {
        (Feed::new(revision)?, true)
    };
    if dirty {
        feed.save(&out, exists)?;
    }
    let cursor = feed.events.last().map_or(&feed.base, |e| &e.cursor);
    let offset = since.and_then(|s| {
        std::iter::once(&feed.base)
            .chain(feed.events.iter().map(|e| &e.cursor))
            .position(|c| c == s)
    });
    Ok(
        json!({"ok":true,"command":"watch","version":env!("CARGO_PKG_VERSION"),
        "watch_version":1,"revision":feed.revision,"cursor":cursor,"resync":offset.is_none(),
        "events": &feed.events[offset.unwrap_or(feed.events.len())..]}),
    )
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    thread_local! {
        static FAIL: std::cell::RefCell<Option<(PathBuf, bool)>> = const { std::cell::RefCell::new(None) };
    }

    pub(in crate::store) fn fault(path: &Path, after: bool) -> Result<(), String> {
        FAIL.with_borrow_mut(|slot| {
            if slot
                .as_ref()
                .is_some_and(|(p, phase)| p == path && *phase == after)
            {
                *slot = None;
                return Err("injected publication failure".into());
            }
            Ok(())
        })
    }

    #[test]
    fn publication_not_receipt_controls_replay() {
        for command in ["edit", "undo", "redo"] {
            for (suffix, after) in [("", false), ("", true), (UNDO, false), (REDO, false)] {
                if (suffix == UNDO && command != "undo") || (suffix == REDO && command != "redo") {
                    continue;
                }
                let dir = tempfile::tempdir().unwrap();
                // The store publishes through the canonical parent (see
                // `Output::lock`), so the injected path must be spelled the
                // same way, also when TMPDIR is reached through a symlink
                // (macOS: /var is a link to /private/var).
                let root = dir.path().canonicalize().unwrap();
                let p = root.join("p");
                fs::write(&p, serialize(&crate::testing::ensemble()).unwrap()).unwrap();
                let edit = |bpm| format!(r#"{{"op":"tempo","bpm":{bpm}}}"#);
                if command != "edit" {
                    change(&p, Step::Edit(&edit(130)), None).unwrap();
                }
                if command == "redo" {
                    // Leave a second snapshot so Redo::store writes rather than unlinks.
                    change(&p, Step::Edit(&edit(140)), None).unwrap();
                    change(&p, Step::Undo, None).unwrap();
                    change(&p, Step::Undo, None).unwrap();
                }
                let initial = watch(&p, None).unwrap();
                let target = if suffix.is_empty() {
                    p.clone()
                } else {
                    sidecar(&root, &p, suffix)
                };
                FAIL.set(Some((target.clone(), after)));
                let op = edit(135);
                let step = match command {
                    "undo" => Step::Undo,
                    "redo" => Step::Redo,
                    _ => Step::Edit(&op),
                };
                let err = match change(&p, step, None) {
                    Err(err) => err,
                    Ok(reply) => panic!(
                        "{command} succeeded: the failure armed for {} ({} publication) never fired, \
                         so the store did not publish through that exact path; the armed path must \
                         be the canonical one the store uses. Reply: {reply}",
                        target.display(),
                        if after { "after" } else { "before" },
                    ),
                };
                assert!(err.contains("injected publication failure"), "{err}");
                let poll = |r: &Value| watch(&p, Some(r["cursor"].as_str().unwrap())).unwrap();
                let reply = poll(&initial);
                assert_eq!(reply["resync"], false);
                assert_eq!(reply["revision"], digest(&fs::read(&p).unwrap()));
                assert_eq!(reply, poll(&initial));
                assert_eq!(poll(&reply)["events"], json!([]));
                if after || !suffix.is_empty() {
                    assert_ne!(reply["revision"], initial["revision"]);
                    assert_eq!(reply["events"].as_array().unwrap().len(), 1);
                    let event = &reply["events"][0];
                    assert_eq!(event["command"], command);
                    assert_eq!(event["previous_revision"], initial["revision"]);
                    assert_eq!(event["revision"], reply["revision"]);
                } else {
                    assert_eq!(reply["cursor"], initial["cursor"]);
                    assert_eq!(reply["revision"], initial["revision"]);
                    assert_eq!(reply["events"], json!([]));
                }
            }
        }
    }

    #[test]
    fn affected_tracks_positions_globals_and_direct_sidechains() {
        let mut a = crate::testing::ensemble();
        a.layers.truncate(3);
        let check = |a: &Project, b: &Project, ids: &[&str]| {
            let expected = ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
            assert_eq!(affected(a, b), expected);
            assert_eq!(affected(b, a), expected);
        };
        let all = ["kick", "bass", "snare"];
        let mut b = a.clone();
        b.title.push('!');
        check(&a, &b, &[]);
        for field in ["bpm", "beats", "seed"] {
            let mut b = a.clone();
            match field {
                "bpm" => b.bpm += 1.,
                "beats" => b.beats += 1.,
                _ => b.seed ^= 1,
            }
            check(&a, &b, &all);
        }
        let mut b = a.clone();
        b.layers.remove(1);
        check(&a, &b, &["bass", "snare"]);
        let mut b = a.clone();
        b.layers.swap(0, 2);
        check(&a, &b, &["kick", "snare"]);
        let duck = |id: &str| {
            Some(crate::model::Duck {
                layer: id.into(),
                drop_db: 6.,
                attack_ms: 1.,
                release_ms: 100.,
                also: vec![],
                length_ms: None,
            })
        };
        a.layers[0].duck = duck("bass");
        a.layers[1].duck = duck("snare");
        let mut b = a.clone();
        b.layers[2].gain = 0.;
        check(&a, &b, &["bass", "snare"]);
        b.layers.pop();
        b.layers[1].duck = None;
        check(&a, &b, &all);
        let mut b = a.clone();
        b.layers[1].duck.as_mut().unwrap().drop_db += 1.;
        check(&a, &b, &["kick", "bass"]);
    }

    #[test]
    fn a_layer_in_a_group_changes_the_group_s_stem() {
        let mut a = crate::testing::ensemble();
        let mut bus = a.layers[0].clone();
        bus.id = "bus".into();
        a.layers.push(bus);
        a.layers[0].group = Some("bus".into());
        let mut b = a.clone();
        b.layers[0].gain *= 0.5;
        assert!(affected(&a, &b).contains("bus"));
        // Leaving a group changes it too, and a stranger to it does not.
        b.clone_from(&a);
        b.layers[0].group = None;
        assert!(affected(&a, &b).contains("bus"));
        b.clone_from(&a);
        b.layers[1].gain *= 0.5;
        assert!(!affected(&a, &b).contains("bus"));
    }
}
