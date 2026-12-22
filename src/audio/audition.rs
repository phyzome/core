//! `audition FILE OUT.wav JSON`: any beat range of the print, with optional
//! solo and mute, built from cached stems. Not an approximation: with every
//! layer it is the same bytes as those frames of `render`'s `mix.wav`, and with
//! solo or mute the integer sum of those frames of the same stems.
//!
//! With `compare`, one WAV holds version A, a gap of digital silence, then
//! version B over the same beats, the louder one turned down to match.
use super::{Excerpt, RATE, Stems, grid, print_range, write_wav};
use crate::{
    loudness::{self, Reading},
    model::{self, Project},
    render, store,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Write,
    ops::Range,
    path::Path,
};

/// Compared with `schema audition` by this module's tests.
const MAX_REQUEST: usize = 64 << 10;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default)]
    start: f64,
    /// Omitted: to the end of the print, including the fixed 4 s tail.
    #[serde(default, deserialize_with = "model::present")]
    end: Option<f64>,
    #[serde(default, deserialize_with = "model::present")]
    solo: Option<Vec<String>>,
    #[serde(default)]
    mute: Vec<String>,
    /// Two versions, each a take of FILE or `@current`: an A/B audition.
    #[serde(default, deserialize_with = "model::present")]
    compare: Option<Vec<String>>,
    #[serde(default, deserialize_with = "model::present")]
    aligned: Option<bool>,
    /// A/B only: bring the louder version down to the quieter (default true).
    #[serde(default, rename = "match", deserialize_with = "model::present")]
    matched: Option<bool>,
    /// A/B only: digital silence between A and B, in seconds.
    #[serde(default, deserialize_with = "model::present")]
    gap_seconds: Option<f64>,
}

/// Long enough to hear the boundary as a boundary, short enough not to
/// forget A. The caller may choose 0 to 5 s.
const GAP_SECONDS: f64 = 0.5;
const MAX_GAP_SECONDS: f64 = 5.;
/// The matched halves must end up this close, by the core meter.
const MATCH_LU: f64 = 0.1;

/// A checked request: frames of the print, and the layers to sum.
#[derive(Debug, PartialEq)]
struct Plan {
    frames: Range<usize>,
    selection: Vec<bool>,
}

impl Request {
    fn plan(&self, project: &Project) -> Result<Plan, String> {
        let (_, total) = grid(project);
        let beats = project.beats;
        let end_ok = self
            .end
            .is_none_or(|end| end.is_finite() && self.start < end && end <= beats);
        if !(self.start.is_finite() && 0. <= self.start && self.start <= beats && end_ok) {
            return Err(format!(
                "expected 0 <= start < end <= {beats} (the score's length in beats); \
                 omit end to run to the end of the print, including the 4 s tail"
            ));
        }
        // Exactly the renderer's rounding of a beat position to a frame.
        let frame = |at: f64| project.clock().frame(at);
        let frames = frame(self.start)..self.end.map_or(total, frame);
        if frames.is_empty() {
            return Err("the range is shorter than one frame".into());
        }
        let ids: Vec<&str> = project.layers.iter().map(|l| l.id.as_str()).collect();
        let solo = self
            .solo
            .as_deref()
            .map(|s| layers(&ids, s, "solo"))
            .transpose()?;
        let mute = layers(&ids, &self.mute, "mute")?;
        if let Some(id) = solo.iter().flatten().find(|id| mute.contains(*id)) {
            return Err(format!("layer {id} is in both solo and mute"));
        }
        let selection: Vec<bool> = ids
            .iter()
            .map(|id| solo.as_ref().is_none_or(|s| s.contains(id)) && !mute.contains(id))
            .collect();
        // A layer in a group has no stem of its own to add or leave out.
        let inside = |id: &str| {
            project
                .layers
                .iter()
                .find(|l| l.id == id && l.group.is_some())
        };
        if let Some(l) = solo.iter().flatten().chain(&mute).find_map(|id| inside(id)) {
            let group = l.group.as_deref().unwrap_or_default();
            return Err(format!(
                "layer {} is heard through its group; use {group} in solo or mute, or clear_group first",
                l.id
            ));
        }
        let heard = |(s, l): (&bool, &crate::model::Layer)| *s && l.group.is_none();
        if !selection.iter().zip(&project.layers).any(heard) {
            return Err("solo and mute leave no layer to hear".into());
        }
        Ok(Plan { frames, selection })
    }
}

