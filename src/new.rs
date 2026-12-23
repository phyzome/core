//! `new FILE JSON`: a valid project with no music in it, from a title, a
//! tempo and a length, with optional starting layers. Deterministic: the same
//! request always writes the same bytes. Nothing here invents notes.
use crate::{
    model::{self, Drum, Layer, Object, Project, Synth, present},
    store, timing,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

/// The seed when the request names none. Fixed, never random.
pub(crate) const DEFAULT_SEED: u64 = 0;
pub(crate) const DEFAULT_BEATS_PER_BAR: u32 = 4;
pub(crate) const MAX_BEATS_PER_BAR: u32 = 16;
pub(crate) const MAX_REQUEST: usize = 64 << 10;

/// Starting gain, tone and space per voice; pan is always 0 (centre).
///
/// Each is the median of that voice's layers across finished pieces made
/// with PHYZOME, rounded to two decimals: the level, brightness and room at
/// which those pieces actually used the voice. They are starting points for a
/// balance, not rules. Pan is not a property of a voice: finished pieces
/// spread parts around each other, which a new piece cannot know yet, so
/// every layer starts in the centre.
pub(crate) const VOICE_DEFAULTS: [(&str, [f64; 3]); 15] = [
    ("audio", [1., 0.5, 0.]),
    ("group", [1., 0.5, 0.]),
    ("kick", [0.88, 0.49, 0.03]),
    ("bass", [0.59, 0.27, 0.]),
    ("hat", [0.77, 0.4, 0.25]),
    ("snare", [0.73, 0.41, 0.34]),
    ("pad", [0.66, 0.43, 0.51]),
    ("lead", [0.77, 0.54, 0.62]),
    ("pluck", [0.63, 0.26, 0.3]),
    ("poly", [0.5, 0.39, 0.15]),
    ("round", [0.37, 0.38, 0.]),
    ("velvet", [0.35, 0.37, 0.21]),
    ("thump", [0.79, 0.39, 0.]),
    ("rim", [0.84, 0.41, 0.]),
    ("tick", [0.67, 0.36, 0.03]),
];
pub(crate) const DEFAULT_PAN: f64 = 0.;

/// A starting layer: what `new` and the `add_layer` edit take. Only `id` and
/// `voice` are required; the rest default per voice (see `VOICE_DEFAULTS`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LayerSpec {
    pub id: String,
    voice: String,
    #[serde(default, deserialize_with = "present")]
    gain: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    pan: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    tone: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    space: Option<f64>,
}

impl LayerSpec {
    pub(crate) fn harmony(id: String, gain: f64, pan: f64) -> Self {
        Self {
            id,
            voice: "audio".into(),
            gain: Some(gain),
            pan: Some(pan),
            tone: None,
            space: None,
        }
    }

