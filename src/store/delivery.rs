//! Delivery alone may replace a previous export. Its receipt is evidence of
//! provenance in a trusted output directory, not authentication against someone
//! who can forge both files. The directory lock serializes PHYZOME writers.
//! Checks catch swaps between preflight and commit and after staging. Like
//! other atomic store replacements, the final rename requires a trusted
//! parent: POSIX has no conditional rename that compares the victim's inode.
use super::*;

const SUFFIX: &str = ".phyzome-delivery";
const RECEIPT_LIMIT: usize = 1024;
const WAV_MODE: u32 = 0o666;
const RECEIPT_MODE: u32 = 0o600;

fn ends_with_ci(name: &[u8], suffix: &str) -> bool {
    name.get(name.len().saturating_sub(suffix.len())..)
        .is_some_and(|end| end.eq_ignore_ascii_case(suffix.as_bytes()))
}

pub(super) fn receipt_name(name: &[u8]) -> bool {
    name.starts_with(b".") && ends_with_ci(name, SUFFIX)
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

impl Stamp {
    fn regular(path: &Path, m: fs::Metadata) -> Result<Self, String> {
        if !m.is_file() || m.nlink() != 1 {
            return Err(format!(
                "expected a regular file without links: {}",
                path.display()
            ));
        }
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        })
    }

    fn identity(self) -> (u64, u64) {
        (self.dev, self.ino)
    }
}

