//! Spawn the binary without touching the user's stem cache.
use std::{path::Path, process::Command};

/// Every spawned binary gets a private cache below the test's own temporary
/// directory and none of the caller's cache settings.
#[allow(dead_code)]
pub fn phyzome(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_phyzome"));
    cmd.current_dir(dir)
        .env("PHYZOME_CACHE_DIR", dir.join(".phyzome-cache"));
    for var in [
        "PHYZOME_CACHE",
        "PHYZOME_CACHE_LOG",
        "PHYZOME_CACHE_MAX_BYTES",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

/// A test score in `tests/scores/` (its README says what each is for).
#[allow(dead_code)]
pub fn score_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scores")
        .join(format!("{name}.json"))
}

/// A test score as a project value, exactly as its file holds it.
#[allow(dead_code)]
pub fn project(name: &str) -> phyzome::model::Project {
    serde_json::from_slice(&std::fs::read(score_path(name)).unwrap()).unwrap()
}

/// A saved file's bytes without the line that says which version saved it: the
/// test scores are files from before there was one.
#[allow(dead_code)]
pub fn without_record(bytes: &[u8]) -> Vec<u8> {
    let line = concat!("  \"saved_by\": \"", env!("CARGO_PKG_VERSION"), "\",\n");
    let text = std::str::from_utf8(bytes).unwrap();
    assert_eq!(text.matches(line).count(), 1, "one record of the version");
    text.replacen(line, "", 1).into_bytes()
}

/// Copy a test score into `dir` as `file`, as a new project file.
#[allow(dead_code)]
pub fn copy_score(dir: &Path, name: &str, file: &str) {
    std::fs::copy(score_path(name), dir.join(file)).unwrap();
}

/// Lock contention from another test's briefly-shared child (see the
/// comment at the call site) is retried; a lock that is never released
/// would otherwise hang the test instead of failing it.
#[allow(dead_code)]
pub const LOCK_RETRIES: u32 = 200;

/// Retries `call` while it answers with "cannot lock output parent", up to
/// `LOCK_RETRIES` times, then panics naming the lock and the try count
/// instead of retrying forever.
#[allow(dead_code)]
pub fn retry_while_locked<T>(
    mut call: impl FnMut() -> Result<T, phyzome::cli::Failure>,
) -> Result<T, phyzome::cli::Failure> {
    for try_ in 1..=LOCK_RETRIES {
        match call() {
            Err(e) if e.error.starts_with("cannot lock output parent") => {
                if try_ == LOCK_RETRIES {
                    panic!("cannot lock output parent: still locked after {LOCK_RETRIES} tries");
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            other => return other,
        }
    }
    unreachable!()
}