/// The selected layers whose stems are added up: a layer in a group is heard
/// through the group's stem.
fn summed<'p>(project: &'p Project, selection: &[bool]) -> Vec<&'p str> {
    let layers = project.layers.iter().zip(selection);
    layers
        .filter(|(l, selected)| **selected && l.group.is_none())
        .map(|(l, _)| l.id.as_str())
        .collect()
}

/// The listed ids, each a layer of the score and listed once.
fn layers<'p>(ids: &[&'p str], list: &[String], name: &str) -> Result<BTreeSet<&'p str>, String> {
    let mut set = BTreeSet::new();
    for id in list {
        let Some(&known) = ids.iter().find(|known| **known == id) else {
            return Err(format!(
                "unknown layer {:?} in {name}; the layers are {}",
                crate::model::clip(id),
                ids.join(", ")
            ));
        };
        if !set.insert(known) {
            return Err(format!("layer {id} is listed twice in {name}"));
        }
    }
    Ok(set)
}

pub(crate) fn audition(file: &Path, out: &Path, input: &str) -> Result<Value, String> {
    if input.len() > MAX_REQUEST {
        return Err("audition request exceeds 64 KiB".into());
    }
    let model::Object(req) =
        serde_json::from_str::<model::Object<Request>>(input).map_err(|e| {
            format!(
                "invalid audition request: {}",
                crate::schema::explain("audition", input, &e)
            )
        })?;
    if req.aligned.is_some() && req.compare.is_none() {
        return Err("aligned requires compare".into());
    }
    if req.aligned == Some(true) {
        if req.gap_seconds.is_some() {
            return Err("gap_seconds cannot be used with aligned outputs".into());
        }
    } else if out.extension().and_then(|x| x.to_str()) != Some("wav") {
        return Err("choose a new .wav file for the audition".into());
    }
    if let Some(names) = &req.compare {
        return compare(file, out, &req, names);
    }
    if req.matched.is_some() || req.gap_seconds.is_some() {
        return Err("match and gap_seconds apply only to an A/B audition with compare".into());
    }
    single(file, out, &req, false)
}

pub(crate) fn prepare(file: &Path, out: &Path) -> Result<Value, String> {
    if out.extension().and_then(|x| x.to_str()) != Some("wav") {
        return Err("choose a new .wav file for transport".into());
    }
    single(file, out, &Request::default(), true)
}

fn single(file: &Path, out: &Path, req: &Request, transport: bool) -> Result<Value, String> {
    // Refuse a bad destination before any synthesis or cache write.
    let output = store::check_new(out)?;
    let (source_bytes, project) = store::version(file, store::CURRENT)?;
    let plan = req.plan(&project)?;
    let source = file.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source, &output])?;
    let excerpt = print_range(
        &project,
        &mut cache,
        &plan.selection,
        plan.frames.clone(),
        false,
    )
    .map_err(|e| format!("audition: {e}"))?;
    let sources = cache.sources();
    let cache_log = cache.finish();
    let mut bytes = Vec::with_capacity(44 + excerpt.words.len() * 6);
    write_wav(&mut bytes, &excerpt.words).map_err(|e| e.to_string())?;
    let position = if transport {
        Some(crate::transport::start(
            file,
            &source_bytes,
            &bytes,
            excerpt.words.len(),
        )?)
    } else {
        None
    };
    store::create_export(out, &bytes)?;
    // Only on success: an error response must stay the only line on stderr.
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    if let Some(position) = position {
        return Ok(position);
    }
    let (_, total) = grid(&project);
    let layers = summed(&project, &plan.selection);
    let frames = plan.frames.len();
    Ok(json!({
        "ok": true,
        "command": "audition",
        "source_version": store::CURRENT,
        "revision": store::revision(&source_bytes),
        "render_id": blake3::hash(&bytes).to_hex().as_str(),
        "start": req.start,
        "end": req.end,
        "start_frame": plan.frames.start,
        "end_frame": plan.frames.end,
        "frames": frames,
        "seconds": frames as f64 / RATE as f64,
        "print_frames": total,
        "includes_tail": plan.frames.end > project.clock().frame(project.beats),
        "common_trim_db": excerpt.common_trim_db,
        "layers": layers,
        // With solo or mute: each selected layer's sample peak over these
        // frames, so the loudest part of the selection can be named. Null
        // for the whole mix (its peak is the file's own).
        "layer_peaks_dbfs": excerpt.layer_peaks_dbfs(&project),
        "synthesized": sources["synthesized"],
        "reused": sources["reused"],
        "silent": sources["silent"],
    }))
}