fn named(path: &Path) -> Result<Option<Stamp>, String> {
    match path.symlink_metadata() {
        Ok(m) => Stamp::regular(path, m).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn stamped(path: &Path, file: &File) -> Result<Stamp, String> {
    Stamp::regular(path, file.metadata().map_err(|e| e.to_string())?)
}

fn changed(path: &Path) -> String {
    format!(
        "{} changed during delivery; inspect it and retry",
        path.display()
    )
}

fn confirm(path: &Path, expected: Option<Stamp>) -> Result<(), String> {
    if named(path)? != expected {
        return Err(changed(path));
    }
    Ok(())
}

fn matches_digest(path: &Path, expected: Stamp, hash: &str) -> Result<bool, String> {
    let file = regular(
        path,
        expected.len.try_into().map_err(|_| "delivery too large")?,
    )?;
    if stamped(path, &file)? != expected {
        return Err(changed(path));
    }
    let mut hasher = blake3::Hasher::new();
    hasher
        .update_reader((&file).take(expected.len.saturating_add(1)))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if stamped(path, &file)? != expected {
        return Err(changed(path));
    }
    confirm(path, Some(expected))?;
    Ok(hasher.finalize().to_hex().as_str() == hash)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    phyzome_delivery_v1: String, // digest of the canonical destination path bytes
    wav: Stamp,
    digest: String, // digest of the complete output bytes
}

#[derive(Debug)]
struct Proof {
    stamp: Stamp,
    bytes: Vec<u8>,
    receipt: Receipt,
}

fn receipt_bytes(path: &Path, stamp: Stamp) -> Result<Vec<u8>, String> {
    let file = regular(path, RECEIPT_LIMIT)?;
    if stamped(path, &file)? != stamp {
        return Err(changed(path));
    }
    let bytes = read_snapshot(&file, stamp.len as usize)?;
    if stamped(path, &file)? != stamp {
        return Err(changed(path));
    }
    confirm(path, Some(stamp))?;
    Ok(bytes)
}

fn receipt_conflict(path: &Path) -> String {
    format!(
        "cannot use delivery receipt {}; choose a new output name",
        path.display()
    )
}

fn read_proof(path: &Path, destination: &str) -> Result<Option<Proof>, String> {
    let conflict = |_| receipt_conflict(path);
    let Some(stamp) = named(path).map_err(conflict)? else {
        return Ok(None);
    };
    let bytes = receipt_bytes(path, stamp).map_err(conflict)?;
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|_| receipt_conflict(path))?;
    let valid_digest = receipt.digest.len() == 64
        && receipt
            .digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if receipt.phyzome_delivery_v1 != destination || !valid_digest || receipt.wav.len == 0 {
        return Err(receipt_conflict(path));
    }
    Ok(Some(Proof {
        stamp,
        bytes,
        receipt,
    }))
}

fn dir_identity(m: fs::Metadata) -> Result<(u64, u64), String> {
    if !m.is_dir() {
        return Err("output parent is no longer a directory".into());
    }
    Ok((m.dev(), m.ino()))
}

/// A preflight token. The lock is released during synthesis and reacquired for
/// publication, which is conditional even when overwrite was requested.
#[derive(Debug)]
pub(crate) struct Delivery {
    pub path: PathBuf,
    requested: PathBuf,
    parent: (u64, u64),
    score: PathBuf,
    source: Stamp,
    wav: Option<Stamp>,
    receipt: PathBuf,
    destination: String,
    proof: Option<Proof>,
    owned: bool,
}

impl Delivery {
    pub fn check(score: &Path, out: &Path, overwrite: bool) -> Result<Self, String> {
        let mut out_path = Output::lock_file(out)?;
        let name = out_path.path.file_name().unwrap().as_encoded_bytes();
        if name.eq_ignore_ascii_case(MANIFEST.as_bytes())
            || [UNDO, REDO, TAKES, FEED]
                .iter()
                .any(|suffix| ends_with_ci(name, suffix))
            || (cfg!(target_os = "macos") && name.starts_with(b"._"))
        {
            return Err("unsafe or reserved output path".into());
        }
        out_path.fresh()?;
        check_companion(&out_path.path)?;
        let parent = dir_identity(out_path.dir.metadata().map_err(|e| e.to_string())?)?;
        let score = std::path::absolute(score).map_err(|e| e.to_string())?;
        let source =
            named(&score)?.ok_or_else(|| format!("score does not exist: {}", score.display()))?;
        // Imported clip sources beside this score are immutable, even when
        // the caller allows replacement of unrelated WAVs.
        if score
            .with_extension("audio")
            .canonicalize()
            .is_ok_and(|media| out_path.path.starts_with(media))
        {
            return Err("cannot deliver into the score's audio directory".into());
        }
        let wav = named(&out_path.path)?;
        if wav.is_some_and(|w| w.identity() == source.identity()) {
            return Err("delivery output must not be the score".into());
        }
        // Preserve the directory entry's spelling on case-insensitive
        // volumes. Only resolve an existing, checked single-link file.
        if wav.is_some() {
            let actual = out_path.path.canonicalize().map_err(|e| e.to_string())?;
            if actual.parent() != Some(&out_path.parent) {
                return Err(changed(&out_path.path));
            }
            confirm(&out_path.path, wav)?;
            confirm(&actual, wav)?;
            out_path.path = actual;
        }
        let receipt = out_path.sidecar(SUFFIX);
        check_companion(&receipt)?;
        let destination = digest(out_path.path.as_os_str().as_encoded_bytes());
        let proof = read_proof(&receipt, &destination)?;
        if proof
            .as_ref()
            .is_some_and(|p| p.stamp.identity() == source.identity())
        {
            return Err("delivery receipt must not be the score".into());
        }
        let owned = match (&proof, wav) {
            (Some(proof), Some(wav)) if proof.receipt.wav == wav => {
                matches_digest(&out_path.path, wav, &proof.receipt.digest)?
            }
            _ => false,
        };
        if wav.is_some() && !owned && !overwrite {
            return Err(format!(
                "{} already exists and is not a verified PHYZOME delivery; choose a new file or set \"overwrite\":true",
                out_path.path.display()
            ));
        }
        let delivery = Self {
            path: out_path.path.clone(),
            requested: std::path::absolute(out)
                .map_err(|e| e.to_string())?
                .with_file_name(out_path.path.file_name().unwrap()),
            parent,
            score,
            source,
            wav,
            receipt,
            destination,
            proof,
            owned,
        };
        delivery.verify(&out_path, wav)?;
        Ok(delivery)
    }

    fn verify_parent(&self, out: &Output) -> Result<(), String> {
        let input_parent = self.requested.parent().unwrap();
        if self.path != out.path
            || dir_identity(out.dir.metadata().map_err(|e| e.to_string())?)? != self.parent
            || input_parent.canonicalize().map_err(|e| e.to_string())? != out.parent
            || dir_identity(out.parent.symlink_metadata().map_err(|e| e.to_string())?)?
                != self.parent
        {
            return Err(changed(&out.parent));
        }
        Ok(())
    }

    fn verify(&self, out: &Output, wav: Option<Stamp>) -> Result<(), String> {
        self.verify_parent(out)?;
        out.fresh()?;
        confirm(&self.score, Some(self.source))?;
        // Before the WAV rename its companion must be unoccupied. Afterwards,
        // the filesystem might have created metadata for our new WAV.
        if wav == self.wav {
            check_companion(&self.path)?;
        }
        check_companion(&self.receipt)?;
        match &self.proof {
            Some(proof) if receipt_bytes(&self.receipt, proof.stamp)? != proof.bytes => {
                return Err(changed(&self.receipt));
            }
            Some(_) => (),
            None => confirm(&self.receipt, None)?,
        }
        confirm(&self.path, wav)
    }

    pub fn publish(self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Err("cannot publish an empty delivery".into());
        }
        let out = Output::lock_file(&self.requested)?;
        self.verify(&out, self.wav)?;
        let wav_digest = digest(bytes);
        let temp = out.prepare(bytes, WAV_MODE)?;
        if self.owned {
            let proof = &self.proof.as_ref().unwrap().receipt;
            if !matches_digest(&self.path, proof.wav, &proof.digest)? {
                return Err(changed(&self.path));
            }
        }
        self.verify(&out, self.wav)?;
        let file = commit(temp, &self.path, bytes, WAV_MODE, self.wav.is_some())?;
        let result = (|| {
            out.sync()?;
            // Use the published descriptor's identity, not whatever happens
            // to occupy the output pathname after the rename.
            let wav = stamped(&self.path, &file)?;
            if wav.len != bytes.len() as u64 || !matches_digest(&self.path, wav, &wav_digest)? {
                return Err(changed(&self.path));
            }
            let receipt = Receipt {
                phyzome_delivery_v1: self.destination.clone(),
                wav,
                digest: wav_digest,
            };
            let receipt = serde_json::to_vec(&receipt).map_err(|e| e.to_string())?;
            let temp = out.prepare(&receipt, RECEIPT_MODE)?;
            self.verify(&out, Some(wav))?;
            #[cfg(test)]
            tests::before_receipt()?;
            commit(
                temp,
                &self.receipt,
                &receipt,
                RECEIPT_MODE,
                self.proof.is_some(),
            )?;
            out.sync()
        })();
        // If receipt publication failed before rename, a previous receipt
        // cannot authorize this new inode. Never roll back by removing names
        // or claim a successful delivery when provenance could not be saved.
        result.map_err(|e: String| {
            format!(
                "delivery output was published, but could not confirm its receipt: {e}; inspect {} before retrying",
                self.path.display()
            )
        })
    }
}

