//! A writer locks its output parent. Replacements are atomic, never truncated
//! in place. A fresh file is normally published whole (see `persist_fresh`).
//! The undo log is written ahead of an edit, after an undo.
//! Redo history and takes are plain files beside the project; see `change`.
use crate::{edit, memory, model::Project};
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod delivery;
pub(crate) use delivery::Delivery;
mod feed;
mod takes;
pub(crate) use feed::watch;
const FEED: &str = ".phyzome-feed";
pub(crate) use takes::{CURRENT, catalog as takes_catalog, list as take_list, save as take_save};
pub(crate) use takes::{SUMMARY_VERSION, project_summary};

pub(crate) const PROJECT_LIMIT: usize = 4 << 20;
const LOG_LIMIT: usize = 16 << 20;
/// Snapshots kept by the undo journal and by the redo file.
const HISTORY: usize = 16;
/// The redo file's size limit. Every state in it was the project or in the
/// journal at the last change (edit, restore or mix); undo and redo only move
/// states between the two, and the state the project holds is in neither.
/// The journal is at most `LOG_LIMIT` bytes:
///     20 (`{"phyzome_undo_v1":[`) + 76 (`],"head":"`, 64 hex, `"}`)
///     + each snapshot as a JSON string + one comma between two.
/// The redo file has the same 96 bytes of framing, so it can exceed the
/// journal only by the last change's project minus the state the project now
/// holds. A project is at most `PROJECT_LIMIT` bytes of valid JSON, whose only
/// characters JSON-escaped in a string are `"`, `\`, tab, newline and carriage
/// return, two bytes each: at most `2 * PROJECT_LIMIT + 2` with its quotes,
/// and the state left behind takes more than 2. So the redo file never needs
/// more than this, and `undo` never has to drop a state to write it.
const REDO_LIMIT: usize = LOG_LIMIT + 2 * PROJECT_LIMIT;
pub const MANIFEST: &str = ".phyzome-export";
/// Sidecars of `NAME`, each `.NAME` plus a suffix: the v1 undo journal (shared
/// with v0.3), the redo file and the takes directory (v0.4 only).
const UNDO: &str = ".phyzome-undo";
const REDO: &str = ".phyzome-redo";
const TAKES: &str = ".phyzome-takes";

fn busy(e: TryLockError) -> String {
    format!("cannot lock output parent: {e}")
}

pub fn exists(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.to_string()),
    }
}

pub fn regular(path: &Path, limit: usize) -> Result<File, String> {
    let check = |m: fs::Metadata| {
        if !m.is_file() || m.nlink() != 1 || m.len() > limit as u64 {
            return Err(format!(
                "expected regular file without links, up to {limit} bytes: {}",
                path.display()
            ));
        }
        Ok(())
    };
    check(
        path.symlink_metadata()
            .map_err(|e| format!("{}: {e}", path.display()))?,
    )?;
    let file = File::from(
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| e.to_string())?,
    );
    check(file.metadata().map_err(|e| e.to_string())?)?;
    Ok(file)
}

pub fn read(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let file = regular(path, limit)?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > limit as u64 {
        return Err("file exceeds size limit".into());
    }
    read_snapshot(file, size as usize)
}

