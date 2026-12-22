//! `cues FILE [JSON]`: where everything in a score falls, in beats, seconds
//! and 48 kHz sample frames, with exactly the renderer's rounding. Read only.
use super::{Grid, RATE, audible, frame_seconds};
use crate::{
    model::{Object, Project},
    store,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const MAX_REQUEST: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    beats_per_bar: u32,
    #[serde(default, deserialize_with = "crate::model::present")]
    export: Option<Object<Export>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    #[serde(default)]
    seek_frame: u32,
    #[serde(default)]
    offset_frames: i32,
}

pub(crate) fn catalog() -> Value {
    json!({
        "usage": ["cues FILE", "cues FILE JSON"],
        "request": "omit for 4/4, or supply beats_per_bar (1..16) and optionally export: {seek_frame, offset_frames} (both default 0)",
        "export": "Ordered note starts and clip spans for this revision; frame = absolute frame minus seek plus signed offset. Crossing clips resume; earlier note starts are skipped. See guide delivery.",
        "reports": "tempo and frames per beat; score and print length; sections; every bar and beat; every note start per layer with index, key, vel, len and end. Positions in score beats (from 0), seconds and frames",
        "frames": "Round absolute elapsed frames, halves away from zero. At constant tempo: round(beat × 60 × 48000 / bpm). With tempo_map integrate frames per beat; bpm and frames_per_beat describe the base rate. Seconds are frame / 48000",
        "read_only": true
    })
}

pub(crate) fn cues(file: &Path, input: Option<&str>) -> Result<Value, String> {
    let request = match input {
        None => Request {
            beats_per_bar: 4,
            export: None,
        },
        Some(input) => {
            if input.len() > MAX_REQUEST {
                return Err(format!("cues request exceeds {MAX_REQUEST} bytes"));
            }
            let Object(r) = serde_json::from_str::<Object<Request>>(input).map_err(|e| {
                format!(
                    "invalid cues request: {}",
                    crate::schema::explain("cues", input, &e)
                )
            })?;
            if !(1..=super::MAX_BEATS_PER_BAR).contains(&r.beats_per_bar) {
                return Err(format!(
                    "invalid cues request: beats_per_bar must be in 1..={}, got {}",
                    super::MAX_BEATS_PER_BAR,
                    r.beats_per_bar
                ));
            }
            r
        }
    };
    // Bind events to the very bytes parsed, even if the file is replaced.
    let (bytes, project) = store::version(file, store::CURRENT)?;
    let Some(Object(export)) = request.export else {
        return Ok(sheet(&project, request.beats_per_bar));
    };
    if export.seek_frame as usize > crate::audio::grid(&project).1 {
        return Err("cues: seek_frame exceeds print length".into());
    }
    let mut result = sheet(&project, request.beats_per_bar);
    result["export"] = json!({
        "version": 1, "revision": store::revision(&bytes),
        "seek_frame": export.seek_frame, "offset_frames": export.offset_frames,
        "events": export.events(&project)
    });
    Ok(result)
}

impl Export {
    fn events(&self, project: &Project) -> Vec<Value> {
        let clock = project.clock();
        let seek = self.seek_frame as usize;
        let output = |f: usize| (f - seek) as i64 + i64::from(self.offset_frames);
        let mut events = Vec::new();
        for (order, layer) in project.layers.iter().enumerate() {
            for (index, note) in layer.notes.iter().enumerate() {
                let start = clock.frame(note.beat);
                if start < seek {
                    continue;
                }
                let end = clock.frame(note.beat + note.len);
                let event = json!({
                    "kind":"note", "layer":layer.id, "index":index,
                    "key":note.key, "vel":note.vel, "absolute_frame":start,
                    "frame":output(start), "end_frame":output(end)
                });
                events.push(((start, order, index), event));
            }
            for (index, clip) in layer.clips.iter().enumerate() {
                let (start, _, _, len) = clip.timed_bounds(clock);
                let end = start + len;
                if end <= seek {
                    continue;
                }
                let resume = start.max(seek);
                let event = json!({
                    "kind":"clip", "layer":layer.id, "index":index,
                    "absolute_frame":start, "trim_frames":resume - start,
                    "frame":output(resume), "end_frame":output(end)
                });
                events.push(((resume, order, index), event));
            }
        }
        events.sort_by_key(|(key, _)| *key);
        events.into_iter().map(|(_, event)| event).collect()
    }
}