/// One version of an A/B audition, before and after matching.
struct Half {
    name: String,
    revision: String,
    project: Project,
    plan: Plan,
    excerpt: Excerpt,
    sources: Value,
    before: Reading,
    gain: f64,
}

/// `audition FILE OUT.wav {"compare":[A,B],...}`: A, a gap, then B, over the
/// same beats of each. Every check runs before any synthesis.
fn compare(file: &Path, out: &Path, req: &Request, names: &[String]) -> Result<Value, String> {
    let [a, b] = names else {
        return Err(format!(
            "compare takes two versions, [A, B], each a take name or \"{}\"",
            store::CURRENT
        ));
    };
    if a == b {
        return Err(format!("compare two different versions, not {a} twice"));
    }
    let gap_seconds = req.gap_seconds.unwrap_or(GAP_SECONDS);
    if !(gap_seconds.is_finite() && (0. ..=MAX_GAP_SECONDS).contains(&gap_seconds)) {
        return Err(format!(
            "gap_seconds must be 0 to {MAX_GAP_SECONDS} (default {GAP_SECONDS})"
        ));
    }
    let gap = (gap_seconds * RATE as f64).round() as usize;
    let matching = req.matched.unwrap_or(true);
    let output = store::check_new(out)?;
    let mut versions = vec![];
    for name in [a, b] {
        let (bytes, project) = store::version(file, name)?;
        let plan = req.plan(&project).map_err(|e| format!("{name}: {e}"))?;
        versions.push((name, store::revision(&bytes), project, plan));
    }
    let source = file.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source, &output])?;
    let mut halves = vec![];
    for (name, revision, project, plan) in versions {
        let excerpt = print_range(
            &project,
            &mut cache,
            &plan.selection,
            plan.frames.clone(),
            false,
        )
        .map_err(|e| format!("audition of {name}: {e}"))?;
        let before = excerpt.loudness();
        halves.push(Half {
            name: name.clone(),
            revision,
            project,
            plan,
            sources: cache.take_sources(),
            excerpt,
            before,
            gain: 1.,
        });
    }
    let cache_log = cache.finish();
    if matching {
        match_levels(&mut halves)?;
    }
    let after: Vec<Reading> = halves.iter().map(|h| h.excerpt.loudness()).collect();
    let difference = |r: [&Reading; 2]| match (r[0].integrated_lufs, r[1].integrated_lufs) {
        (Some(x), Some(y)) => Some((x - y).abs()),
        _ => None,
    };
    let exact = halves.iter().all(|h| h.gain == 1.);
    let mut reports: Vec<Value> = halves
        .iter()
        .zip(&after)
        .map(|(h, after)| half_json(h, after, 0))
        .collect();
    let mut reply = json!({
        "ok": true,
        "command": "audition",
        "compare": [a, b],
        "start": req.start,
        "end": req.end,
        "match": matching,
        "print_exact": exact,
        "note": if exact {
            "both halves are print-exact: no gain was applied"
        } else {
            "matched: one half was turned down, so it is not print-exact; \"match\":false gives two print-exact halves"
        },
        "difference_lu_before": difference([&halves[0].before, &halves[1].before]),
        "difference_lu": difference([&after[0], &after[1]]),
    });
    let frames = if req.aligned == Some(true) {
        reply["aligned"] = json!(true);
        reply["sample_rate"] = json!(RATE);
        write_pair(&output, &mut halves, &mut reports)?
    } else {
        let (first, second) = (&halves[0], &halves[1]);
        let b_start = first.excerpt.words.len() + gap;
        let mut words = Vec::with_capacity(b_start + second.excerpt.words.len());
        words.extend_from_slice(&first.excerpt.words);
        words.resize(b_start, [0; 2]);
        words.extend_from_slice(&second.excerpt.words);
        let mut bytes = Vec::with_capacity(44 + words.len() * 6);
        write_wav(&mut bytes, &words).map_err(|e| e.to_string())?;
        store::create_export(out, &bytes)?;
        reports[1]["wav_start_frame"] = json!(b_start);
        reply["gap_frames"] = json!(gap);
        reply["gap_seconds"] = json!(gap as f64 / RATE as f64);
        reply["b_start_frame"] = json!(b_start);
        words.len()
    };
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    reply["frames"] = json!(frames);
    reply["seconds"] = json!(frames as f64 / RATE as f64);
    reply["versions"] = Value::Array(reports);
    Ok(reply)
}