fn read_snapshot(mut file: impl Read, size: usize) -> Result<Vec<u8>, String> {
    let mut data = vec![];
    data.try_reserve_exact(size)
        .map_err(|_| "cannot allocate file buffer")?;
    // Never grow beyond the fallible reservation, even if a writer appends.
    data.resize(size, 0);
    file.read_exact(&mut data).map_err(|e| e.to_string())?;
    loop {
        match file.read(&mut [0]) {
            Ok(0) => return Ok(data),
            Ok(_) => return Err("file grew while reading".into()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[test]
fn snapshot_retries_interrupted_growth_probe() {
    struct InterruptOnce(bool);
    impl Read for InterruptOnce {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.0) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(0)
        }
    }

    let input = || (&b"ab"[..]).chain(InterruptOnce(true));
    let eof = read_snapshot(input(), 2);
    let grown = read_snapshot(input().chain(&b"c"[..]), 2);
    assert_eq!(eof.unwrap(), b"ab");
    assert_eq!(grown.unwrap_err(), "file grew while reading");
}

#[test]
fn snapshot_refuses_size_changes_after_metadata() {
    let mut grown = &b"abcde"[..];
    assert_eq!(
        read_snapshot(&mut grown, 2).unwrap_err(),
        "file grew while reading"
    );
    assert_eq!(grown, b"de"); // Only a single byte beyond the reservation.
    assert!(read_snapshot(&b"a"[..], 2).is_err());
    assert_eq!(read_snapshot(&b"ab"[..], 2).unwrap(), b"ab");
}

/// How long `render` waits for a busy writer before it gives up publishing.
/// Long, because giving up throws away a finished synthesis, and a writer
/// copying a large export to a drive without rename holds the lock for long.
const LOCK_WAIT: Duration = Duration::from_secs(60);
/// What a command's private staging folder beside its output is named.
pub(crate) const STAGE: &str = ".phyzome-stage-";

/// Hold the lock until after sync. Rebuild the path without trailing slashes
/// so they cannot turn a final symlink into a followed directory.
pub struct Output {
    pub path: PathBuf,
    pub parent: PathBuf,
    dir: File,
}

impl Output {
    pub fn lock(path: &Path) -> Result<Self, String> {
        let out = Self::pin(path)?;
        out.dir.try_lock().map_err(busy)?;
        out.refuse_inside()?;
        Ok(out)
    }

    /// Everything `lock` does except the lock, for a command that works long
    /// before it publishes. It must call `wait` before it writes `path`.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let out = Self::pin(path)?;
        // A replacing command must not swap itself into another one's stage.
        // Any spelling: some volumes ignore case.
        let name = out.path.file_name().unwrap().as_encoded_bytes();
        if name
            .get(..STAGE.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(STAGE.as_bytes()))
        {
            return Err("unsafe or reserved output path".into());
        }
        out.refuse_inside()?;
        Ok(out)
    }

    /// Lock an opened parent, waiting a short while for a busy writer, then
    /// repeat the checks that could have changed in the meantime.
    pub(crate) fn wait(&self) -> Result<(), String> {
        self.wait_for(LOCK_WAIT)
    }

    fn wait_for(&self, limit: Duration) -> Result<(), String> {
        let start = Instant::now();
        loop {
            match self.dir.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if start.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(busy(e)),
            }
        }
        // The lock is on the folder first opened; it guards nothing if the
        // path now names another one.
        let same = |held: fs::Metadata, named: fs::Metadata| {
            held.dev() == named.dev() && held.ino() == named.ino()
        };
        let held = self.dir.metadata().map_err(|e| e.to_string())?;
        let named = self
            .parent
            .symlink_metadata()
            .map_err(|e| format!("output parent: {e}"))?;
        if !same(held, named) {
            return Err("output parent changed during the command".into());
        }
        self.refuse_inside()
    }

    /// Let other writers in again before publication.
    pub(crate) fn unlock(&self) -> Result<(), String> {
        self.dir.unlock().map_err(|e| e.to_string())
    }

    fn pin(path: &Path) -> Result<Self, String> {
        let name = path
            .file_name()
            .ok_or("output needs a file or directory name")?;
        let text = path
            .to_str()
            .ok_or("expected UTF-8 output path")?
            .trim_end_matches('/');
        if text.ends_with("/.")
            || delivery::receipt_name(name.as_encoded_bytes())
            || [UNDO, REDO, TAKES, FEED].iter().any(|s| text.ends_with(s))
            || name == MANIFEST
        {
            return Err("unsafe or reserved output path".into());
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| format!("output parent: {e}"))?;
        let dir = File::from(
            rustix::fs::open(
                &parent,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map_err(|e| format!("output parent: {e}"))?,
        );
        Ok(Self {
            path: parent.join(name),
            parent,
            dir,
        })
    }

    fn refuse_inside(&self) -> Result<(), String> {
        // A take never changes, so nothing writes beside one, at any depth.
        if self.parent.ancestors().any(|a| {
            a.file_name()
                .is_some_and(|n| n.as_encoded_bytes().ends_with(TAKES.as_bytes()))
        }) {
            return Err("refusing to write inside a takes directory; takes are immutable".into());
        }
        for ancestor in self.parent.ancestors() {
            if exists(&ancestor.join(MANIFEST))? {
                return Err("refusing to write inside an export".into());
            }
        }
        Ok(())
    }

    fn lock_file(path: &Path) -> Result<Self, String> {
        if path.as_os_str().as_encoded_bytes().ends_with(b"/") {
            return Err("file path must not end with '/'".into());
        }
        Self::lock(path)
    }

    pub fn sync(&self) -> Result<(), String> {
        self.dir
            .sync_all()
            .map_err(|e| format!("published, but directory sync failed: {e}"))
    }

    fn write(&self, path: &Path, data: &[u8], replace: bool) -> Result<(), String> {
        self.write_mode(path, data, replace, 0o600)
    }

    /// Write through a temporary file created with `mode`, from which the
    /// process umask is taken as for any file a program creates.
    fn write_mode(&self, path: &Path, data: &[u8], replace: bool, mode: u32) -> Result<(), String> {
        let tmp = self.prepare(data, mode)?;
        if replace {
            self.publish(tmp, path)
        } else {
            self.publish_with(path, || persist_fresh(tmp, path, data, mode).map(drop))
        }
    }

    fn prepare(&self, data: &[u8], mode: u32) -> Result<tempfile::NamedTempFile, String> {
        let mut tmp = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(mode))
            .tempfile_in(&self.parent)
            .map_err(|e| e.to_string())?;
        tmp.write_all(data)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        Ok(tmp)
    }

    fn publish(&self, tmp: tempfile::NamedTempFile, path: &Path) -> Result<(), String> {
        self.publish_with(path, || {
            tmp.persist(path)
                .map(|_| ())
                .map_err(|e| format!("cannot save {}: {e}", path.display()))
        })
    }

    fn publish_with(
        &self,
        _path: &Path,
        publish: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        #[cfg(test)]
        feed::tests::fault(_path, false)?;
        publish()?;
        #[cfg(test)]
        feed::tests::fault(_path, true)?;
        self.sync()
    }

    fn sidecar(&self, suffix: &str) -> PathBuf {
        sidecar(&self.parent, &self.path, suffix)
    }

    fn log(&self) -> PathBuf {
        self.sidecar(UNDO)
    }

    /// A new file must not inherit history left by an earlier file of that name.
    pub(crate) fn fresh(&self) -> Result<(), String> {
        // The phrases "undo file already exists", "a redo file or takes
        // directory already exists for this name" and "choose a fresh
        // filename" are what v0.3 and v0.4 printed: scripts match them, so
        // they stay, with the paths and the way on added around them.
        let mut found = vec![];
        if sidecar_exists(&self.sidecar(FEED))? {
            found.push("a watch feed already exists".to_owned());
        }
        if exists(&self.log())? {
            found.push(format!(
                "undo file already exists (the undo journal {})",
                self.log().display()
            ));
        }
        let mut later = vec![];
        for (suffix, what) in [(REDO, "the redo file"), (TAKES, "the takes folder")] {
            let path = self.sidecar(suffix);
            if sidecar_exists(&path)? {
                later.push(format!("{what} {}", path.display()));
            }
        }
        if !later.is_empty() {
            found.push(format!(
                "a redo file or takes directory already exists for this name ({})",
                later.join(", ")
            ));
        }
        if found.is_empty() {
            return Ok(());
        }
        Err(format!(
            "history from an earlier project named {} is still here: {}. A new project never takes over another's history: choose a fresh filename, or, if the project that history belonged to is really gone, remove those files and run this again",
            self.path.display(),
            found.join("; ")
        ))
    }
}

