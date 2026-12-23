//! Bounded headless capture. The backing is a PCM stem sum, not a second
//! engine. Only the selected layer is synthesized on the block clock.
use super::{
    Cursor, LIMIT, Layer, PCM, Param, Project, RATE, Stems, Stereo, automation, effects,
    layer_seed, print_words, voices, write_wav,
};
use crate::{model, store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Write, ops::RangeInclusive, path::Path, time::Instant};

mod capture;
mod live;

const MAX_EDITS: usize = 128;
/// The request limits, read by `validate` and compared with `schema preview`
/// by this module's tests.
const MAX_REQUEST: usize = 64 << 10;
const LOOPS: [usize; 2] = [1, 8];
const BLOCKS: [usize; 5] = [64, 128, 256, 512, 1024];
/// `join_ms` is 0 (off) or in this range.
const JOIN_MS: [f64; 2] = [1., 50.];
const GAIN: [f64; 2] = [0., 2.];
const TONE_OFFSET: [f64; 2] = [-1., 1.];
/// The window in frames (0.1 to 16 s), and the whole capture with its
/// loops in seconds.
const WINDOW_FRAMES: [usize; 2] = [RATE / 10, 16 * RATE];
const MAX_CAPTURE_SECONDS: usize = 32;
const RAMP: usize = RATE * 4 / 1000;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
enum Knob {
    Gain,
    ToneOffset,
}

impl TryFrom<String> for Knob {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "gain" => Ok(Self::Gain),
            "tone_offset" => Ok(Self::ToneOffset),
            _ => Err("expected gain or tone_offset"),
        }
    }
}