/// Match and meter the actual excerpts, then pad only the shorter tail.
/// Stage both outputs together before publication.
fn write_pair(path: &Path, halves: &mut [Half], reports: &mut [Value]) -> Result<usize, String> {
    let out = store::Output::lock(path)?;
    out.fresh()?;
    let stage = tempfile::Builder::new()
        .prefix(store::STAGE)
        .tempdir_in(&out.parent)
        .map_err(|e| e.to_string())?;
    let frames = halves[0].plan.frames.len().max(halves[1].plan.frames.len());
    let mut files = BTreeMap::new();
    for ((half, report), file) in halves.iter_mut().zip(reports).zip(["A.wav", "B.wav"]) {
        let words = &mut half.excerpt.words;
        report["padding_frames"] = json!(frames - words.len());
        words.resize(frames, [0; 2]);
        let mut bytes = Vec::with_capacity(44 + frames * 6);
        write_wav(&mut bytes, words).map_err(|e| e.to_string())?;
        render::write_new(&stage.path().join(file), &bytes)?;
        let hash = blake3::hash(&bytes).to_hex().to_string();
        report["file"] = json!(file);
        report["render_id"] = json!(&hash);
        files.insert(file.to_owned(), hash);
    }
    render::clean_stage(stage.path(), &["A.wav", "B.wav"])?;
    for (name, hash) in &files {
        if render::export_hash(stage.path(), name, false)? != *hash {
            return Err("staged audition changed".into());
        }
    }
    File::open(stage.path())
        .and_then(|dir| dir.sync_all())
        .map_err(|e| e.to_string())?;
    render::publish_fresh(stage, &out, &files, None)?;
    Ok(frames)
}

/// Bring the louder half down to the quieter one's measured loudness: never
/// a boost, so nothing can clip. Each word is rounded half away from zero, no
/// dither; the gain is refined on measurements of the requantized words.
fn match_levels(halves: &mut [Half]) -> Result<(), String> {
    let mut levels = vec![];
    for h in halves.iter() {
        let Some(lufs) = h.before.integrated_lufs else {
            return Err(format!(
                "cannot match loudness: {} has no measurable loudness over this range (shorter than \
                 400 ms, silent, or below -70 LUFS); set \"match\":false for two print-exact halves",
                h.name
            ));
        };
        levels.push(lufs);
    }
    let (loud, target) = if levels[0] > levels[1] {
        (0, levels[1])
    } else if levels[1] > levels[0] {
        (1, levels[0])
    } else {
        return Ok(());
    };
    let half = &mut halves[loud];
    let words = &half.excerpt.words;
    let mut gain = gain_of(target - levels[loud]);
    let mut best: Option<(f64, Vec<[i32; 2]>, f64)> = None;
    for _ in 0..8 {
        let out: Vec<[i32; 2]> = words
            .iter()
            .map(|w| w.map(|x| super::deliver::scale(x, gain) as i32))
            .collect();
        let off = loudness::measure_words(&out)
            .integrated_lufs
            .map_or(f64::INFINITY, |l| target - l);
        let better = best.as_ref().is_none_or(|b| off.abs() < b.2.abs());
        if better {
            best = Some((gain, out, off));
        }
        if off.abs() <= 0.005 || !off.is_finite() {
            break;
        }
        let next = (gain * gain_of(off)).min(1.);
        if next == gain {
            break;
        }
        gain = next;
    }
    let (gain, out, off) = best.expect("one measurement");
    if off.abs() > MATCH_LU {
        return Err(format!(
            "could not match {} to {target:.2} LUFS within {MATCH_LU} LU (closest {:+.3} LU at {:.3} dB); \
             set \"match\":false",
            half.name,
            -off,
            20. * gain.log10()
        ));
    }
    half.excerpt.words = out;
    half.gain = gain;
    Ok(())
}

fn gain_of(db: f64) -> f64 {
    10f64.powf(db / 20.)
}

fn level(r: &Reading) -> Value {
    json!({"integrated_lufs": r.integrated_lufs, "sample_peak_dbfs": r.sample_peak_dbfs})
}