/// macOS can write ._NAME on FAT-family volumes even when NAME is created
/// exclusively. Do not let it consume an unrelated, pre-existing companion.
/// This check supplements (never substitutes for) exclusive creation; as for
/// sidecars, external writers must not mutate the parent under our lock.
pub(crate) fn check_companion(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut name = std::ffi::OsString::from("._");
        name.push(path.file_name().ok_or("missing output name")?);
        let companion = path.with_file_name(name);
        if sidecar_exists(&companion)? {
            return Err(format!(
                "{} already exists; choose a new output name",
                companion.display()
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
    Ok(())
}

/// Keep atomic no-clobber publication wherever supported. In particular, an
/// existing path, a permissions error, or an ambiguous failure never retries.
fn persist_fresh(
    tmp: tempfile::NamedTempFile,
    path: &Path,
    bytes: &[u8],
    mode: u32,
) -> Result<File, String> {
    #[cfg(not(test))]
    let result = tmp.persist_noclobber(path);
    #[cfg(test)]
    let result = fresh_tests::persist_noclobber(tmp, path);
    let err = match result {
        Ok(file) => return Ok(file),
        Err(err) => err,
    };
    let errno = err.error.raw_os_error();
    if errno != Some(rustix::io::Errno::NOTSUP.raw_os_error())
        && errno != Some(rustix::io::Errno::OPNOTSUPP.raw_os_error())
    {
        return Err(format!("cannot save {}: {err}", path.display()));
    }

    // FAT/exFAT cannot always publish a staged file exclusively. Keep the
    // complete staged copy until this attempt finishes, but write only via
    // the exclusively created descriptor, never through the pathname again.
    let _staged = err.file;
    check_companion(path)?;
    reserve_fresh(path, mode, |file| {
        if let Some((&first, rest)) = bytes.split_first() {
            // Leave a leading zero until the body is durable. A partial JSON
            // take or project might otherwise parse if only trailing
            // whitespace was lost. The WAV and MIDI headers also need byte 0.
            file.write_all_at(rest, 1)?;
            file.sync_all()?;
            #[cfg(test)]
            fresh_tests::fault_write()?;
            file.write_all_at(&[first], 0)?;
        }
        Ok(())
    })
}

fn reserve_fresh(
    path: &Path,
    mode: u32,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<File, String> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)
        .map_err(|e| format!("cannot save {}: {e}", path.display()))?;

    // The new name is visible before it is complete. On failure it might
    // hold partial data; do not unlink it, even after checking its inode:
    // another process could replace the name between the check and unlink.
    write(&mut file)
        .and_then(|_| file.sync_all())
        .map_err(|e| {
            format!(
                "cannot finish saving {}: {e}; the new file may be incomplete, inspect it before retrying",
                path.display()
            )
        })?;
    let ours = file.metadata().map_err(|e| e.to_string())?;
    let named = path
        .symlink_metadata()
        .ok()
        .filter(|m| m.is_file() && m.dev() == ours.dev() && m.ino() == ours.ino());
    if named.is_none() {
        return Err(format!(
            "cannot save {}: the newly created path changed while writing",
            path.display()
        ));
    }
    Ok(file)
}

#[test]
fn a_lock_held_past_the_wait_is_reported_as_busy() {
    let temp = tempfile::tempdir().unwrap();
    let held = File::open(temp.path()).unwrap();
    held.try_lock().unwrap();
    let out = Output::open(&temp.path().join("out")).unwrap();
    let limit = Duration::from_millis(50);
    let start = Instant::now();
    let error = out.wait_for(limit).unwrap_err();
    assert!(error.starts_with("cannot lock output parent"), "{error}");
    assert!(start.elapsed() >= limit);
    held.unlock().unwrap();
    out.wait_for(limit).unwrap();
}

#[cfg(test)]
mod fresh_tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static EXCLUSIVE_ERROR: Cell<Option<rustix::io::Errno>> = const { Cell::new(None) };
        static INTERRUPT_WRITE: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn fault_write() -> io::Result<()> {
        if INTERRUPT_WRITE.take() {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        } else {
            Ok(())
        }
    }

    pub(super) fn unsupported_next_publish() {
        EXCLUSIVE_ERROR.set(Some(rustix::io::Errno::NOTSUP));
    }

    pub(super) fn persist_noclobber(
        tmp: tempfile::NamedTempFile,
        path: &Path,
    ) -> Result<File, tempfile::PersistError> {
        if let Some(error) = EXCLUSIVE_ERROR.take() {
            Err(tempfile::PersistError {
                error: error.into(),
                file: tmp,
            })
        } else {
            tmp.persist_noclobber(path)
        }
    }

    #[test]
    fn fresh_save_falls_back_on_unsupported_exclusive_publish() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("score.json");
        unsupported_next_publish();
        create(&target, b"complete bytes").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"complete bytes");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn fresh_save_fallback_uses_the_same_creation_mode() {
        let dir = tempfile::tempdir().unwrap();
        for (i, create) in [create, create_export].into_iter().enumerate() {
            let atomic = dir.path().join(format!("atomic-{i}"));
            let fallback = dir.path().join(format!("fallback-{i}"));
            create(&atomic, b"").unwrap();
            EXCLUSIVE_ERROR.set(Some(rustix::io::Errno::OPNOTSUPP));
            create(&fallback, b"").unwrap();
            let mode = |path: &Path| path.metadata().unwrap().mode() & 0o777;
            assert_eq!(mode(&atomic), mode(&fallback));
        }
    }

    #[test]
    fn fresh_save_propagates_other_exclusive_errors() {
        use rustix::io::Errno;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("score.json");
        for errno in [
            Errno::EXIST,
            Errno::ACCESS,
            Errno::IO,
            Errno::NOSPC,
            Errno::INVAL,
        ] {
            EXCLUSIVE_ERROR.set(Some(errno));
            let error = create(&target, b"new bytes").unwrap_err();
            assert!(
                error.contains(&io::Error::from(errno).to_string()),
                "{error}"
            );
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn fresh_save_fallback_respects_exclusive_reservation() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("score.json");
        let dangling = dir.path().join("missing");
        fs::write(&target, b"foreign bytes").unwrap();
        unsupported_next_publish();
        assert!(create(&target, b"new bytes").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"foreign bytes");
        fs::remove_file(&target).unwrap();
        symlink(&dangling, &target).unwrap();
        unsupported_next_publish();
        assert!(create(&target, b"new bytes").is_err());
        assert_eq!(target.read_link().unwrap(), dangling);
        assert!(!dangling.exists());
        fs::remove_file(&target).unwrap();
        fs::create_dir(&target).unwrap();
        unsupported_next_publish();
        assert!(create(&target, b"new bytes").is_err());
        assert!(target.is_dir());
    }

    #[test]
    fn fresh_save_does_not_unlink_or_write_foreign_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("score.json");
        for interrupted in [true, false] {
            let error = reserve_fresh(&target, 0o600, |file| {
                fs::remove_file(&target)?;
                fs::write(&target, b"foreign bytes")?;
                file.write_all(b"ours")?;
                if interrupted {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                Ok(())
            })
            .unwrap_err();
            let message = if interrupted {
                "may be incomplete"
            } else {
                "path changed while writing"
            };
            assert!(error.contains(message), "{error}");
            assert_eq!(fs::read(&target).unwrap(), b"foreign bytes");
            fs::remove_file(&target).unwrap();
        }
    }

    #[test]
    fn fresh_save_interrupted_initial_history_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("score.json");
        let current = "{}";
        fs::write(&path, current).unwrap();
        let out = Output::lock_file(&path).unwrap();
        let mut journal = Journal::open(&out, current).unwrap();
        journal.phyzome_undo_v1.push(current.into());
        unsupported_next_publish();
        INTERRUPT_WRITE.set(true);
        let error = journal.save(&out, b"next").unwrap_err();
        assert!(error.contains("may be incomplete"), "{error}");
        assert_eq!(fs::read(out.log()).unwrap()[0], 0);
        assert!(
            Journal::open(&out, current)
                .err()
                .unwrap()
                .contains("invalid undo file")
        );

        let mut redo = Redo::default();
        redo.phyzome_redo_v1.push(current.into());
        let redo = redo.encode(digest(b"next")).unwrap();
        unsupported_next_publish();
        INTERRUPT_WRITE.set(true);
        let error = Redo::store(&out, redo).unwrap_err();
        assert!(error.contains("may be incomplete"), "{error}");
        assert_eq!(fs::read(out.sidecar(REDO)).unwrap()[0], 0);
        assert!(matches!(Redo::open(&out, current), RedoState::Damaged(_)));
        assert_eq!(fs::read(&path).unwrap(), current.as_bytes());
    }

    #[test]
    fn fresh_save_fault_does_not_affect_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("score.json");
        let out = Output::lock_file(&target).unwrap();
        fs::write(&target, b"old").unwrap();
        let old = File::open(&target).unwrap();
        unsupported_next_publish();
        out.write(&target, b"replaced", true).unwrap();
        assert_eq!(EXCLUSIVE_ERROR.take(), Some(rustix::io::Errno::NOTSUP));
        assert_eq!(fs::read(target).unwrap(), b"replaced");
        assert_eq!(read_snapshot(old, 3).unwrap(), b"old");
    }
}

