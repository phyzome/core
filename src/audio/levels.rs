//! Isolated layer peaks, before sidechain ducking, common trim and PCM rounding.
use super::{RATE, Stems, grid};
use crate::store;
use serde_json::{Value, json};
use std::{io::Write, path::Path};

fn db(amplitude: f64) -> Value {
    if amplitude == 0. {
        json!("silence")
    } else {
        json!(20. * amplitude.log10())
    }
}

pub(crate) fn levels(path: &Path) -> Result<Value, String> {
    // Resolve and verify media even for warm hits. Bind the revision to
    // these same bytes, not a second read after a concurrent edit.
    let (bytes, project) = store::version(path, store::CURRENT)?;
    let source = path.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source])?;
    let (beat, frames) = grid(&project);
    let project = project.scheduled();
    let mut layers = Vec::new();
    for layer in &project.layers {
        let peaks = if layer.voice == "group" {
            super::group_outline(&project, &mut cache, layer, frames, beat)
        } else {
            cache.outline(layer, frames, beat, project.seed)
        }
        .map_err(|e| e.to_string())?;
        let mut outline = Vec::with_capacity(peaks.len());
        for (i, [left, right]) in peaks.into_iter().enumerate() {
            let start = i * RATE;
            let len = RATE.min(frames - start);
            let peak = f64::from(left.max(right));
            outline.push(json!({
                "start_frame":start,"start_seconds":i,
                "frames":len,"seconds":len as f64 / RATE as f64,
                "peak":peak,"peak_dbfs":db(peak)
            }));
        }
        layers.push(
            json!({"id":layer.id,"gain":layer.gain,"gain_db":db(layer.gain),
            "mute":layer.mute,"outline":outline}),
        );
    }
    if let Some(line) = cache.finish() {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    Ok(
        json!({"levels_version":1,"revision":store::revision(&bytes),
        "sample_rate":RATE,"duration_frames":frames,"duration_seconds":frames as f64 / RATE as f64,
        "layers":layers}),
    )
}
