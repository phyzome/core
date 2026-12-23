//! A score as text: the checks every reader and writer of a project shares,
//! with or without a file system.
use crate::model::Project;

pub(crate) const PROJECT_LIMIT: usize = 4 << 20;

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

/// The file's bytes, with the running version as the one that saved it.
pub fn serialize(project: &Project) -> Result<Vec<u8>, String> {
    project.validate()?;
    let mut project = project.clone();
    project.saved_by = Some(env!("CARGO_PKG_VERSION").into());
    let mut data = serde_json::to_vec_pretty(&project).map_err(|e| e.to_string())?;
    data.push(b'\n');
    if data.len() > PROJECT_LIMIT {
        return Err(
            "project exceeds 4 MiB, which a song near several limits at once can reach; use fewer notes, clips or lane points, or round them to fewer decimals"
                .into(),
        );
    }
    Ok(data)
}