/// Whether a v0.4 sidecar exists. A name too long to exist cannot exist: v0.3
/// takes project names up to the undo journal's length, and the takes
/// directory's name is one byte longer.
fn sidecar_exists(path: &Path) -> Result<bool, String> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if too_long(&e) || e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn too_long(e: &io::Error) -> bool {
    e.raw_os_error() == Some(rustix::io::Errno::NAMETOOLONG.raw_os_error())
}

fn sidecar(parent: &Path, path: &Path, suffix: &str) -> PathBuf {
    parent.join(format!(
        ".{}{suffix}",
        path.file_name().unwrap().to_string_lossy()
    ))
}

/// A new project file: readable by its owner only, like its undo history.
pub fn create(path: &Path, data: &[u8]) -> Result<(), String> {
    let out = Output::lock_file(path)?;
    out.fresh()?;
    out.write(&out.path, data, false)
}

/// A new export (a WAV from `audition` or `preview`, a MIDI file
/// from `midi`), with the same checks as `create`. It is made to be played
/// and shared, so its mode is 0666 less the process umask, as for any file a
/// program creates and as `render` writes its files (0644 under the usual
/// umask 022).
pub fn create_export(path: &Path, data: &[u8]) -> Result<(), String> {
    let out = Output::lock_file(path)?;
    out.fresh()?;
    out.write_mode(&out.path, data, false, 0o666)
}