    /// The layer with no notes, its voice's patch and the documented defaults.
    /// Ranges and the id are checked by `Project::validate`, like any layer.
    pub(crate) fn layer(&self) -> Result<Layer, String> {
        let Some((_, [gain, tone, space])) = VOICE_DEFAULTS.iter().find(|(v, _)| *v == self.voice)
        else {
            return Err(format!(
                "voice: unknown voice: {:?}; allowed: {}",
                model::clip(&self.voice),
                model::VOICES.join(", ")
            ));
        };
        Ok(Layer {
            clips: vec![],
            duck: None,
            group: None,
            off: vec![],
            voice_processing: None,
            resonators: None,
            resonator_key: None,
            continuous: None,
            id: self.id.clone(),
            voice: self.voice.clone(),
            gain: self.gain.unwrap_or(*gain),
            pan: self.pan.unwrap_or(DEFAULT_PAN),
            width: 1.,
            bass_mono_hz: 0.,
            tone: self.tone.unwrap_or(*tone),
            space: self.space.unwrap_or(*space),
            mute: false,
            synth: Synth::for_voice(&self.voice),
            drum: Drum::for_voice(&self.voice),
            performance: None,
            lanes: vec![],
            gestures: vec![],
            notes: vec![],
            automation: vec![],
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    title: String,
    bpm: f64,
    /// The length: `beats`, or `bars` of `beats_per_bar` beats. Exactly one.
    #[serde(default, deserialize_with = "present")]
    beats: Option<f64>,
    #[serde(default, deserialize_with = "present")]
    bars: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    beats_per_bar: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    seed: Option<u64>,
    #[serde(deserialize_with = "model::objects")]
    layers: Vec<LayerSpec>,
}

impl Request {
    fn beats(&self) -> Result<f64, String> {
        match (self.beats, self.bars, self.beats_per_bar) {
            (Some(beats), None, None) => Ok(beats),
            (None, Some(bars), per) => {
                let per = per.unwrap_or(DEFAULT_BEATS_PER_BAR);
                if !(1..=MAX_BEATS_PER_BAR).contains(&per) {
                    return Err(format!(
                        "beats_per_bar must be in 1..={MAX_BEATS_PER_BAR}, got {per}"
                    ));
                }
                if bars == 0 {
                    return Err("bars must be at least 1, got 0".into());
                }
                Ok(f64::from(bars) * f64::from(per))
            }
            (Some(_), Some(_), _) => {
                Err("beats, bars: give the length as beats or as bars, not both".into())
            }
            (Some(_), None, Some(_)) => {
                Err("beats_per_bar: beats_per_bar goes with bars, not with beats".into())
            }
            (None, None, _) => Err(
                "beats, bars: missing the length: give beats (as `fit JSON` proposes in score_beats) or bars"
                    .into(),
            ),
        }
    }
}

/// `new FILE JSON`.
pub(crate) fn run(file: &Path, input: &str) -> Result<Value, String> {
    if input.len() > MAX_REQUEST {
        return Err(format!(
            "new request exceeds 64 KiB ({MAX_REQUEST} bytes), got {} bytes",
            input.len()
        ));
    }
    let Object(req) = serde_json::from_str::<Object<Request>>(input).map_err(|e| {
        format!(
            "invalid new request: {}",
            crate::schema::explain("new", input, &e)
        )
    })?;
    let beats = req
        .beats()
        .map_err(|e| format!("invalid new request: {e}"))?;
    if let Some(bars) = req.bars
        && (model::BPM[0]..=model::BPM[1]).contains(&req.bpm)
        && beats > model::most_beats(req.bpm)
    {
        // The project would refuse the beats; name the field that was given.
        return Err(format!(
            "invalid new request: bars: {bars} bars of {} beats is {beats} beats, but at {} BPM a score lasts at most {} beats ({} seconds): bars must be in 1..={}",
            req.beats_per_bar.unwrap_or(DEFAULT_BEATS_PER_BAR),
            req.bpm,
            model::most_beats(req.bpm),
            model::MAX_SCORE_SECONDS,
            (model::most_beats(req.bpm)
                / f64::from(req.beats_per_bar.unwrap_or(DEFAULT_BEATS_PER_BAR)))
            .floor()
        ));
    }
    if req.layers.is_empty() {
        // A project has at least one layer in every version of the format: a
        // file without one could not be opened, rendered or undone to.
        return Err(format!(
            "invalid new request: layers: expected 1..={} layers, got 0. A project needs at least one layer: \
             start with one (for example {{\"id\":\"pad\",\"voice\":\"pad\"}}) and add the rest with the add_layer edit",
            model::MAX_LAYERS
        ));
    }
    let layers = req
        .layers
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            spec.layer().map_err(|e| {
                format!(
                    "invalid new request: layers[{i}] ({}): {e}",
                    model::clip(&spec.id)
                )
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let project = Project {
        version: 1,
        saved_by: None,
        title: req.title,
        bpm: req.bpm,
        tempo_map: vec![],
        video: None,
        beats,
        seed: req.seed.unwrap_or(DEFAULT_SEED),
        layers,
        memory: None,
    };
    let bytes = store::serialize(&project).map_err(|e| format!("invalid new request: {e}"))?;
    // Say plainly that `new` never overwrites; `create` checks again as it writes.
    store::check_new(file).map_err(|e| {
        if e.ends_with("already exists; choose a new file") {
            format!(
                "{} already exists, and new never overwrites a file: choose a new file name",
                file.display()
            )
        } else {
            e
        }
    })?;
    store::create(file, &bytes)?;
    let fpb = timing::frames_per_beat(project.bpm);
    let frames = timing::frame(project.beats, fpb);
    let layers: Vec<Value> = project
        .layers
        .iter()
        .map(|l| json!({"id": l.id, "voice": l.voice, "gain": l.gain, "pan": l.pan, "tone": l.tone, "space": l.space}))
        .collect();
    let mut response = json!({
        "ok": true,
        "command": "new",
        "version": env!("CARGO_PKG_VERSION"),
        "file": file.display().to_string(),
        "revision": store::revision(&bytes),
        "title": project.title,
        "bpm": project.bpm,
        "beats": project.beats,
        "frames": frames,
        "seconds": timing::frame_seconds(frames),
        "seed": project.seed,
        "layers": layers,
    });
    if let Some(bars) = req.bars {
        response["bars"] = bars.into();
        response["beats_per_bar"] = req.beats_per_bar.unwrap_or(DEFAULT_BEATS_PER_BAR).into();
    }
    Ok(response)
}

/// For `schema` and the docs: what an omitted field becomes, per voice.
pub(crate) fn defaults() -> Value {
    let mut voices = serde_json::Map::new();
    for (voice, [gain, tone, space]) in VOICE_DEFAULTS {
        voices.insert(
            voice.into(),
            json!({"gain": gain, "pan": DEFAULT_PAN, "tone": tone, "space": space}),
        );
    }
    json!({"seed": DEFAULT_SEED, "beats_per_bar": DEFAULT_BEATS_PER_BAR, "voices": voices})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_lists_exactly_the_schemas_fields() {
        crate::schema::check::assert_fields::<Request>("new", "", serde_json::json!({}));
    }

    #[test]
    fn every_voice_has_defaults_inside_its_limits() {
        assert_eq!(VOICE_DEFAULTS.len(), model::VOICES.len());
        for voice in model::VOICES {
            let spec = LayerSpec {
                id: "a".into(),
                voice: voice.into(),
                gain: None,
                pan: None,
                tone: None,
                space: None,
            };
            let layer = spec.layer().unwrap();
            let project = Project {
                version: 1,
                saved_by: None,
                title: "t".into(),
                bpm: 120.,
                tempo_map: vec![],
                video: None,
                beats: 4.,
                seed: 0,
                layers: vec![layer],
                memory: None,
            };
            project.validate().unwrap();
        }
    }
}
