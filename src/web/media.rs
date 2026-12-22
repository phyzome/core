//! Recordings live beside a project file, so the browser build has none.
use crate::model::Project;
use std::path::Path;

/// The same limit `schema` reports for the command line.
pub(crate) const PROJECT_AUDIO: usize = 1 << 30;

pub(crate) fn resolve(_: &Path, project: &mut Project) -> Result<(), String> {
    if project.layers.iter().all(|l| l.clips.is_empty()) {
        Ok(())
    } else {
        Err("this build cannot open recordings".into())
    }
}