fn half_json(h: &Half, after: &Reading, wav_start: usize) -> Value {
    let (_, total) = grid(&h.project);
    let layers = summed(&h.project, &h.plan.selection);
    let frames = h.plan.frames.len();
    json!({
        "version": h.name,
        "revision": h.revision,
        "bpm": h.project.bpm,
        "wav_start_frame": wav_start,
        "start_frame": h.plan.frames.start,
        "end_frame": h.plan.frames.end,
        "frames": frames,
        "seconds": frames as f64 / RATE as f64,
        "print_frames": total,
        "includes_tail": h.plan.frames.end > h.project.clock().frame(h.project.beats),
        "common_trim_db": h.excerpt.common_trim_db,
        "layers": layers,
        "synthesized": h.sources["synthesized"],
        "reused": h.sources["reused"],
        "silent": h.sources["silent"],
        "before": level(&h.before),
        "gain_db": 20. * h.gain.log10(),
        "after": level(after),
        "print_exact": h.gain == 1.,
    })
}

/// For the `musician` discovery output.
pub(crate) fn audition_catalog() -> Value {
    json!({
        "usage": "audition FILE OUT.wav JSON",
        "writes": "a new 48 kHz stereo 24-bit WAV: frames [start,end) of the print, built from cached stems",
        "range": "score beats, start inclusive (default 0), end exclusive; 0 <= start < end <= beats; omit end to run to the end of the print including the 4 s tail",
        "solo": "layer ids: sum only these",
        "mute": "leave these layers out of this audition only; edit set mute changes the project and is undoable",
        "identity": "source_version @current and revision identify the source; render_id is BLAKE3 of the complete WAV",
        "exact": "no solo or mute: the same bytes as those frames of render's mix.wav. Otherwise the integer sum of those frames of the selected stems. The common trim is always the whole score's",
        "refuses": "a selection that sums beyond 24-bit full scale, instead of clipping",
        "reports": "frames, seconds, common_trim_db, layers, and which layers were synthesized, reused or silent",
        "example": {"start": 32, "end": 64, "mute": ["kick"]},
        "compare": {
            "request": "compare: [A, B], each a take of FILE or \"@current\" (the project); the same start, end, solo and mute apply to both",
            "writes": "A, then gap_seconds of digital silence (default 0.5, 0 to 5), then B; each half covers the same beats of its own version, so tempos may differ",
            "aligned": "true: audition FILE NEW_DIR JSON writes A.wav and B.wav starting at frame zero, shorter padded with silence after matching; omit gap_seconds. versions report file, version, revision, render_id, source frames and padding_frames; see schema.outputs.audition_aligned",
            "match": "default true: the louder half is turned down to the quieter one's BS.1770 loudness (no boost, no dither, within 0.1 LU) and is then not print-exact; false: two print-exact halves",
            "refuses": "matching a half with no measurable loudness (under 400 ms, silent, below -70 LUFS)",
            "reports": "b_start_frame, difference_lu, and per version the frames, layers, synthesized and reused, loudness before and after and gain_db",
            "example": {"start": 32, "end": 64, "compare": ["a", "b"]}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Request>("audition", "", json!({}));
    }

    #[test]
    fn the_schema_states_this_modules_limits() {
        let doc = crate::schema::of("audition").unwrap();
        let gap = &doc["properties"]["gap_seconds"];
        assert_eq!(
            (gap["minimum"].as_f64(), gap["maximum"].as_f64()),
            (Some(0.), Some(MAX_GAP_SECONDS))
        );
        assert_eq!(gap["default"].as_f64(), Some(GAP_SECONDS));
        assert_eq!(doc["properties"]["compare"]["maxItems"], 2);
        let limits = &crate::schema::command(None).unwrap()["limits"]["request_bytes"];
        assert_eq!(limits["audition"].as_u64(), Some(MAX_REQUEST as u64));
    }

    fn project(bpm: f64, beats: f64) -> Project {
        let mut p = crate::testing::ensemble();
        p.bpm = bpm;
        p.beats = beats;
        p
    }

    fn request(json: &str) -> Result<Request, String> {
        serde_json::from_str::<model::Object<Request>>(json)
            .map(|model::Object(r)| r)
            .map_err(|e| e.to_string())
    }

    fn plan(p: &Project, json: &str) -> Result<Plan, String> {
        request(json)?.plan(p)
    }

    #[test]
    fn frames_round_like_the_renderer_at_awkward_tempos() {
        for bpm in [77.7, 113., 133.33, 61.123456789, 299.9] {
            let p = project(bpm, 16.);
            let beat = 60. * 48_000. / bpm;
            let tail = (16. * beat).round() as usize + 4 * 48_000;
            assert_eq!(grid(&p), (beat, tail));
            for (start, end) in [(0., 1.), (0.3333, 1.7777), (2.5, 16.), (15.9999, 16.)] {
                let json = format!(r#"{{"start":{start},"end":{end}}}"#);
                let got = plan(&p, &json).unwrap().frames;
                // The renderer places a note at `(note.beat * beat).round()`.
                let want = (start * beat).round() as usize..(end * beat).round() as usize;
                assert_eq!(got, want, "{bpm} {json}");
            }
            assert_eq!(plan(&p, "{}").unwrap().frames, 0..tail);
            let last = plan(&p, r#"{"start":12}"#).unwrap().frames;
            assert_eq!(last, (12. * beat).round() as usize..tail);
            // Only the tail.
            let after = plan(&p, r#"{"start":16}"#).unwrap().frames;
            assert_eq!(after, (16. * beat).round() as usize..tail);
        }
    }

    #[test]
    fn bad_ranges_are_refused() {
        let p = project(120., 8.);
        for json in [
            r#"{"start":-1}"#,
            r#"{"start":-0.0001,"end":1}"#,
            r#"{"start":2,"end":1}"#,
            r#"{"start":2,"end":2}"#,
            r#"{"end":8.5}"#,
            r#"{"start":8.5}"#,
            r#"{"start":0,"end":0}"#,
        ] {
            let err = plan(&p, json).unwrap_err();
            assert!(
                err.contains("expected 0 <= start < end <= 8"),
                "{json}: {err}"
            );
        }
        // Distinct beats that land on the same frame.
        let err = plan(&p, r#"{"start":1,"end":1.00000001}"#).unwrap_err();
        assert!(err.contains("shorter than one frame"), "{err}");
        // Not representable in JSON as numbers, or explicitly null.
        for json in [
            r#"{"start":1e400}"#,
            r#"{"start":NaN}"#,
            r#"{"end":null}"#,
            r#"{"start":null}"#,
            r#"{"solo":null}"#,
            r#"{"mute":null}"#,
            r#"{"start":"1"}"#,
            r#"{"seconds":1}"#,
            r#"{"gain":1}"#,
            r#"[]"#,
            r#"1"#,
        ] {
            assert!(request(json).is_err(), "{json}");
        }
        assert!(plan(&p, r#"{"start":0,"end":8}"#).is_ok());
    }

    #[test]
    fn solo_and_mute_select_layers() {
        let p = project(120., 8.);
        let ids: Vec<&str> = p.layers.iter().map(|l| l.id.as_str()).collect();
        let pick = |json: &str| -> Vec<&str> {
            let plan = plan(&p, json).unwrap();
            ids.iter()
                .zip(&plan.selection)
                .filter(|(_, s)| **s)
                .map(|(id, _)| *id)
                .collect()
        };
        assert_eq!(pick("{}"), ids);
        assert_eq!(pick(r#"{"solo":["bass"]}"#), ["bass"]);
        // Score order, whatever the request's order.
        assert_eq!(pick(r#"{"solo":["pad","kick"]}"#), ["kick", "pad"]);
        let mut rest = ids.clone();
        rest.retain(|id| *id != "kick" && *id != "hat");
        assert_eq!(pick(r#"{"mute":["kick","hat"]}"#), rest);
        assert_eq!(
            pick(r#"{"solo":["kick","pad"],"mute":["hat"]}"#),
            ["kick", "pad"]
        );
        assert_eq!(pick(&serde_json::json!({ "solo": ids }).to_string()), ids);
        for (json, why) in [
            (r#"{"solo":["nope"]}"#, "unknown layer \"nope\" in solo"),
            (r#"{"mute":["Bass"]}"#, "unknown layer \"Bass\" in mute"),
            (r#"{"solo":["bass","bass"]}"#, "listed twice in solo"),
            (r#"{"mute":["pad","pad"]}"#, "listed twice in mute"),
            (r#"{"solo":["bass"],"mute":["bass"]}"#, "both solo and mute"),
            (r#"{"solo":[]}"#, "no layer"),
            (&serde_json::json!({ "mute": ids }).to_string(), "no layer"),
        ] {
            let err = plan(&p, json).unwrap_err();
            assert!(err.contains(why), "{json}: {err}");
        }
    }
}
