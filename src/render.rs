use crate::{
    audio, midi,
    model::{MAX_LAYERS, Project, valid_id},
    store::{self, MANIFEST, Output},
};
use rustix::{
    fs::{
        AtFlags, CWD, Dir, Mode, OFlags, RenameFlags, fstat, mkdirat, openat, renameat_with, statat,
    },
    io::Errno,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::fd::AsFd,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

// Generate all paths from the actual directory, never from a marker file.
// Require an exact match, including hidden files and every byte of every WAV.
fn names(dir: &Path, max: usize) -> Result<Vec<String>, String> {
    if !dir.symlink_metadata().map_err(|e| e.to_string())?.is_dir() {
        return Err(format!("expected real export directory: {}", dir.display()));
    }
    let mut names = vec![];
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        if names.len() >= max {
            return Err("unexpected files in export".into());
        }
        names.push(
            entry
                .map_err(|e| e.to_string())?
                .file_name()
                .into_string()
                .map_err(|_| "invalid filename")?,
        );
    }
    names.sort();
    Ok(names)
}

/// Files fingerprinted at a time.
const HASHERS: usize = 4;

fn fingerprints(dir: &Path, staged: bool) -> Result<BTreeMap<String, String>, String> {
    let names = names(&dir.join("stems"), MAX_LAYERS)?;
    if names.is_empty() {
        return Err("no stems".into());
    }
    let mut paths = vec!["mix.wav".to_string(), "song.mid".into()];
    for name in names {
        if !name.strip_suffix(".wav").is_some_and(valid_id) {
            return Err("unexpected file in stems".into());
        }
        paths.push(format!("stems/{name}"));
    }
    let mut files = BTreeMap::new();
    // Several at once: each file is still read back from the disk.
    let next = AtomicUsize::new(0);
    let hashes = Mutex::new(vec![]);
    let work = || {
        while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
            let hash = export_hash(dir, path, staged);
            hashes.lock().unwrap().push((path, hash));
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..HASHERS.min(paths.len()) {
            // Without a thread, this one does the rest.
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
    let mut hashes = hashes.into_inner().unwrap();
    // The first bad file in the usual order is the one reported.
    hashes.sort_by_key(|(path, _)| paths.iter().position(|p| p == *path));
    for (path, hash) in hashes {
        files.insert(path.clone(), hash?);
    }
    Ok(files)
}

pub(crate) fn export_hash(dir: &Path, name: &str, sync: bool) -> Result<String, String> {
    let limit = export_limit(name);
    let file = store::regular(&dir.join(name), limit)?;
    if sync {
        file.sync_all().map_err(|e| e.to_string())?;
    }
    let mut hasher = blake3::Hasher::new();
    // Large reads keep BLAKE3 on its wide SIMD path.
    let mut file = io::BufReader::with_capacity(1 << 20, file.take(limit as u64 + 1));
    let n = io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    if n == 0 || n > limit as u64 {
        return Err(format!("bad export size: {name}"));
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn marker(files: &BTreeMap<String, String>) -> Vec<u8> {
    serde_json::json!({"phyzome_export_v1": files})
        .to_string()
        .into_bytes()
}

fn verify(dir: &Path) -> Result<BTreeMap<String, String>, String> {
    let bad_tree = || {
        "refusing to replace anything but an intact PHYZOME export; choose a new directory"
            .to_owned()
    };
    if names(dir, 4).map_err(|e| format!("{e}; {}", bad_tree()))?
        != [MANIFEST, "mix.wav", "song.mid", "stems"]
    {
        return Err(bad_tree());
    }
    let expected = store::read(&dir.join(MANIFEST), 4096)
        .map_err(|e| format!("{e}; choose a new directory"))?;
    let files = fingerprints(dir, false).map_err(|e| format!("{e}; choose a new directory"))?;
    if marker(&files) != expected {
        return Err("export was modified; choose a new directory".into());
    }
    Ok(files)
}

pub(crate) fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    File::create_new(path)
        .and_then(|mut f| {
            f.write_all(data)?;
            f.sync_all()
        })
        .map_err(|e| e.to_string())
}

fn export_limit(name: &str) -> usize {
    match name {
        MANIFEST => 4096,
        "song.mid" => crate::midi::MAX_BYTES,
        _ => 104 << 20, // panned stereo 24-bit WAVs, including the tail
    }
}

/// macOS can write this metadata into a separate file on FAT-family volumes.
/// Only look for exact companions of known entries in our private stage,
/// never in the destination. The exact-name checks still reject everything else.
pub(crate) fn clean_stage(dir: &Path, expected: &[&str]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    for name in expected {
        let path = dir.join(format!("._{name}"));
        if store::exists(&path)? {
            if !mac_fat(dir)? {
                return Err("unexpected file in export stage".into());
            }
            let mut file = store::regular(&path, 1 << 20)?;
            let mut header = [0; 8];
            file.read_exact(&mut header).map_err(|e| e.to_string())?;
            if header != [0, 5, 0x16, 7, 0, 2, 0, 0] {
                return Err("unexpected file in export stage".into());
            }
            fs::remove_file(path).map_err(|e| e.to_string())?;
        }
    }
    if names(dir, expected.len())? != expected {
        return Err("unexpected files in export stage".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn mac_fat(dir: &Path) -> Result<bool, String> {
    let fs = rustix::fs::statfs(dir).map_err(|e| e.to_string())?;
    Ok([b"exfat".as_slice(), b"msdos"].into_iter().any(|fat| {
        fs.f_fstypename
            .iter()
            .map(|&c| c as u8)
            .take_while(|&c| c != 0)
            .eq(fat.iter().copied())
    }))
}

fn unsupported(e: Errno) -> bool {
    e == Errno::NOTSUP || e == Errno::OPNOTSUPP
}

fn open_dir(parent: &File, name: impl rustix::path::Arg) -> io::Result<File> {
    Ok(File::from(openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}

fn still_at(parent: impl AsFd, name: impl rustix::path::Arg, file: &File) -> io::Result<()> {
    let opened = fstat(file)?;
    let named = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if opened.st_dev != named.st_dev || opened.st_ino != named.st_ino {
        return Err(io::Error::other("output path moved during publication"));
    }
    Ok(())
}

fn open_reserved(parent: &File, name: &OsStr) -> io::Result<File> {
    let reservation = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let dir = open_dir(parent, name)?;
    let opened = fstat(&dir)?;
    if opened.st_dev != reservation.st_dev || opened.st_ino != reservation.st_ino {
        return Err(io::Error::other("output directory reservation moved"));
    }
    for entry in Dir::read_from(&dir)? {
        if !matches!(entry?.file_name().to_bytes(), b"." | b"..") {
            return Err(io::Error::other("new export directory is not empty"));
        }
    }
    still_at(parent, name, &dir)?;
    Ok(dir)
}

fn copy_new(src: &File, dst: &File, name: &str, expected: &str) -> io::Result<()> {
    let input = File::from(openat(
        src,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = input.metadata()?;
    let limit = export_limit(name) as u64;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() == 0 || meta.len() > limit {
        return Err(io::Error::other("invalid staged export file"));
    }
    let mut output = File::from(openat(
        dst,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(0o666),
    )?);
    let mut input = io::BufReader::new(input.take(limit + 1));
    use io::BufRead;
    let mut hash = blake3::Hasher::new();
    loop {
        let chunk = input.fill_buf()?;
        if chunk.is_empty() {
            break;
        }
        output.write_all(chunk)?;
        #[cfg(test)]
        if name == "song.mid" && storage_tests::FAIL_COPY.replace(false) {
            return Err(io::Error::other("injected copy failure"));
        }
        hash.update(chunk);
        let n = chunk.len();
        input.consume(n);
    }
    if hash.finalize().to_hex().as_str() != expected {
        return Err(io::Error::other("staged export file changed"));
    }
    output.sync_all()?;
    still_at(dst, OsStr::new(name), &output)
}

/// There is no atomic directory publication on this filesystem. Reserve a
/// fresh name and populate only known paths, with exclusive creates relative
/// to non-symlink directories. No overwrite or recursive destination cleanup
/// is safe here. On failure the reserved name may hold a partial export.
fn copy_to_fresh(
    stage: &Path,
    out: &Output,
    files: &BTreeMap<String, String>,
    manifest: Option<&str>,
) -> Result<(), String> {
    let parent = File::from(
        rustix::fs::open(
            &out.parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    );
    let src = open_dir(&parent, stage.file_name().unwrap()).map_err(|e| e.to_string())?;
    let name = out.path.file_name().unwrap();
    still_at(CWD, &out.parent, &parent).map_err(|e| e.to_string())?;
    store::check_companion(&out.path)?;
    mkdirat(&parent, name, Mode::from_bits_truncate(0o700)).map_err(|e| {
        format!(
            "cannot reserve fresh export directory {}; choose a new directory: {e}",
            out.path.display()
        )
    })?;
    let copy = || -> io::Result<()> {
        let dst = open_reserved(&parent, name)?;
        let stems = if manifest.is_some() {
            let stage_stems = open_dir(&src, "stems")?;
            mkdirat(&dst, "stems", Mode::from_bits_truncate(0o777))?;
            Some((stage_stems, open_reserved(&dst, OsStr::new("stems"))?))
        } else {
            None
        };
        for (path, hash) in files {
            if let Some(name) = path.strip_prefix("stems/") {
                let (src, dst) = stems
                    .as_ref()
                    .ok_or_else(|| io::Error::other("missing stems directory"))?;
                copy_new(src, dst, name, hash)?;
            } else {
                copy_new(&src, &dst, path, hash)?;
            }
        }
        if let Some((_, stems)) = stems {
            still_at(&dst, OsStr::new("stems"), &stems)?;
            stems.sync_all()?;
        }
        if let Some(hash) = manifest {
            copy_new(&src, &dst, MANIFEST, hash)?;
        }
        dst.sync_all()?;
        still_at(&parent, name, &dst)?;
        still_at(CWD, &out.parent, &parent)?;
        Ok(())
    };
    copy().map_err(|e| {
        format!(
            "cannot complete export; {} may contain partial output; choose a new directory: {e}",
            out.path.display()
        )
    })
}

pub(crate) fn publish_fresh(
    stage: tempfile::TempDir,
    out: &Output,
    files: &BTreeMap<String, String>,
    manifest: Option<&str>,
) -> Result<(), String> {
    match renameat_with(CWD, stage.path(), CWD, &out.path, RenameFlags::NOREPLACE) {
        Ok(()) => {
            let _ = stage.keep();
        }
        Err(e) if unsupported(e) => copy_to_fresh(stage.path(), out, files, manifest)?,
        Err(e) => return Err(e.to_string()),
    }
    out.sync()
}

fn refuse_working_dir(path: &Path) -> Result<(), String> {
    if std::env::current_dir()
        .map_err(|e| e.to_string())?
        .starts_with(path)
    {
        return Err("refusing to replace working directory or ancestor".into());
    }
    Ok(())
}

/// Render to `path`. Returns the meter report, where each layer's audio came
/// from (`synthesized`, `reused`, `silent`), whether an earlier export was
/// replaced and the project that was rendered; `cli` builds the response from
/// them, never from the file, which may have changed since. The response is assembled
/// there on purpose: building it here changed how the compiler laid out the
/// synthesis code and slowed every render by about a tenth (measured).
pub fn render(
    input: &Path,
    path: &Path,
) -> Result<(serde_json::Value, serde_json::Value, bool, Project), String> {
    // Synthesis takes no lock, so renders into one folder run side by side;
    // only publication below holds it.
    let out = Output::open(path)?;
    let source = input.canonicalize().map_err(|e| e.to_string())?;
    if source.starts_with(&out.path) {
        return Err("render destination overlaps project".into());
    }
    let project = store::load(input)?;
    refuse_working_dir(&out.path)?;
    let mut cache = audio::Stems::open(&[&source, &out.path])?;
    if store::exists(&out.path)? && verify(&out.path).is_err() {
        // Another render may have been publishing: look again between writers.
        out.wait()?;
        if store::exists(&out.path)? {
            verify(&out.path)?;
        }
        out.unlock()?;
    }
    let stage = tempfile::Builder::new()
        .prefix(store::STAGE)
        .tempdir_in(&out.parent)
        .map_err(|e| e.to_string())?;
    let dir = stage.path();
    let report = audio::render_metered(&project, dir, &mut cache)?;
    let sources = cache.sources();
    let cache_log = cache.finish();
    write_new(&dir.join("song.mid"), &midi::encode(&project)?)?;
    let mut stems: Vec<_> = project
        .layers
        .iter()
        .filter(|l| l.group.is_none())
        .map(|layer| format!("{}.wav", layer.id))
        .collect();
    stems.sort();
    clean_stage(
        &dir.join("stems"),
        &stems.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    clean_stage(dir, &["mix.wav", "song.mid", "stems"])?;
    let files = fingerprints(dir, true)?;
    let manifest = marker(&files);
    write_new(&dir.join(MANIFEST), &manifest)?;
    clean_stage(dir, &[MANIFEST, "mix.wav", "song.mid", "stems"])?;
    for path in [dir.join("stems"), dir.to_owned()] {
        File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    out.wait()?;
    refuse_working_dir(&out.path)?;
    let replace = store::exists(&out.path)?;
    if replace {
        // Recheck after synthesis. Linux swaps complete trees without a gap.
        let old = verify(&out.path)?;
        renameat_with(CWD, dir, CWD, &out.path, RenameFlags::EXCHANGE).map_err(|e| {
            if unsupported(e) {
                format!("this filesystem cannot atomically replace an export; choose a new directory: {e}")
            } else {
                e.to_string()
            }
        })?;
        let backup = stage.keep();
        out.sync()?;
        // Do not recursively remove an old destination. Keep unexpected data.
        if verify(&backup)? != old {
            return Err(format!(
                "published; changed previous output retained at {}",
                backup.display()
            ));
        }
        for name in old.keys().map(String::as_str).chain([MANIFEST]) {
            fs::remove_file(backup.join(name)).map_err(|e| e.to_string())?;
        }
        fs::remove_dir(backup.join("stems"))
            .and_then(|_| fs::remove_dir(&backup))
            .map_err(|e| e.to_string())?;
        out.sync()?;
    } else {
        publish_fresh(
            stage,
            &out,
            &files,
            Some(blake3::hash(&manifest).to_hex().as_str()),
        )?;
    }
    // Never interleave a meter reading with the CLI's JSON error response.
    if std::env::var_os("PHYZOME_METERS").is_some_and(|value| value == "1") {
        let mut line = serde_json::json!(report);
        line["version"] = serde_json::json!(env!("CARGO_PKG_VERSION"));
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    let mut meters = serde_json::json!(report);
    // Not in the PHYZOME_METERS line above: for `render`'s `stems[]`.
    meters["stem_peak_dbfs"] = project
        .layers
        .iter()
        .filter(|l| l.group.is_none())
        .map(|l| {
            (
                l.id.clone(),
                serde_json::json!(report.stem_peak_dbfs(&l.id)),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let (loudest, mix_peak) = report.before_trim();
    meters["loudest_before_trim"] = loudest
        .into_iter()
        .map(|(layer, dbfs)| serde_json::json!({"layer": layer, "peak_dbfs": dbfs}))
        .collect::<Vec<_>>()
        .into();
    meters["mix_peak_before_trim_dbfs"] = serde_json::json!(mix_peak);
    Ok((meters, sources, replace, project))
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use std::{cell::Cell, os::unix::fs::symlink};

    thread_local! {
        pub(super) static FAIL_COPY: Cell<bool> = const { Cell::new(false) };
    }

    const SCORE: &[u8] = br#"{"version":1,"title":"synthetic","bpm":120,"beats":4,"seed":1,
        "layers":[{"id":"bass","voice":"bass","gain":0.5,"pan":0,"tone":0.5,"space":0,
                   "mute":false,"notes":[],"automation":[]}]}"#;

    fn scratch() -> tempfile::TempDir {
        assert_eq!(
            std::env::var("PHYZOME_CACHE").as_deref(),
            Ok("off"),
            "run directory integration tests with PHYZOME_CACHE=off"
        );
        match std::env::var_os("PHYZOME_TEST_VOLUME") {
            Some(root) => tempfile::tempdir_in(root),
            None => tempfile::tempdir(),
        }
        .unwrap()
    }

    #[test]
    #[ignore = "opt-in filesystem test; set PHYZOME_CACHE=off"]
    fn r1_directory_render() {
        let temp = scratch();
        let score = temp.path().join("p");
        fs::write(&score, SCORE).unwrap();
        let print = temp.path().join("print");
        render(&score, &print).unwrap();
        for name in ["mix.wav", "stems/bass.wav"] {
            assert!(fs::read(print.join(name)).unwrap().starts_with(b"RIFF"));
        }
        let mix = fs::read(print.join("mix.wav")).unwrap();
        let rerender = render(&score, &print);
        #[cfg(target_os = "macos")]
        if mac_fat(temp.path()).unwrap() {
            let e = rerender.as_ref().unwrap_err();
            assert!(e.contains("new directory"), "{e}");
        }
        if std::env::var_os("PHYZOME_TEST_VOLUME").is_none() {
            assert!(
                rerender.unwrap().2,
                "normal volumes allow atomic replacement"
            );
        }
        assert_eq!(fs::read(print.join("mix.wav")).unwrap(), mix);
        fs::write(print.join(".foreign"), b"keep me").unwrap();
        let e = render(&score, &print).unwrap_err();
        assert!(e.contains("new directory"), "{e}");
        assert_eq!(fs::read(print.join(".foreign")).unwrap(), b"keep me");
    }

    #[test]
    #[ignore = "opt-in filesystem test; set PHYZOME_CACHE=off"]
    fn r1_directory_aligned_audition() {
        let temp = scratch();
        let score = temp.path().join("p");
        fs::write(&score, SCORE).unwrap();
        let takes = temp.path().join(".p.phyzome-takes");
        fs::create_dir(&takes).unwrap();
        fs::write(takes.join("a.json"), SCORE).unwrap();
        let pair = temp.path().join("pair");
        let request = r#"{"compare":["a","@current"],"aligned":true,"match":false}"#;
        crate::audio::audition(&score, &pair, request).unwrap();
        let a = fs::read(pair.join("A.wav")).unwrap();
        assert!(a.starts_with(b"RIFF"));
        assert_eq!(a, fs::read(pair.join("B.wav")).unwrap());
        assert!(crate::audio::audition(&score, &pair, request).is_err());
        assert_eq!(a, fs::read(pair.join("A.wav")).unwrap());
        assert_eq!(a, fs::read(pair.join("B.wav")).unwrap());
    }

    #[test]
    fn r1_directory_fallback_refuses_existing_destinations() {
        let temp = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(temp.path()).unwrap();
        let foreign = temp.path().join("foreign");
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join(".hidden"), b"foreign data").unwrap();
        let link = temp.path().join("link");
        symlink(&foreign, &link).unwrap();
        let dangling = temp.path().join("dangling");
        let missing = temp.path().join("missing");
        symlink(&missing, &dangling).unwrap();
        let empty = temp.path().join("empty");
        fs::create_dir(&empty).unwrap();
        for path in [&foreign, &link, &dangling, &empty] {
            let out = Output::lock(path).unwrap();
            assert!(copy_to_fresh(stage.path(), &out, &BTreeMap::new(), None).is_err());
        }
        assert_eq!(fs::read(foreign.join(".hidden")).unwrap(), b"foreign data");
        assert_eq!(fs::read_link(link).unwrap(), foreign);
        assert_eq!(fs::read_link(dangling).unwrap(), missing);
        assert!(!missing.exists());
        assert_eq!(fs::read_dir(empty).unwrap().count(), 0);
    }

    #[test]
    fn r1_directory_fallback_does_not_follow_stage_links() {
        let temp = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(temp.path()).unwrap();
        let foreign = temp.path().join("foreign");
        fs::write(&foreign, b"foreign data").unwrap();
        symlink(&foreign, stage.path().join("A.wav")).unwrap();
        let out = Output::lock(&temp.path().join("pair")).unwrap();
        let files = BTreeMap::from([("A.wav".to_owned(), String::new())]);
        assert!(copy_to_fresh(stage.path(), &out, &files, None).is_err());
        assert!(!store::exists(&out.path.join("A.wav")).unwrap());
        assert_eq!(fs::read(foreign).unwrap(), b"foreign data");
    }

    #[test]
    fn r1_directory_fallback_failed_copy_does_not_publish_marker() {
        let temp = tempfile::tempdir().unwrap();
        let stage = tempfile::tempdir_in(temp.path()).unwrap();
        let midi = vec![1; 16384];
        fs::create_dir(stage.path().join("stems")).unwrap();
        let mut files = BTreeMap::new();
        for (name, data) in [("mix.wav", b"audio".as_slice()), ("song.mid", &midi)] {
            fs::write(stage.path().join(name), data).unwrap();
            files.insert(name.to_owned(), blake3::hash(data).to_hex().to_string());
        }
        let manifest = marker(&files);
        fs::write(stage.path().join(MANIFEST), &manifest).unwrap();
        let out = Output::lock(&temp.path().join("print")).unwrap();
        FAIL_COPY.set(true);
        let e = copy_to_fresh(
            stage.path(),
            &out,
            &files,
            Some(blake3::hash(&manifest).to_hex().as_str()),
        )
        .unwrap_err();
        assert!(e.contains("injected copy failure"), "{e}");
        assert!(e.contains("partial output"), "{e}");
        assert_eq!(fs::read(out.path.join("mix.wav")).unwrap(), b"audio");
        assert!(fs::metadata(out.path.join("song.mid")).unwrap().len() < midi.len() as u64);
        assert!(!store::exists(&out.path.join(MANIFEST)).unwrap());
    }
}
