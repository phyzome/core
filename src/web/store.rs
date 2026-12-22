//! The browser build has no files: a score arrives as text. This stands in for
//! `src/store.rs` where shared code names it.
use crate::model::Project;
use std::path::Path;

pub(crate) use crate::score::{PROJECT_LIMIT, parse, serialize};
pub(crate) const CURRENT: &str = "@current";
pub(crate) const SUMMARY_VERSION: u32 = 1;
const NONE: &str = "this build has no file system";

pub(crate) fn version(_: &Path, _: &str) -> Result<(Vec<u8>, Project), String> {
    Err(NONE.into())
}

pub(crate) fn check_new(_: &Path) -> Result<(), String> {
    Err(NONE.into())
}

pub(crate) fn create(_: &Path, _: &[u8]) -> Result<(), String> {
    Err(NONE.into())
}

pub(crate) fn revision(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}