/// The checks `create` will make, and that the file does not exist yet, so a
/// slow command can refuse a bad output before doing any work. Returns the
/// path through the real parent. `create` checks again when it writes.
pub fn check_new(path: &Path) -> Result<PathBuf, String> {
    let out = Output::lock_file(path)?;
    out.fresh()?;
    if exists(&out.path)? {
        return Err(format!(
            "{} already exists; choose a new file",
            path.display()
        ));
    }
    Ok(out.path)
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Project, String> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err("expected a JSON project object".into());
    }
    let mut project: Project = serde_json::from_slice(bytes).map_err(|e| {
        let text = String::from_utf8_lossy(bytes);
        format!(
            "invalid project: {}",
            crate::schema::explain("project", &text, &e)
        )
    })?;
    project.validate()?;
    for layer in &mut project.layers {
        if layer.synth.is_none() {
            layer.synth = crate::model::Synth::for_voice(&layer.voice);
        }
        if layer.drum.is_none() {
            layer.drum = crate::model::Drum::for_voice(&layer.voice);
        }
    }
    Ok(project)
}

pub fn load(path: &Path) -> Result<Project, String> {
    let mut project = parse(&read(path, PROJECT_LIMIT)?)?;
    crate::media::resolve(path, &mut project)?;
    Ok(project)
}

pub fn serialize(project: &Project) -> Result<Vec<u8>, String> {
    project.validate()?;
    let mut data = serde_json::to_vec_pretty(project).map_err(|e| e.to_string())?;
    data.push(b'\n');
    if data.len() > PROJECT_LIMIT {
        return Err(
            "project exceeds 4 MiB, which a song near several limits at once can reach; use fewer notes, clips or lane points, or round them to fewer decimals"
                .into(),
        );
    }
    Ok(data)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    phyzome_undo_v1: Vec<String>,
    head: String,
    /// `open` dropped a snapshot an interrupted command left. Never stored.
    #[serde(skip)]
    reconciled: bool,
}