impl Knob {
    fn validate(self, value: f64) -> Result<(), String> {
        match self {
            Self::Gain if (GAIN[0]..=GAIN[1]).contains(&value) => Ok(()),
            Self::ToneOffset if (TONE_OFFSET[0]..=TONE_OFFSET[1]).contains(&value) => Ok(()),
            _ => Err(format!(
                "value: expected gain factor 0..2 or tone_offset -1..1 (gain in {}..={}, tone_offset in {}..={}), got {value}",
                GAIN[0], GAIN[1], TONE_OFFSET[0], TONE_OFFSET[1]
            )),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    frame: usize,
    param: Knob,
    value: f64,
}

fn loops() -> usize {
    2
}
fn block() -> usize {
    256
}
fn join_ms() -> f64 {
    5.
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    layer: String,
    start: f64,
    end: f64,
    #[serde(default = "loops")]
    loops: usize,
    #[serde(default = "block")]
    block_frames: usize,
    #[serde(default = "join_ms")]
    join_ms: f64,
    #[serde(default)]
    paced: bool,
    #[serde(default)]
    live: bool,
    #[serde(default, deserialize_with = "model::objects")]
    edits: Vec<Edit>,
}

struct Window {
    start: usize,
    len: usize,
    total: usize,
    fade: usize,
}

impl Request {
    fn validate(&self, project: &Project, layer: &Layer, beat: f64) -> Result<Window, String> {
        if self.start < 0. || self.end <= self.start || self.end > project.beats {
            return Err(format!(
                "start, end: expected 0 <= start < end <= score length (beats), {}; got start {}, end {}",
                project.beats, self.start, self.end
            ));
        }
        let start = (self.start * beat).round() as usize;
        let end = (self.end * beat).round() as usize;
        let len = end - start;
        let rule = "expected 0.1..16 s window, 1..8 loops, at most 32 s total";
        let seconds = len as f64 / RATE as f64;
        if !(WINDOW_FRAMES[0]..=WINDOW_FRAMES[1]).contains(&len) {
            return Err(format!("start, end: {rule}; the window is {seconds} s"));
        }
        if !(LOOPS[0]..=LOOPS[1]).contains(&self.loops) {
            return Err(format!(
                "loops must be in {}..={}, got {}; {rule}",
                LOOPS[0], LOOPS[1], self.loops
            ));
        }
        if len * self.loops > MAX_CAPTURE_SECONDS * RATE {
            return Err(format!(
                "loops: {rule}; {} loops of {seconds} s is {} s",
                self.loops,
                seconds * self.loops as f64
            ));
        }
        if !BLOCKS.contains(&self.block_frames) {
            return Err(format!(
                "block_frames must be one of 64, 128, 256, 512, 1024, got {}",
                self.block_frames
            ));
        }
        if !(self.join_ms == 0. || (JOIN_MS[0]..=JOIN_MS[1]).contains(&self.join_ms)) {
            return Err(format!(
                "join_ms must be 0 or in {}..={}, got {}",
                JOIN_MS[0], JOIN_MS[1], self.join_ms
            ));
        }
        if self.live && !self.paced {
            return Err("live: live stdin requires paced:true".into());
        }
        let total = len * self.loops;
        if self.edits.len() > MAX_EDITS || self.edits.windows(2).any(|w| w[0].frame > w[1].frame) {
            return Err(format!(
                "edits: expected at most {MAX_EDITS} edits in capture frame order, got {}",
                self.edits.len()
            ));
        }
        for edit in &self.edits {
            edit.param.validate(edit.value)?;
            if edit.frame >= total {
                return Err("edit frame outside capture".into());
            }
        }
        if let Some(group) = &layer.group {
            return Err(format!(
                "preview cannot play {} inside its group {group}; clear_group first, or audition the group",
                layer.id
            ));
        }
        if !matches!(layer.voice.as_str(), "velvet" | "round" | "poly" | "audio")
            || layer.mute
            || (layer.gain == 0. && !Cursor::new(layer, beat).active(Param::Gain))
        {
            return Err("preview needs an enabled velvet, round or poly layer or audio".into());
        }
        // The normal score limit counts gates, not their release tails.
        // Also bound the offline work for rapid strikes on long releases.
        let work: f64 = project
            .layers
            .iter()
            .filter(|l| !l.mute)
            .map(|l| {
                let tail = l.synth.map_or(1.24, |s| s.release_ms * 0.001);
                let noise = if l.continuous.is_some() {
                    project.beats * beat / RATE as f64
                } else {
                    0.
                };
                noise
                    + l.notes
                        .iter()
                        .map(|n| n.len * beat / RATE as f64 + tail)
                        .sum::<f64>()
            })
            .sum();
        if work > 14400. {
            return Err("preview preparation exceeds 14400 estimated voice-seconds".into());
        }
        if layer.voice == "audio" {
            if !layer.clips.iter().any(|c| {
                let (s, _, _, n) = c.bounds(beat);
                s < end && s + n > start
            }) {
                return Err("no selected clip in preview window".into());
            }
            return Ok(Window {
                start,
                len,
                total,
                fade: (self.join_ms * RATE as f64 / 1000.).round() as usize,
            });
        }
        // Conservative bound includes independent release tails even for mono.
        let release = (layer.synth.ok_or("missing synth patch")?.release_ms * RATE as f64 / 1000.)
            .round() as usize;
        let mut edges = Vec::new();
        for n in &layer.notes {
            let on = (n.beat * beat).round() as usize;
            let off = ((n.beat + n.len) * beat).round() as usize + release;
            if on < end && off > start {
                edges.push((on, 1));
                edges.push((off, -1));
            }
        }
        if edges.is_empty() && layer.continuous.is_none() {
            return Err("no selected gate or release in preview window".into());
        }
        edges.sort_unstable();
        let mut count = 0;
        for (_, delta) in edges {
            count += delta;
            if count > 32 {
                return Err(
                    "preview supports at most 32 overlapping selected notes including releases"
                        .into(),
                );
            }
        }
        Ok(Window {
            start,
            len,
            total,
            fade: (self.join_ms * RATE as f64 / 1000.).round() as usize,
        })
    }
}

#[derive(Clone)]
struct State {
    bed: Option<voices::Bed>,
    voice: voices::Scheduler,
    chorus: Option<Box<[Stereo; 1024]>>,
    finish: effects::Finish,
}

impl State {
    fn tick(&mut self, layer: &Layer, cursor: &Cursor, i: usize, cc: f32, tone: f32) -> Stereo {
        let mut x = [0.; 2];
        self.voice.tick(&mut x, i, cc, layer, cursor, tone);
        if let Some(bed) = &mut self.bed {
            bed.tick(&mut x, i, cursor);
        }
        if let Some(line) = &mut self.chorus {
            voices::chorus_tick(line, &mut x, i, layer.space as f32);
        }
        self.finish.tick(&mut x, i, layer, cursor);
        x
    }
}

struct Pass {
    state: State,
    cursor: Cursor,
}

struct Prepared<'a> {
    layer: &'a Layer,
    window: Window,
    passes: Vec<Pass>,
    cc: Vec<f32>,
    gain: f32,
    /// What a sample may be. A single recording is printed as it is, up to full
    /// scale; anything else stays under the limit of the mix.
    safe: RangeInclusive<f32>,
    backing: Vec<[i32; 2]>,
    reference: Vec<Stereo>,
    printed_low: Stereo,
}

impl<'a> Prepared<'a> {
    fn new(
        project: &'a Project,
        req: &Request,
        cache: &mut Stems,
    ) -> Result<(Self, Value), String> {
        let started = Instant::now();
        let layer = project
            .layers
            .iter()
            .find(|l| l.id == req.layer)
            .ok_or("unknown preview layer")?;
        let beat = 60. * RATE as f64 / project.bpm;
        let window = req.validate(project, layer, beat)?;
        let range = window.start..window.start + window.len;
        let mut reference = vec![[0.; 2]; window.len];
        let print = print_words(project, cache, |stem, words, _pass| {
            if stem.id == layer.id {
                reference.copy_from_slice(&words[range.clone()]);
            }
            Ok(())
        })
        .map_err(|e| format!("prepare preview: {e}"))?;
        let frames = print.mix.len();
        let backing = print.mix[range]
            .iter()
            .zip(&reference)
            .map(|(mix, focus)| std::array::from_fn(|ch| mix[ch] as i32 - focus[ch] as i32))
            .collect();
        drop(print.mix);
        let printed = Instant::now();
        let mut cc = automation(layer, frames, beat);
        let mut passes = Vec::with_capacity(req.loops);
        if layer.voice != "audio" && layer.duck.is_none() {
            let mut cursor = Cursor::new(layer, beat);
            let mut state = State {
                bed: voices::Bed::new(layer, frames),
                voice: voices::Scheduler::new(layer, beat, layer_seed(layer, project.seed)),
                chorus: (layer.voice == "poly" && layer.space > 0.)
                    .then(|| Box::new([[0.; 2]; 1024])),
                finish: effects::Finish::new(layer, beat, &cursor, frames),
            };
            for (i, &m) in cc[..window.start].iter().enumerate() {
                cursor.advance();
                state.tick(layer, &cursor, i, m, 0.);
            }
            cc.truncate(window.start + window.len);
            // Prepare every wrap BEFORE the clock starts. Only replay control
            // cursors: all expensive DSP history comes from one warm snapshot.
            for _ in 1..req.loops {
                let mut copy = state.clone();
                copy.voice.reserve(layer.notes.len().min(32));
                let mut controls = Cursor::new(layer, beat);
                if !layer.lanes.is_empty() || !layer.gestures.is_empty() {
                    for _ in 0..window.start {
                        controls.advance();
                    }
                }
                passes.push(Pass {
                    state: copy,
                    cursor: controls,
                });
            }
            passes.push(Pass { state, cursor });
        }
        let info = json!({
            "offline_ms": printed.duration_since(started).as_secs_f64()*1000.,
            "warm_ms": printed.elapsed().as_secs_f64()*1000.,
            "common_trim_db": print.report.common_trim_db, "offline_frames": frames,
            "offline_tail_risk": print.report.tail_risk, "pre_roll_frames":window.start,
            "cached_backing":project.layers.iter().filter(|l|l.id != layer.id).map(|l| &l.id).collect::<Vec<_>>(),
        });
        Ok((
            Self {
                layer,
                window,
                passes,
                cc,
                gain: print.gain,
                safe: if super::one_recording(project) {
                    super::MIN_WORD as f32..=super::MAX_WORD as f32
                } else {
                    -LIMIT * PCM..=LIMIT * PCM
                },
                backing,
                reference,
                printed_low: [0.; 2],
            },
            info,
        ))
    }
}

pub(crate) fn preview(file: &Path, out: &Path, input: &str) -> Result<Value, String> {
    if input.len() > MAX_REQUEST {
        return Err("preview request exceeds 64 KiB".into());
    }
    let model::Object(mut req) =
        serde_json::from_str::<model::Object<Request>>(input).map_err(|e| {
            format!(
                "invalid preview request: {}",
                crate::schema::explain("preview", input, &e)
            )
        })?;
    if out.extension().and_then(|x| x.to_str()) != Some("wav") || store::exists(out)? {
        return Err("choose a new .wav file for preview".into());
    }
    let project = store::load(file)?;
    let clock = project.clock();
    if clock.variable() {
        if req.start < 0. || req.end <= req.start || req.end > project.beats {
            return Err("expected 0 <= start < end <= score length (beats)".into());
        }
        let beat = 60. * RATE as f64 / project.bpm;
        req.start = clock.frame(req.start) as f64 / beat;
        req.end = clock.frame(req.end) as f64 / beat;
    }
    let project = project.scheduled();
    let output = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()
        .map_err(|e| format!("preview output: {e}"))?
        .join(out.file_name().ok_or("preview output needs a file name")?);
    let source = file.canonicalize().map_err(|e| e.to_string())?;
    let mut cache = Stems::open(&[&source, &output])?;
    let (mut prepared, preparation) = Prepared::new(&project, &req, &mut cache)?;
    let cache_log = cache.finish();
    let (samples, mut report) =
        live::with_input(req.live, |rx| capture::run(&req, &mut prepared, rx))?;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 6);
    write_wav(&mut bytes, &samples).map_err(|e| e.to_string())?;
    store::create_export(out, &bytes)?;
    report["preparation"] = preparation;
    // Only on success: an error response must stay the only line on stderr.
    if let Some(line) = cache_log {
        let _ = writeln!(std::io::stderr().lock(), "{line}");
    }
    Ok(report)
}