/// The cue sheet of a validated project.
pub(crate) fn sheet(project: &Project, beats_per_bar: u32) -> Value {
    let grid = Grid::for_score(project, 1, beats_per_bar);
    let fpb = grid.fpb;
    let score = grid.frame(project.beats);
    let tail = crate::audio::tail_seconds(project);
    let print = score + tail * RATE as usize;
    let at = |beat: f64| {
        let f = grid.frame(beat);
        let (bar, in_bar) = grid.bar_beat(beat);
        let mut position = json!({"beat": beat, "bar": bar, "beat_in_bar": in_bar, "frame": f, "seconds": frame_seconds(f)});
        if let Some(video) = &project.video {
            let elapsed_ms = f as u64 * 1000 / RATE as u64;
            position["video_ms"] = json!(video.seek_ms(elapsed_ms));
        }
        position
    };
    let sections: Vec<Value> = project
        .memory
        .iter()
        .flat_map(|m| &m.sections)
        .map(|s| json!({"id": s.id, "start": at(s.start), "end": at(s.end)}))
        .collect();
    // Whole beats inside the score: 0 <= beat < beats.
    let beats: Vec<Value> = (0..)
        .map(f64::from)
        .take_while(|b| *b < project.beats)
        .map(at)
        .collect();
    let bars: Vec<Value> = beats
        .iter()
        .filter(|b| b["beat_in_bar"] == 1.)
        .cloned()
        .collect();
    let layers: Vec<Value> = project
        .layers
        .iter()
        .map(|layer| {
            let mut notes: Vec<(usize, usize)> = layer
                .notes
                .iter()
                .enumerate()
                .map(|(i, n)| (grid.frame(n.beat), i))
                .collect();
            notes.sort_unstable();
            let notes: Vec<Value> = notes
                .into_iter()
                .map(|(start, i)| {
                    let n = layer.notes[i];
                    let end = grid.frame(n.beat + n.len);
                    let mut v = at(n.beat);
                    v["index"] = json!(i);
                    v["key"] = json!(n.key);
                    v["vel"] = json!(n.vel);
                    v["len"] = json!(n.len);
                    v["frame"] = json!(start);
                    v["end_frame"] = json!(end);
                    v["end_seconds"] = json!(frame_seconds(end));
                    v
                })
                .collect();
            json!({"id": layer.id, "voice": layer.voice, "audible": audible(project, layer, fpb), "notes": notes})
        })
        .collect();
    let mut sheet = json!({
        "ok": true,
        "command": "cues",
        "rate": RATE as usize,
        "bpm": project.bpm,
        "frames_per_beat": fpb,
        "beats_per_bar": beats_per_bar,
        "score": {"beats": project.beats, "frames": score, "seconds": frame_seconds(score)},
        "print": {"frames": print, "seconds": frame_seconds(print), "tail_seconds": tail},
        "sections": sections,
        "bars": bars,
        "beats": beats,
        "layers": layers,
    });
    if let Some(video) = &project.video {
        sheet["video"] = json!(video);
    }
    if grid.variable() {
        sheet["tempo_map"] = json!(project.tempo_map);
    }
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Request>("cues", "", json!({}));
        crate::schema::check::assert_fields::<Export>("cues", "/properties/export", json!({}));
    }

    #[test]
    fn the_sheet_uses_the_renderers_frames() {
        let mut p = crate::testing::ensemble();
        p.bpm = 113.7;
        p.beats = 10.5;
        p.layers[1].notes[0].beat = 2.0371;
        p.layers[2].mute = true;
        let fpb: f64 = 60. * 48_000. / 113.7;
        let s = sheet(&p, 3);
        assert_eq!(s["frames_per_beat"], fpb);
        assert_eq!(s["score"]["frames"], (10.5 * fpb).round() as usize);
        assert_eq!(
            s["print"]["frames"],
            (10.5 * fpb).round() as usize + 192_000
        );
        assert_eq!(s["beats"].as_array().unwrap().len(), 11);
        let bars: Vec<f64> = s["bars"]
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["beat"].as_f64().unwrap())
            .collect();
        assert_eq!(bars, [0., 3., 6., 9.]);
        assert_eq!(s["beats"][4]["bar"], 2);
        assert_eq!(s["beats"][4]["beat_in_bar"], 2.);
        let layer = &s["layers"][1];
        assert_eq!(layer["id"], p.layers[1].id);
        let note = layer["notes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["index"] == 0)
            .unwrap();
        let start = (2.0371 * fpb).round() as usize;
        assert_eq!(note["frame"], start);
        assert_eq!(note["seconds"], start as f64 / 48_000.);
        assert_eq!(note["key"], p.layers[1].notes[0].key);
        assert_eq!(s["layers"][2]["audible"], false);
        // Sorted by start frame.
        for l in s["layers"].as_array().unwrap() {
            let frames: Vec<u64> = l["notes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["frame"].as_u64().unwrap())
                .collect();
            assert!(frames.is_sorted());
        }
    }
}