impl Journal {
    fn open(out: &Output, current: &str) -> Result<Self, String> {
        let head = digest(current.as_bytes());
        if !exists(&out.log())? {
            return Ok(Self {
                phyzome_undo_v1: vec![],
                head,
                reconciled: false,
            });
        }
        let mut journal: Self = serde_json::from_slice(&read(&out.log(), LOG_LIMIT)?)
            .map_err(|e| format!("invalid undo file: {e}"))?;
        if journal.phyzome_undo_v1.len() > HISTORY {
            return Err("invalid undo log length".into());
        }
        if journal.head != head {
            // Interrupted between the two renames: the file still/already
            // holds the last snapshot. Reconcile without applying it twice.
            if journal.phyzome_undo_v1.last().map(String::as_str) != Some(current) {
                return Err(
                    "undo file does not match project; preserve both and edit a fresh copy".into(),
                );
            }
            journal.phyzome_undo_v1.pop();
            journal.reconciled = true;
        }
        Ok(journal)
    }

    fn save(&mut self, out: &Output, next: &[u8]) -> Result<(), String> {
        self.head = digest(next);
        while self.phyzome_undo_v1.len() > HISTORY {
            self.phyzome_undo_v1.remove(0);
        }
        loop {
            let bytes = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
            if bytes.len() <= LOG_LIMIT {
                return out.write(&out.log(), &bytes, exists(&out.log())?);
            }
            self.phyzome_undo_v1.remove(0);
        }
    }
}

/// States `undo` left, the next one to redo last. `head` is the revision they
/// apply to. A separate file: the v1 journal above must stay byte-compatible
/// with v0.3, which knows nothing of redo and rejects unknown fields.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Redo {
    phyzome_redo_v1: Vec<String>,
    head: String,
}

enum RedoState {
    Missing,
    Ready(Redo),
    /// Recorded for another revision: never applied, kept until replaced.
    Stale(String),
    Damaged(String),
}

impl Redo {
    fn open(out: &Output, current: &str) -> RedoState {
        let path = out.sidecar(REDO);
        match sidecar_exists(&path) {
            Ok(false) => return RedoState::Missing,
            Err(e) => return RedoState::Damaged(e),
            Ok(true) => {}
        }
        let mut redo: Self = match read(&path, REDO_LIMIT)
            .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        {
            Ok(redo) => redo,
            Err(e) => return RedoState::Damaged(e),
        };
        let hex = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
        if redo.phyzome_redo_v1.len() > HISTORY || !hex(&redo.head) {
            return RedoState::Damaged("invalid redo history length or revision".into());
        }
        let head = digest(current.as_bytes());
        if redo.head != head {
            // An undo writes this file first and a redo writes it last, so a
            // process killed between renames leaves the project equal to the
            // newest entry. Drop it: redoing to the state the project already
            // has would apply it twice. Anything else is stale.
            if redo.phyzome_redo_v1.last().map(String::as_str) != Some(current) {
                return RedoState::Stale(redo.head);
            }
            redo.phyzome_redo_v1.pop();
            redo.head = head;
        }
        RedoState::Ready(redo)
    }

    /// The file's bytes for revision `head` (`None`: empty, so no file), or
    /// why it cannot be stored. Nothing is ever dropped: each entry is a state
    /// `redo` could restore. Within `REDO_LIMIT` this refuses only a history
    /// revived by an older phyzome or by hand (see `REDO_LIMIT`).
    fn encode(&mut self, head: String) -> Result<Option<Vec<u8>>, String> {
        self.head = head;
        if self.phyzome_redo_v1.is_empty() {
            return Ok(None);
        }
        let bytes = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
        if self.phyzome_redo_v1.len() > HISTORY || bytes.len() > REDO_LIMIT {
            return Err(format!(
                "the redo history would hold {} states in {} bytes, beyond its limit of {HISTORY} states \
                 and {REDO_LIMIT} bytes",
                self.phyzome_redo_v1.len(),
                bytes.len()
            ));
        }
        Ok(Some(bytes))
    }

    fn store(out: &Output, bytes: Option<Vec<u8>>) -> Result<(), String> {
        let path = out.sidecar(REDO);
        match bytes {
            Some(bytes) => out.write(&path, &bytes, exists(&path)?),
            None => match fs::remove_file(&path) {
                Ok(()) => out.sync(),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("cannot remove the redo file: {e}")),
            },
        }
    }
}

fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// A single read supplies both the model and its byte revision.
pub fn snapshot(path: &Path, proposal: Option<&str>) -> Result<Value, String> {
    let bytes = read(path, PROJECT_LIMIT)?;
    let project = parse(&bytes)?;
    let revision = digest(&bytes);
    if let Some(input) = proposal {
        let (next, warnings) = edit::proposal(&project, input, Some(path))?;
        let changed = next != project;
        if changed {
            serialize(&next)?;
        }
        let changes = edit::diff(&project, &next);
        let mut report = json!({"revision":revision,"changed":changed,"changes":changes});
        if !warnings.is_empty() {
            report["warnings"] = json!(warnings);
        }
        Ok(report)
    } else {
        Ok(json!({"revision":revision,"project":project}))
    }
}