pub(crate) fn preview_catalog() -> Value {
    json!({
        "usage":"preview FILE OUT.wav JSON",
        "mode":"headless PCM24 capture; one synthesized layer, cached backing, no device",
        "voices":["round","poly","velvet","audio"],"rate":RATE,
        "window":"start inclusive, end exclusive in score beats; 0.1..16 s, 1..8 loops, <=32 s total",
        "max_overlap_including_releases":32,"max_estimated_voice_seconds":2400,
        "defaults":{"loops":loops(),"block_frames":block(),"join_ms":join_ms(),"paced":false,"live":false,"edits":[]},
        "block_frames":[64,128,256,512,1024],"join_ms":"1..50 ms fade each edge; 0 for null checks",
        "controls":{"gain":"0..2 post-FX multiplier","tone_offset":"-1..1 added to current tone, clamped"},
        "ramp_frames":RAMP, "max_edits_per_source":MAX_EDITS,
        "live":"paced:true and live:true; dedicated stdin pipe, JSONL {param,value}, 256 bytes per line",
        // Runs on a score made with `new` at 80 BPM with a `chords` layer
        // (tests/preview.rs): beats 32 to 36 are 3 s, so the edit lands at
        // the start of the second loop.
        "example":{"layer":"chords","start":32,"end":36,"loops":2,
            "edits":[{"frame":144000,"param":"tone_offset","value":0.25}]}
    })
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    #[test]
    fn the_schema_states_this_modules_limits() {
        let doc = crate::schema::of("preview").unwrap();
        let p = &doc["properties"];
        assert_eq!(
            (
                p["loops"]["minimum"].as_u64(),
                p["loops"]["maximum"].as_u64()
            ),
            (Some(LOOPS[0] as u64), Some(LOOPS[1] as u64))
        );
        assert_eq!(p["block_frames"]["enum"], json!(BLOCKS));
        assert_eq!(
            p["join_ms"]["oneOf"][1]["minimum"].as_f64(),
            Some(JOIN_MS[0])
        );
        assert_eq!(
            p["join_ms"]["oneOf"][1]["maximum"].as_f64(),
            Some(JOIN_MS[1])
        );
        assert_eq!(p["edits"]["maxItems"].as_u64(), Some(MAX_EDITS as u64));
        let edits = &p["edits"]["items"]["oneOf"];
        assert_eq!(
            edits[0]["properties"]["value"]["minimum"].as_f64(),
            Some(GAIN[0])
        );
        assert_eq!(
            edits[0]["properties"]["value"]["maximum"].as_f64(),
            Some(GAIN[1])
        );
        assert_eq!(
            edits[1]["properties"]["value"]["minimum"].as_f64(),
            Some(TONE_OFFSET[0])
        );
        assert_eq!(
            edits[1]["properties"]["value"]["maximum"].as_f64(),
            Some(TONE_OFFSET[1])
        );
        let last = (MAX_CAPTURE_SECONDS * RATE - 1) as u64;
        assert_eq!(
            edits[0]["properties"]["frame"]["maximum"].as_u64(),
            Some(last)
        );
        let limits = &crate::schema::command(None).unwrap()["limits"]["request_bytes"];
        assert_eq!(limits["preview"].as_u64(), Some(MAX_REQUEST as u64));
    }

    #[test]
    fn the_request_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Request>("preview", "", json!({}));
        crate::schema::check::assert_fields::<Edit>(
            "preview",
            "/properties/edits/items/oneOf/0",
            json!({}),
        );
    }
}
