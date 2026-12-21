//! What `json_arg` (`src/cli.rs`) says when it refuses an argument: the
//! real per-position bound named in an oversize message, and `audio snap`'s
//! stated exception; a long `@PATH` clipped so its file name survives; and
//! a dangling link, a directory and a live link each named for what they
//! are.
mod common;

use common::phyzome;
use serde_json::Value;
use std::{fs, os::unix::fs::symlink, path::Path};

const PIECE: &str = r#"{"title":"t","bpm":120,"bars":1,"layers":[{"id":"pad","voice":"poly"}]}"#;

fn new_project(dir: &Path) {
    let out = phyzome(dir)
        .args(["new", "p.json", PIECE])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Runs `args`, asserts it was refused (exit 1, a JSON error object, no
/// `usage` key since this is a content refusal, not a command-line one),
/// and returns the error text.
fn refused(dir: &Path, args: &[&str]) -> String {
    let out = phyzome(dir).args(args).output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(1),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(out.stdout.is_empty(), "{args:?}: wrote to stdout");
    let v: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(v["ok"], false, "{args:?}");
    assert!(v.get("usage").is_none(), "{args:?}: has a usage key");
    v["error"].as_str().unwrap().to_string()
}

/// `edit` and `diff` share one real bound, `edit::MAX_INPUT` (128
/// KiB, 131072 bytes); the message must name that, not 131073 (one byte
/// over it — the point at which `json_arg`'s own, unmoved read threshold
/// decides this is its message to print, not the number to print in it).
#[test]
fn edit_and_diff_name_their_own_131072_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    for args in [
        &["edit", "p.json", "@big.json"][..],
        &["diff", "p.json", "@big.json"][..],
    ] {
        let message = refused(dir, args);
        assert_eq!(
            message, "big.json: exceeds the 131072-byte bound for a JSON argument",
            "{args:?}"
        );
    }
}

/// `suggest`'s real bound is 4096 bytes, 32 times smaller than the 131073
/// every position's message named before.
#[test]
fn suggest_names_its_own_4096_byte_bound_not_131073() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["suggest", "p.json", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 4096-byte bound for a JSON argument"
    );
}

/// `preview`'s real bound (measured from `phyzome schema`'s own
/// `limits.request_bytes.preview`, 65536) is read at run time through
/// `schema_request_bound`, which panics if that key ever goes missing or
/// is renamed — unlike `suggest` above, this position had no test at all,
/// so nothing would catch that. An oversize argument is refused before
/// `preview` ever opens FILE or OUT.wav, so neither needs to exist for
/// this to be the error (confirmed by reading `dispatch`'s `preview` arm
/// in `src/cli.rs`, not assumed); `new_project` is still called so the
/// invocation matches what a real one looks like.
#[test]
fn preview_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["preview", "p.json", "out.wav", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `audition`'s real bound, measured and read the same way as
/// `preview`'s, through the same `schema_request_bound` helper and so the
/// same unguarded panic risk if its key ever disappeared.
#[test]
fn audition_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["audition", "p.json", "out.wav", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `take FILE mix`'s real bound, the fourth and last position
/// that reads its bound through `schema_request_bound` rather than a
/// constant named directly in `cli.rs`.
#[test]
fn take_mix_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["take", "p.json", "mix", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `new`'s bound is named directly from `new::MAX_REQUEST`
/// rather than through `schema_request_bound`, and so far had no test
/// either. The oversize argument is refused before `new::run` ever looks
/// at whether FILE already exists (confirmed by reading `dispatch`'s `new`
/// arm), so FILE does not need to exist here — and should not, since
/// `new` is the command that creates it.
#[test]
fn new_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["new", "p.json", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `cues`'s bound is named directly from
/// `timing::MAX_CUES_REQUEST`, and so far had no test either.
#[test]
fn cues_names_its_own_4096_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["cues", "p.json", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 4096-byte bound for a JSON argument"
    );
}

/// `recipes` has two published request-byte bounds (`phyzome schema`'s
/// `limits.request_bytes.recipes` and its `recipes_with_points`); the lower
/// one is only checked once a query without a `points` field has already
/// parsed as JSON, so an oversize, unparsed argument can never be refused
/// against it. The higher one is checked first, unconditionally, before any
/// parsing is attempted (confirmed by reading `recipes::list`), and is the
/// one this message names.
#[test]
fn recipes_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["recipes", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `fit` takes a request alone or a project ahead of it; both arms in
/// `dispatch` read the same bound and are refused the same way, confirmed
/// by reading both rather than assumed.
#[test]
fn fit_names_its_own_65536_byte_bound_with_or_without_a_project() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    for args in [
        &["fit", "@big.json"][..],
        &["fit", "p.json", "@big.json"][..],
    ] {
        let message = refused(dir, args);
        assert_eq!(
            message, "big.json: exceeds the 65536-byte bound for a JSON argument",
            "{args:?}"
        );
    }
}

/// `deliver` shares `fit`'s bound. The oversize argument is refused before
/// FILE or OUT.wav is opened, confirmed by reading `dispatch`'s `deliver`
/// arm, so neither needs to exist here.
#[test]
fn deliver_names_its_own_65536_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["deliver", "p.json", "out.wav", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds the 65536-byte bound for a JSON argument"
    );
}

/// `diff FILE JSON --revision` is matched ahead of the general dispatch
/// table but shares `edit` and plain `diff`'s 131072-byte bound; it needs
/// its own coverage since it is its own arm, not inherited from theirs.
#[test]
fn diff_with_revision_names_its_own_131072_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["diff", "p.json", "@big.json", "--revision"]);
    assert_eq!(
        message,
        "big.json: exceeds the 131072-byte bound for a JSON argument"
    );
}