/// A command that changes the project through the undo journal.
pub(crate) enum Step<'a> {
    Edit(&'a str),
    Undo,
    Redo,
    Restore(&'a str),
    Mix(&'a str),
}

// Crash safety. Normally each write below is an atomic publication followed by
// a directory sync. With the fresh-file fallback, interruption during the
// first J or R write can instead leave invalid history, but not change P.
// Such history fails validation, rather than being applied. Replacements stay
// atomic. P is the project, J the undo journal, R the redo file; C the current
// state, N the next.
//
// - edit, restore, mix, redo: J (C pushed, head N), then P = N, then R. Killed
//   after J: P is still C and `Journal::open` drops the pushed C (as in v0.3);
//   R still matches C. Killed after P: the change is complete. A redo left R
//   holding N on top: `Redo::open` sees N equals P and drops it. An edit only
//   failed to remove R, which no longer matches P and is refused as stale,
//   with two exceptions, both real earlier transitions: if N is R's newest
//   state, the edit was the same transition as a redo and the history goes on
//   as after one; if N is the revision R was recorded for, R applies again.
// - undo: if `Journal::open` dropped a leftover snapshot, J is rewritten as
//   reconciled first (a state v0.3 also reads as consistent). Then R (C
//   pushed, head X), then P = X, then J. Killed after R: P is C, which is R's
//   newest entry, so `Redo::open` drops it and the earlier redo history is
//   intact. Killed after P: `Journal::open` sees X on top of J and drops it;
//   R already matches X. Without the first rewrite, an undo killed after P
//   following an edit killed after J would leave J matching neither state.
//
// No order applies a snapshot twice, and every state reachable by undo or redo
// before the kill still is, except that an interrupted edit's stale R can no
// longer be redone (the edit was meant to clear it).
pub(crate) fn change(path: &Path, step: Step, expected: Option<&str>) -> Result<Value, String> {
    let out = Output::lock_file(path)?;
    let bytes = read(&out.path, PROJECT_LIMIT)?;
    let revision = digest(&bytes);
    if expected.is_some_and(|hash| hash != revision) {
        return Err("stale revision: inspect the project before retrying".into());
    }
    let project = parse(&bytes)?;
    let current = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    if let Step::Redo = step {
        // The redo file first: after another program changed the project, it
        // is the clearer reason (the journal may not match either).
        let history = open_redo(&out, &current)?;
        return redo(&out, Journal::open(&out, &current)?, current, history);
    }
    let journal = Journal::open(&out, &current)?;
    let mut selection = None;
    let (command, next, mut response) = match step {
        Step::Undo => return undo(&out, journal, current),
        Step::Redo => unreachable!("handled above"),
        Step::Edit(operations) => {
            let (mut next, warnings) = edit::proposal(&project, operations, Some(&out.path))?;
            if next
                .layers
                .iter()
                .flat_map(|l| &l.clips)
                .any(|c| c.samples.is_empty())
            {
                crate::media::resolve(&out.path, &mut next)?;
            }
            // Harmony already resolved its sources. Never compare runtime
            // samples against the unloaded score when reporting layer edits.
            for clip in next.layers.iter_mut().flat_map(|l| &mut l.clips) {
                clip.samples = Default::default();
            }
            let bytes = (next != project).then(|| serialize(&next)).transpose()?;
            // Which layers the edit touched, as take restore reports it.
            let mut report = takes::layer_changes(&project, &next);
            if !warnings.is_empty() {
                report["warnings"] = json!(warnings);
            }
            ("edit", bytes, report)
        }
        Step::Restore(name) => {
            let (bytes, take) = takes::load(&out.sidecar(TAKES), name)?;
            memory::check_locks(&project, &take, None)
                .map_err(|e| format!("cannot restore take {name}: {e}; nothing was written"))?;
            let mut report = takes::layer_changes(&project, &take);
            report["take"] = name.into();
            selection = takes::Selection::prepare(&out.sidecar(TAKES), &digest(&bytes), name)?;
            let next = (bytes != current.as_bytes()).then_some(bytes);
            ("take restore", next, report)
        }
        Step::Mix(input) => {
            let (next, report) = takes::mix(&out.sidecar(TAKES), &project, input)?;
            memory::check_locks(&project, &next, None)
                .map_err(|e| format!("mix refused: {e}; nothing was written"))?;
            let bytes = (next != project).then(|| serialize(&next)).transpose()?;
            ("take mix", bytes, report)
        }
    };
    let changed = next.is_some();
    let revision = next.as_deref().map_or(revision, digest);
    if let Some(next) = next {
        commit(&out, journal, current, &next, command)?;
    }
    takes::Selection::store(&out.sidecar(TAKES), selection)?;
    let mut receipt = json!({"ok":true,"command":command,"revision":revision,"changed":changed});
    if let (Some(receipt), Some(extra)) = (receipt.as_object_mut(), response.as_object_mut()) {
        receipt.append(extra);
    }
    Ok(receipt)
}

/// Journal first, then the project (as in v0.3), then clear the redo history.
fn commit(
    out: &Output,
    mut journal: Journal,
    current: String,
    next: &[u8],
    command: &str,
) -> Result<(), String> {
    let tmp = feed::stage(out, command, &current, next)?;
    journal.phyzome_undo_v1.push(current);
    journal.save(out, next)?;
    out.publish(tmp, &out.path)?;
    // Best effort, after the change is complete: a redo file left behind no
    // longer matches the project, so `redo` refuses it as stale. An edit pays
    // one failed unlink when there is no redo history.
    if fs::remove_file(out.sidecar(REDO)).is_ok() {
        let _ = out.sync();
    }
    Ok(())
}

/// A snapshot from the journal or the redo file, checked before it is used.
fn checked(snapshot: &str) -> Result<(), String> {
    if snapshot.len() > PROJECT_LIMIT {
        return Err("invalid undo snapshot size".into());
    }
    parse(snapshot.as_bytes()).map(|_| ())
}

/// `undo` never discards a state `redo` could otherwise restore, and never
/// does so silently: whatever the journal holds, undoing all of it and redoing
/// all of it returns to the exact starting bytes (see `REDO_LIMIT`). A redo
/// history that cannot take one more state is refused before anything changes.
fn undo(out: &Output, mut journal: Journal, current: String) -> Result<Value, String> {
    let previous = journal
        .phyzome_undo_v1
        .last()
        .cloned()
        .ok_or("nothing to undo")?;
    checked(&previous)?;
    let revision = digest(previous.as_bytes());
    // A stale or damaged redo file is replaced: it could never be applied.
    let mut redo = match Redo::open(out, &current) {
        RedoState::Ready(redo) => redo,
        _ => Redo::default(),
    };
    redo.phyzome_redo_v1.push(current.clone());
    let redo = redo.encode(revision.clone()).map_err(|e| {
        format!(
            "cannot undo: {e}, and undo never drops a state redo could restore. Nothing was changed. \
             Redo first, or remove {} to discard the redo history",
            out.sidecar(REDO).display()
        )
    })?;
    let tmp = feed::stage(out, "undo", &current, previous.as_bytes())?;
    if journal.reconciled {
        // An interrupted command left a snapshot that `open` dropped in
        // memory. Undo writes the project before the journal, so store the
        // reconciled journal first: a second interruption then leaves a
        // journal that matches, as v0.3 would read it, instead of one that
        // matches neither state.
        journal.save(out, current.as_bytes())?;
    }
    journal.phyzome_undo_v1.pop();
    Redo::store(out, redo)?;
    out.publish(tmp, &out.path)?;
    journal.save(out, previous.as_bytes())?;
    Ok(json!({"ok":true,"command":"undo","revision":revision,"changed":true}))
}

/// The redo history for `current`, or why `redo` must refuse.
fn open_redo(out: &Output, current: &str) -> Result<Redo, String> {
    match Redo::open(out, current) {
        RedoState::Ready(redo) => Ok(redo),
        RedoState::Missing => Err("nothing to redo".into()),
        RedoState::Damaged(e) => Err(format!(
            "the redo file {} is damaged ({e}); nothing was applied. Delete it to discard the redo history",
            out.sidecar(REDO).display()
        )),
        RedoState::Stale(recorded) => Err(format!(
            "the redo history is stale: it was recorded at revision {recorded}, but the project is now at \
             {} (changed by another program, an older phyzome or by hand). Nothing was applied; the next \
             undo or edit replaces it",
            digest(current.as_bytes())
        )),
    }
}

fn redo(
    out: &Output,
    mut journal: Journal,
    current: String,
    mut redo: Redo,
) -> Result<Value, String> {
    let next = redo.phyzome_redo_v1.pop().ok_or("nothing to redo")?;
    checked(&next).map_err(|e| {
        format!(
            "the redo file {} holds a state that is not a valid project ({e}); nothing was applied. \
             Remove the redo file to discard the redo history; the undo journal is unaffected",
            out.sidecar(REDO).display()
        )
    })?;
    let revision = digest(next.as_bytes());
    let left = redo.phyzome_redo_v1.len();
    let remaining = redo.encode(revision.clone())?;
    let tmp = feed::stage(out, "redo", &current, next.as_bytes())?;
    journal.phyzome_undo_v1.push(current);
    journal.save(out, next.as_bytes())?;
    out.publish(tmp, &out.path)?;
    Redo::store(out, remaining).map_err(|e| {
        format!("redo applied (revision {revision}), but the redo file was not updated: {e}")
    })?;
    Ok(json!({"ok":true,"command":"redo","revision":revision,"changed":true,"redo_left":left}))
}

/// A version named in a request: a take of `file`, or `@current`, the file.
pub(crate) fn version(file: &Path, name: &str) -> Result<(Vec<u8>, Project), String> {
    if name == takes::CURRENT {
        let bytes = read(file, PROJECT_LIMIT)?;
        let mut project = parse(&bytes)?;
        crate::media::resolve(file, &mut project)?;
        return Ok((bytes, project));
    }
    let (bytes, mut project) = takes::load(&takes::dir_of(file)?, name)?;
    crate::media::resolve(file, &mut project)?;
    Ok((bytes, project))
}

pub(crate) fn revision(bytes: &[u8]) -> String {
    digest(bytes)
}