fn commit(
    temp: tempfile::NamedTempFile,
    path: &Path,
    bytes: &[u8],
    mode: u32,
    replace: bool,
) -> Result<File, String> {
    if replace {
        temp.persist(path)
            .map_err(|e| format!("cannot save {}: {e}", path.display()))
    } else {
        persist_fresh(temp, path, bytes, mode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, os::unix::fs::symlink};

    thread_local! {
        static FAIL_RECEIPT: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn before_receipt() -> Result<(), String> {
        if FAIL_RECEIPT.take() {
            Err("injected receipt publication failure".into())
        } else {
            Ok(())
        }
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let score = dir.path().join("score.json");
        fs::write(&score, b"score").unwrap();
        let wav = dir.path().join("print.wav");
        (dir, score, wav)
    }

    fn receipt(wav: &Path) -> PathBuf {
        sidecar(wav.parent().unwrap(), wav, SUFFIX)
    }

    fn send(score: &Path, wav: &Path, data: &[u8], overwrite: bool) -> Result<(), String> {
        Delivery::check(score, wav, overwrite)?.publish(data)
    }

    #[test]
    fn delivery_store_case_alias_uses_existing_spelling() {
        let (dir, score, wav) = fixture();
        send(&score, &wav, b"first", false).unwrap();
        let alias = dir.path().join("PRINT.wav");
        if alias.exists() {
            send(&score, &alias, b"second", false).unwrap();
            send(&score, &wav, b"third", false).unwrap();
            assert_eq!(fs::read(alias).unwrap(), b"third");
        }
    }

    #[test]
    fn delivery_store_proof_binds_content_path_and_inode() {
        let (dir, score, wav) = fixture();
        let other = dir.path().join("copy.wav");
        send(&score, &wav, b"one", false).unwrap();
        send(&score, &wav, b"two", false).unwrap();
        fs::copy(&wav, &other).unwrap();
        assert!(Delivery::check(&score, &other, false).is_err());
        fs::copy(receipt(&wav), receipt(&other)).unwrap();
        assert!(Delivery::check(&score, &other, true).is_err());
        assert!(Delivery::check(&receipt(&wav), &wav, true).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"two");

        // Same bytes in a different inode cannot inherit ownership.
        fs::rename(&other, &wav).unwrap();
        assert!(Delivery::check(&score, &wav, false).is_err());
        send(&score, &wav, b"three", true).unwrap();
        fs::write(&wav, b"edit!").unwrap();
        assert!(Delivery::check(&score, &wav, false).is_err());
        send(&score, &wav, b"four", true).unwrap();
        send(&score, &wav, b"five", false).unwrap();
        assert_eq!(fs::read(wav).unwrap(), b"five");
    }

    #[test]
    fn delivery_store_matching_metadata_alone_does_not_prove_ownership() {
        let (_dir, score, wav) = fixture();
        send(&score, &wav, b"one", false).unwrap();
        let path = receipt(&wav);
        let mut proof: Receipt = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        proof.digest = digest(b"other content");
        fs::write(&path, serde_json::to_vec(&proof).unwrap()).unwrap();
        assert!(Delivery::check(&score, &wav, false).is_err());
        send(&score, &wav, b"claim explicitly", true).unwrap();
    }

    #[test]
    fn delivery_store_refuses_links_score_and_sidecars_even_explicitly() {
        let (dir, score, wav) = fixture();
        let alias = dir.path().join("parent-alias");
        symlink(dir.path(), &alias).unwrap();
        assert!(Delivery::check(&score, &alias.join("score.json"), true).is_err());
        assert!(Delivery::check(&score, &score, true).is_err());
        symlink(&score, &wav).unwrap();
        assert!(Delivery::check(&score, &wav, true).is_err());
        fs::remove_file(&wav).unwrap();
        fs::hard_link(&score, &wav).unwrap();
        assert!(Delivery::check(&score, &wav, true).is_err());
        fs::remove_file(&wav).unwrap();
        fs::create_dir(&wav).unwrap();
        assert!(Delivery::check(&score, &wav, true).is_err());
        fs::remove_dir(&wav).unwrap();
        fs::write(sidecar(dir.path(), &wav, REDO), b"history").unwrap();
        assert!(Delivery::check(&score, &wav, true).is_err());
        assert!(Delivery::check(&score, &receipt(&wav), true).is_err());
        assert_eq!(fs::read(score).unwrap(), b"score");
        assert!(!wav.exists());
    }

    #[test]
    fn delivery_store_refuses_foreign_receipt_and_late_receipt_collision() {
        let (_dir, score, wav) = fixture();
        let proof = receipt(&wav);
        let delivery = Delivery::check(&score, &wav, true).unwrap();
        fs::write(&proof, b"unrelated receipt").unwrap();
        assert!(delivery.publish(b"new").is_err());
        assert!(Delivery::check(&score, &wav, true).is_err());
        assert_eq!(fs::read(&proof).unwrap(), b"unrelated receipt");
        assert!(!wav.exists());
    }

    #[test]
    fn delivery_store_refuses_swapped_paths_even_when_overwriting() {
        let (dir, score, wav) = fixture();
        fs::write(&wav, b"old").unwrap();
        let delivery = Delivery::check(&score, &wav, true).unwrap();
        let old = dir.path().join("old.wav");
        fs::rename(&wav, &old).unwrap();
        fs::write(&wav, b"new foreign").unwrap();
        assert!(delivery.publish(b"ours").unwrap_err().contains("changed"));
        assert_eq!(fs::read(&wav).unwrap(), b"new foreign");
        assert_eq!(fs::read(old).unwrap(), b"old");

        let delivery = Delivery::check(&score, &wav, true).unwrap();
        fs::rename(&score, dir.path().join("old-score.json")).unwrap();
        fs::write(&score, b"new score").unwrap();
        assert!(delivery.publish(b"ours").unwrap_err().contains("changed"));
        assert_eq!(fs::read(&wav).unwrap(), b"new foreign");
    }

    #[test]
    fn delivery_store_refuses_redirected_output_parent() {
        let (dir, score, _) = fixture();
        let first = dir.path().join("first");
        let next = dir.path().join("next");
        let alias = dir.path().join("alias");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&next).unwrap();
        symlink(&first, &alias).unwrap();
        let delivery = Delivery::check(&score, &alias.join("print.wav"), false).unwrap();
        assert_eq!(
            delivery.path,
            first.canonicalize().unwrap().join("print.wav")
        );
        fs::remove_file(&alias).unwrap();
        symlink(&next, &alias).unwrap();
        assert!(delivery.publish(b"ours").unwrap_err().contains("changed"));
        assert!(!first.join("print.wav").exists());
        assert!(!next.join("print.wav").exists());
    }

    #[test]
    fn delivery_store_only_one_stale_preflight_can_win() {
        let (_dir, score, wav) = fixture();
        let first = Delivery::check(&score, &wav, true).unwrap();
        let second = Delivery::check(&score, &wav, true).unwrap();
        first.publish(b"first writer").unwrap();
        assert!(second.publish(b"second writer").is_err());
        assert_eq!(fs::read(&wav).unwrap(), b"first writer");
        send(&score, &wav, b"owned", false).unwrap();
    }

    #[test]
    fn delivery_store_failed_provenance_leaves_wav_unowned() {
        for prior in [false, true] {
            let (_dir, score, wav) = fixture();
            let proof = receipt(&wav);
            if prior {
                send(&score, &wav, b"same bytes", false).unwrap();
            }
            let old_receipt = fs::read(&proof).ok();
            FAIL_RECEIPT.set(true);
            let error = send(&score, &wav, b"same bytes", false).unwrap_err();
            assert!(error.contains("output was published"), "{error}");
            assert!(
                error.contains("injected receipt publication failure"),
                "{error}"
            );
            assert_eq!(fs::read(&wav).unwrap(), b"same bytes");
            assert_eq!(fs::read(&proof).ok(), old_receipt);
            assert!(Delivery::check(&score, &wav, false).is_err());
            send(&score, &wav, b"recovered", true).unwrap();
            send(&score, &wav, b"owned again", false).unwrap();
        }
    }
}