/// `edit FILE JSON --if-match HASH` shares the same bound. The oversize
/// argument is refused before HASH is ever looked at, confirmed by reading
/// this arm in `dispatch`, so any well-formed hash does here.
#[test]
fn edit_with_if_match_names_its_own_131072_byte_bound() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(
        dir,
        &["edit", "p.json", "@big.json", "--if-match", &"0".repeat(64)],
    );
    assert_eq!(
        message,
        "big.json: exceeds the 131072-byte bound for a JSON argument"
    );
}

/// The read threshold itself has not moved: a 131073-byte input (one byte
/// over `edit::MAX_INPUT`, `json_arg`'s deliberate read limit) is still
/// read in full and still reaches `edit`'s own, smaller check, with
/// `edit`'s own message — not this fix's message. If the threshold had
/// been lowered to a position's real bound instead, this input would have
/// been refused by `json_arg` before ever reaching `edit`.
#[test]
fn a_131073_byte_input_still_reaches_edits_own_message_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(dir.join("at.json"), " ".repeat(128 * 1024 + 1)).unwrap();
    let message = refused(dir, &["edit", "p.json", "@at.json"]);
    assert_eq!(
        message,
        "edit exceeds 128 KiB (131072 bytes), got 131073 bytes"
    );
}

/// A long `@PATH` is clipped so the identifying end — the file name —
/// survives, rather than the 64 characters of parent directories that
/// identify nothing and were kept before.
#[test]
fn a_long_at_path_keeps_its_file_name_not_its_parents() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    let padding = "a".repeat(150);
    fs::create_dir(dir.join(&padding)).unwrap();
    let marker = "TAILMARKER.json";
    let path = dir.join(&padding).join(marker);
    let arg = format!("@{}", path.display());
    let message = refused(dir, &["edit", "p.json", &arg]);
    assert!(
        message.starts_with('…'),
        "{message:?}: does not start with the ellipsis, so the clip kept the \
         path's start (its parent directories) rather than its end"
    );
    assert!(
        message.contains(marker),
        "{message:?}: lost the file name {marker:?}"
    );
    assert!(message.ends_with(": no such file"), "{message:?}");
}

/// A dangling link is a missing file, and should say so — the same
/// message as a path that never existed.
#[test]
fn a_dangling_symlink_says_no_such_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    symlink(dir.join("missing-target"), dir.join("dangle.json")).unwrap();
    let message = refused(dir, &["edit", "p.json", "@dangle.json"]);
    assert_eq!(message, "dangle.json: no such file");
}

/// A directory names itself, rather than the generic "regular file"
/// refusal that used to also cover a symbolic link.
#[test]
fn a_directory_says_it_is_a_directory() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::create_dir(dir.join("somedir")).unwrap();
    let message = refused(dir, &["edit", "p.json", "@somedir"]);
    assert_eq!(message, "somedir: is a directory");
}

/// A live symbolic link is still refused on purpose, but is now
/// named as a link, not as "not a regular file" (true of a directory too,
/// and naming neither). A file with more than one hard link keeps its old
/// message, which was already accurate, and is still refused.
#[test]
fn a_live_symlink_and_a_two_link_file_are_still_refused_and_now_named() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    new_project(dir);
    fs::write(
        dir.join("real.json"),
        r#"{"op":"set","layer":"pad","param":"tone","value":0.3}"#,
    )
    .unwrap();

    symlink(dir.join("real.json"), dir.join("link.json")).unwrap();
    let message = refused(dir, &["edit", "p.json", "@link.json"]);
    assert_eq!(message, "link.json: is a symbolic link");

    fs::hard_link(dir.join("real.json"), dir.join("hardlinked.json")).unwrap();
    let message = refused(dir, &["edit", "p.json", "@hardlinked.json"]);
    assert_eq!(
        message,
        "hardlinked.json: expected a regular file with one link"
    );
}

/// `audio snap` has no bound of its own. A request passed directly
/// as an argument is still accepted at any size (0.7.0 adds no refusal
/// 0.6.1 did not have), while `@file` and `-` still carry `json_arg`'s own
/// reading limit — named honestly as that reading limit, not as this
/// position's own bound, which does not exist.
#[test]
fn audio_snap_states_its_exception_and_adds_no_size_refusal() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();

    let padded = format!(
        "{}{{\"root\":0,\"scale\":\"major\"}}",
        " ".repeat(300 * 1024)
    );
    // Called in-process, as `tests/batch_errors.rs` and `tests/revision.rs`
    // do for their oversized arguments: Linux refuses a single argument of
    // 128 KiB or more before a child process starts, so a child could never
    // be handed this request there.
    let missing = dir.join("missing.wav").into_os_string();
    let args = [
        std::ffi::OsString::from("audio"),
        std::ffi::OsString::from("snap"),
        missing,
        std::ffi::OsString::from(&padded),
    ];
    let message = match phyzome::cli::run(args.into_iter()) {
        Err(e) => e.error,
        Ok(_) => panic!("`audio snap` accepted a file that does not exist"),
    };
    assert!(
        !message.to_lowercase().contains("byte"),
        "{message:?}: a size refusal was added to `audio snap` as a plain argument"
    );

    fs::write(dir.join("big.json"), " ".repeat(128 * 1024 + 2)).unwrap();
    let message = refused(dir, &["audio", "snap", "missing.wav", "@big.json"]);
    assert_eq!(
        message,
        "big.json: exceeds 131073 bytes, the limit for reading a JSON argument from @file or -"
    );
}
