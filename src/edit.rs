use crate::{
    control::{Gesture, Lane, Param, Performance},
    memory::{self, Lock, Preferences, Replay, Section},
    model::{self, Drum, Layer, Note, Point, Project, Synth, object, objects},
    switches::{self, Effect},
};
use serde::Deserialize;
use serde_json::{Value, json};
pub(crate) mod clip_edit;
mod warnings;

/// Most edits in one batch, and the largest edit argument.
pub(crate) const MAX_EDITS: usize = 256;
pub(crate) const MAX_INPUT: usize = 128 * 1024;

#[test]
fn batch_locations_follow_original_multiline_input() {
    let input = "[{\"op\":\"tempo\",\"bpm\":-1},\n {\"op\":\"tempo\",\"bpm\":\"fast\"},\n {\"op\":\"tempo\"}]";
    let err = apply(&crate::testing::ensemble(), input).unwrap_err();
    let lines = err.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 3, "{err}");
    assert!(lines[0].starts_with("op 0 (tempo):"), "{err}");
    assert!(
        lines[1].contains("op 1 (tempo): bpm must be a number"),
        "{err}"
    );
    assert!(lines[1].ends_with("(at line 2, column 28)"), "{err}");
    assert!(
        lines[2].contains("op 2 (tempo): missing field `bpm`"),
        "{err}"
    );
    assert!(lines[2].ends_with("(at line 3, column 15)"), "{err}");
}

// Missing fields default to None; a supplied null must still count as present.
fn present_value<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(de).map(Some)
}

// `set`'s `param` is required unless `values` is used instead; a supplied
// null is still the old required-string shape, not an omission.
fn present_string<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    String::deserialize(de).map(Some)
}

// A supplied `values`, null included, counts as present: only an omitted
// `values` leaves the classic `param`/`value`/`by` form free to apply.
fn present_values<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<ValuesInput>, D::Error> {
    ValuesInput::deserialize(de).map(Some)
}

/// `values`'s own shape: an object, read entry by entry so a repeated key is
/// seen (serde's map types silently keep the last one) and entries keep the
/// order they were written in; anything else is kept for its own refusal.
/// The key-preserving read follows an object's entries, including an entry
/// whose own value is itself an object (so a repeated `by` is as visible as
/// a repeated entry name); an array element is read as plain JSON, because
/// no control takes an array: any array-shaped `value` or `by` is refused
/// on type before a nested key could matter.
pub(crate) enum ValuesInput {
    Object(Vec<(String, ValuesInput)>),
    Other(Value),
}

impl ValuesInput {
    /// Collapse back to a plain `Value`, once a caller has already looked
    /// at an object's keys (for a duplicate or an unknown field) and only
    /// needs the data itself.
    fn into_value(self) -> Value {
        match self {
            ValuesInput::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, v.into_value()))
                    .collect(),
            ),
            ValuesInput::Other(v) => v,
        }
    }
}

impl<'de> Deserialize<'de> for ValuesInput {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = ValuesInput;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("any JSON value")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = vec![];
                while let Some(entry) = map.next_entry::<String, ValuesInput>()? {
                    out.push(entry);
                }
                Ok(ValuesInput::Object(out))
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(
                    serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number),
                ))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(Value::String(v.into())))
            }
            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(ValuesInput::Other(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<Self::Value, A::Error> {
                let mut out = vec![];
                while let Some(v) = seq.next_element::<Value>()? {
                    out.push(v);
                }
                Ok(ValuesInput::Other(Value::Array(out)))
            }
        }
        de.deserialize_any(V)
    }
}

/// `set`'s own fields: `param`/`value`/`by` or `values`. Decoding refuses a
/// `set` with neither `param` nor `values`; `values` beside `param`,
/// `value` or `by` is refused separately, when the op is applied. The
/// derive on `Edit` cannot check two fields against each other, so this
/// type has its own `Deserialize`, decoding the same fields `Edit`'s other
/// ops decode inline and then checking them, so a `set` missing both fails
/// to decode (and is explained) exactly as any other malformed op is.
pub(crate) struct SetOp {
    pub(crate) layer: String,
    pub(crate) param: Option<String>,
    pub(crate) value: Option<Value>,
    pub(crate) by: Option<Value>,
    pub(crate) values: Option<ValuesInput>,
}

impl<'de> Deserialize<'de> for SetOp {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            layer: String,
            #[serde(default, deserialize_with = "present_string")]
            param: Option<String>,
            #[serde(default, deserialize_with = "present_value")]
            value: Option<Value>,
            #[serde(default, deserialize_with = "present_value")]
            by: Option<Value>,
            /// Several parameters of the layer in one op; mutually exclusive
            /// with `param`, `value` and `by`.
            #[serde(default, deserialize_with = "present_values")]
            values: Option<ValuesInput>,
        }
        let raw = Raw::deserialize(de)?;
        if raw.param.is_none() && raw.values.is_none() {
            return Err(serde::de::Error::custom(
                "missing field `param` or `values`",
            ));
        }
        Ok(SetOp {
            layer: raw.layer,
            param: raw.param,
            value: raw.value,
            by: raw.by,
            values: raw.values,
        })
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    Video(crate::video::VideoReference),
    ClearVideo {},
    Harmony(crate::harmony::Part),
    VoiceProcessing {
        layer: String,
        #[serde(deserialize_with = "object")]
        settings: model::VoiceProcessing,
    },
    ClearVoiceProcessing {
        layer: String,
    },
    Resonators {
        layer: String,
        #[serde(deserialize_with = "objects")]
        modes: Vec<model::Resonator>,
        #[serde(default, deserialize_with = "model::present")]
        resonator_key: Option<f64>,
    },
    ClearResonators {
        layer: String,
    },
    Continuous {
        layer: String,
        #[serde(deserialize_with = "object")]
        settings: model::Continuous,
    },
    ClearContinuous {
        layer: String,
    },
    Clip {
        layer: String,
        change: clip_edit::ClipEdit,
    },
    Duck {
        layer: String,
        #[serde(deserialize_with = "object")]
        settings: model::Duck,
    },
    ClearDuck {
        layer: String,
    },
    /// Each name once, in one of the three.
    Effects {
        layer: String,
        #[serde(default)]
        off: Vec<Effect>,
        #[serde(default)]
        on: Vec<Effect>,
        #[serde(default)]
        remove: Vec<Effect>,
    },
    Group {
        layers: Vec<String>,
        group: String,
    },
    ClearGroup {
        layers: Vec<String>,
    },
    Set(SetOp),
    Insert {
        layer: String,
        #[serde(deserialize_with = "object")]
        note: Note,
    },
    /// Several notes in one op: each row `[beat, len, key, vel]`, `key` a
    /// single MIDI key or a chord (an array of distinct keys sharing the
    /// row's beat, len and vel). Checked and validated as raw JSON, not
    /// typed fields, so each problem can name its row (and chord key).
    Notes {
        layer: String,
        rows: Vec<Value>,
        #[serde(default)]
        cut: bool,
    },
    Modify {
        layer: String,
        index: usize,
        #[serde(deserialize_with = "object")]
        note: Note,
    },
    Remove {
        layer: String,
        index: usize,
    },
    Automation {
        layer: String,
        #[serde(deserialize_with = "objects")]
        points: Vec<Point>,
    },
    Lane {
        layer: String,
        #[serde(deserialize_with = "object")]
        lane: Lane,
    },
    RemoveLane {
        layer: String,
        param: Param,
    },
    Gesture {
        layer: String,
        #[serde(deserialize_with = "object")]
        gesture: Gesture,
    },
    RemoveGesture {
        layer: String,
        id: String,
    },
    Performance {
        layer: String,
        #[serde(deserialize_with = "object")]
        performance: Performance,
    },
    ClearPerformance {
        layer: String,
    },
    Velocity {
        layer: String,
        start: f64,
        end: f64,
        delta: i8,
        #[serde(default, deserialize_with = "model::present")]
        delta_to: Option<i8>,
    },
    Tempo {
        bpm: f64,
        #[serde(default, deserialize_with = "objects")]
        tempo_map: Vec<crate::tempo::TempoPoint>,
    },
    Section {
        #[serde(deserialize_with = "object")]
        section: Section,
    },
    RemoveSection {
        id: String,
    },
    Capture {
        id: String,
        layer: String,
        start: f64,
        end: f64,
    },
    Replay(Replay),
    RemoveMotif {
        id: String,
    },
    Lock {
        #[serde(deserialize_with = "object")]
        lock: Lock,
    },
    Unlock {
        id: String,
    },
    Preferences {
        #[serde(deserialize_with = "object")]
        preferences: Preferences,
    },
    ResetPreferences {},
    Pattern {
        #[serde(deserialize_with = "object")]
        pattern: crate::pattern::Pattern,
    },
    Chop {
        #[serde(deserialize_with = "object")]
        chop: crate::chop::Chop,
    },
    Groove(crate::groove::Groove),
    /// A new, empty layer at the end, set up exactly as `new` sets one up.
    AddLayer(crate::new::LayerSpec),
    RemoveLayer {
        layer: String,
    },
    /// The score's length in beats; notes, curves and sections must fit it.
    Length {
        beats: f64,
    },
}

impl Edit {
    /// The `op` name, for error locations.
    fn name(&self) -> &'static str {
        match self {
            Self::Harmony(_) => "harmony",
            Self::Set(_) => "set",
            Self::Insert { .. } => "insert",
            Self::Notes { .. } => "notes",
            Self::Modify { .. } => "modify",
            Self::Remove { .. } => "remove",
            Self::Automation { .. } => "automation",
            Self::Lane { .. } => "lane",
            Self::RemoveLane { .. } => "remove_lane",
            Self::Gesture { .. } => "gesture",
            Self::RemoveGesture { .. } => "remove_gesture",
            Self::Performance { .. } => "performance",
            Self::ClearPerformance { .. } => "clear_performance",
            Self::Velocity { .. } => "velocity",
            Self::Tempo { .. } => "tempo",
            Self::Video(_) => "video",
            Self::ClearVideo {} => "clear_video",
            Self::Section { .. } => "section",
            Self::RemoveSection { .. } => "remove_section",
            Self::Capture { .. } => "capture",
            Self::Replay(_) => "replay",
            Self::RemoveMotif { .. } => "remove_motif",
            Self::Lock { .. } => "lock",
            Self::Unlock { .. } => "unlock",
            Self::Preferences { .. } => "preferences",
            Self::ResetPreferences {} => "reset_preferences",
            Self::Pattern { .. } => "pattern",
            Self::Chop { .. } => "chop",
            Self::Groove(_) => "groove",
            Self::AddLayer(_) => "add_layer",
            Self::Clip { .. } => "clip",
            Self::Duck { .. } => "duck",
            Self::ClearDuck { .. } => "clear_duck",
            Self::Effects { .. } => "effects",
            Self::Group { .. } => "group",
            Self::ClearGroup { .. } => "clear_group",
            Self::VoiceProcessing { .. } => "voice_processing",
            Self::ClearVoiceProcessing { .. } => "clear_voice_processing",
            Self::Resonators { .. } => "resonators",
            Self::ClearResonators { .. } => "clear_resonators",
            Self::Continuous { .. } => "continuous",
            Self::ClearContinuous { .. } => "clear_continuous",
            Self::RemoveLayer { .. } => "remove_layer",
            Self::Length { .. } => "length",
        }
    }
}

pub(crate) fn check_count(count: usize) -> Result<(), String> {
    if !(1..=MAX_EDITS).contains(&count) {
        return Err(format!("expected 1..={MAX_EDITS} edits, got {count}"));
    }
    Ok(())
}

/// Work on a private snapshot. Indexes refer to the result of all preceding edits.
pub fn apply(original: &Project, input: &str) -> Result<Project, String> {
    apply_at(original, input, None)
}

pub(crate) fn apply_at(
    original: &Project,
    input: &str,
    path: Option<&std::path::Path>,
) -> Result<Project, String> {
    proposal(original, input, path).map(|(project, _)| project)
}

pub(crate) fn proposal(
    original: &Project,
    input: &str,
    path: Option<&std::path::Path>,
) -> Result<(Project, Vec<String>), String> {
    if input.len() > MAX_INPUT {
        return Err(format!(
            "edit exceeds 128 KiB ({MAX_INPUT} bytes), got {} bytes",
            input.len()
        ));
    }
    let edits = if input.trim_start().starts_with('[') {
        match serde_json::from_str::<Vec<Edit>>(input) {
            Ok(ops) => ops.into_iter().map(Ok).collect(),
            Err(_) => crate::schema::recover_batch(input)?,
        }
    } else {
        vec![serde_json::from_str(input).map_err(|e| {
            format!(
                "invalid edit: {}",
                crate::schema::explain("edit", input, &e)
            )
        })]
    };
    check_count(edits.len())?;
    let mut project = original.clone();
    // Bound detector work to one score-length clip per request. Resolve only
    // for this operation; ordinary diffs remain independent of audio storage.
    if edits.iter().any(|op| matches!(op, Ok(Edit::Harmony(_)))) {
        if edits.len() != 1 {
            return Err("harmony must be a standalone edit".into());
        }
        crate::media::resolve(path.ok_or("harmony requires a project file")?, &mut project)?;
    }
    let mut errors = vec![];
    let mut changes = warnings::Changes::default();
    let mut switched = warnings::Switched::default();
    for (i, op) in edits.into_iter().enumerate() {
        let result = op.and_then(|edit| {
            let name = edit.name();
            let targets = warnings::targets(&edit);
            let next = edit
                .checked(&project)
                .map_err(|e| format!("op {i} ({name}): {e}"))?;
            changes.record(i, targets, &project, &next);
            switched.record(i, name == "effects", &project, &next);
            Ok(next)
        });
        match result {
            Ok(next) => project = next,
            Err(error) => errors.push(error),
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    let mut warnings = changes.finish(original, &project);
    warnings.extend(switched.finish(&project));
    Ok((project, warnings))
}

/// Compare the normalized score only. A resized array is one replacement:
/// shifting indexes aren't a series of edits to different notes.
pub fn diff(before: &Project, after: &Project) -> Vec<Value> {
    fn walk(path: &str, a: &Value, b: &Value, out: &mut Vec<Value>) {
        if a == b {
            return;
        }
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for key in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                    walk(&format!("{path}/{key}"), &a[key], &b[key], out);
                }
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
                for (i, (left, right)) in x.iter().zip(y).enumerate() {
                    walk(&format!("{path}/{i}"), left, right, out);
                }
            }
            _ => out.push(json!({"path":path,"before":a,"after":b})),
        }
    }
    let mut out = vec![];
    walk("", &json!(before), &json!(after), &mut out);
    out
}

/// Put each listed layer into `group`, or take it out of the one it is in.
fn regroup(project: &mut Project, layers: &[String], group: Option<&str>) -> Result<(), String> {
    if layers.is_empty() || layers.len() > model::MAX_LAYERS {
        return Err(format!(
            "layers: expected 1..={} layer ids, got {}",
            model::MAX_LAYERS,
            layers.len()
        ));
    }
    for id in layers {
        let layer = target(project, id)?;
        if group.is_none() && layer.group.is_none() {
            return Err(format!("layers: {id} is in no group"));
        }
        layer.group = group.map(str::to_owned);
    }
    Ok(())
}

pub(crate) fn target<'a>(project: &'a mut Project, id: &str) -> Result<&'a mut Layer, String> {
    let known = layer_ids(project);
    project
        .layers
        .iter_mut()
        .find(|l| l.id == id)
        .ok_or_else(|| {
            format!(
                "layer: unknown layer: {}; the layers are {known}",
                model::clip(id)
            )
        })
}

pub(crate) fn layer_ids(project: &Project) -> String {
    model::names(project.layers.iter().map(|l| l.id.as_str()))
}

/// The params `set` takes, by group: what each `set` error lists.
/// `Param::lane_only` holds the rest.
pub(crate) const SET_LAYER: [&str; 9] = [
    "gain",
    "gain_db",
    "pan",
    "width",
    "bass_mono_hz",
    "tone",
    "space",
    "mute",
    "voice",
];
/// `SET_LAYER` without `voice`: the allowed list `values` shows, since
/// `values.voice` is refused on its own (resetting the patch is not a
/// per-entry change) rather than listed as if it were ordinary.
pub(crate) const VALUES_LAYER: [&str; 8] = [
    "gain",
    "gain_db",
    "pan",
    "width",
    "bass_mono_hz",
    "tone",
    "space",
    "mute",
];
pub(crate) const SET_SYNTH: [&str; 19] = [
    "lfo_hz",
    "lfo_depth",
    "lfo_target",
    "lfo_wave",
    "detune_cents",
    "drive",
    "attack_ms",
    "release_ms",
    "thickness",
    "pwm",
    "cutoff_hz",
    "resonance",
    "pulse_width",
    "filter_mode",
    "osc_wave",
    "lfo2_hz",
    "lfo2_depth",
    "lfo2_wave",
    "lfo2_target",
];
pub(crate) const SET_DRUM: [&str; 8] = [
    "noise",
    "strike",
    "damping",
    "decay_ms",
    "tune_semitones",
    "body",
    "sweep_semitones",
    "sweep_ms",
];

pub(crate) fn gain_db_limits() -> (f64, f64) {
    // Include the smallest positive subnormal; zero has no numeric dB value.
    (20. * f64::from_bits(1).log10(), 20. * 2_f64.log10())
}

fn gain_from_db(value: &Value, current: f64) -> Result<f64, String> {
    if value.as_str() == Some("silence") {
        return Ok(0.);
    }
    let (min, max) = gain_db_limits();
    // Check before exponentiation: an out-of-range input can round to a boundary.
    let db = value
        .as_f64()
        .filter(|db| (min..=max).contains(db))
        .ok_or_else(|| {
            format!("value: gain_db expected a number in {min}..={max} or \"silence\"")
        })?;
    // Reapplying a reported level must not introduce a rounding-only revision.
    if current > 0. && db == 20. * current.log10() {
        return Ok(current);
    }
    // The advertised endpoints are exact even if powf rounds outward.
    if db == max {
        return Ok(2.);
    }
    if db == min {
        return Ok(f64::from_bits(1));
    }
    let gain = 10_f64.powf(db / 20.);
    if !(gain > 0. && gain <= 2.) {
        return Err("value: gain_db must convert to a positive gain at most 2".into());
    }
    Ok(gain)
}

fn relative_gain_db(current: f64, by: f64) -> Result<f64, String> {
    if current == 0. || by == 0. {
        return Ok(current);
    }
    let min_gain = f64::from_bits(1);
    let (min_db, max_db) = gain_db_limits();
    let current_db = 20. * current.log10();
    let min = min_db - current_db;
    let max = if current > 1. {
        // Near 2, dividing first or subtracting two dB readings can lose
        // most of the remaining headroom. Subtract in linear units instead.
        20. * ((2. - current) / current).ln_1p() * std::f64::consts::LOG10_E
    } else {
        max_db - current_db
    };
    // Check before multiplying: subnormal rounding can hide an invalid result.
    if !(min..=max).contains(&by) {
        return Err(format!(
            "by: gain_db expected a number in {min}..={max} for the current gain"
        ));
    }
    if by == min {
        return Ok(min_gain);
    }
    if by == max {
        return Ok(2.);
    }
    let factor = 10_f64.powf(by / 20.);
    let gain = if factor.is_normal() {
        current * factor
    } else {
        // Avoid an unrepresentable multiplier (or one rounded as a subnormal).
        // The checked delta is bounded, so each half has a normal multiplier.
        let half = 10_f64.powf(by / 40.);
        (current * half) * half
    };
    // A valid step just inside the cap can round outward in powf. Compute
    // from the remaining headroom in that case, never clamp an invalid step.
    let gain = if gain > 2. {
        2. * 10_f64.powf((by - max) / 20.)
    } else {
        gain
    };
    if !(min_gain..=2.).contains(&gain) {
        return Err("by: gain_db must leave a positive gain at most 2".into());
    }
    Ok(gain)
}

/// One parameter's new value (`value`) or relative change (`by`, only for
/// the params `relative_set` names): the body `set` and each entry of
/// `values` share, so both forms run the same code and cannot drift.
fn apply_param(
    layer: &mut Layer,
    param: &str,
    value: Option<Value>,
    by: Option<Value>,
    // Read by the unknown-parameter arm (`values` names its own allowed
    // list, without `voice`) and the two wrong-voice arms: all three
    // mention `param`, a field name that belongs to the other form and
    // does not exist inside `values`. Every other message here is the
    // same text on both routes and must stay that way.
    in_values: bool,
) -> Result<(), String> {
    let shown = model::clip(param);
    let value = match (value, by) {
        (Some(value), None) => value,
        (None, Some(by)) => {
            let delta = by.as_f64().filter(|n| n.is_finite()).ok_or_else(|| {
                format!(
                    "by: {shown} expected a number, got {}",
                    crate::schema::kind(&by)
                )
            })?;
            match param {
                "gain_db" => layer.gain = relative_gain_db(layer.gain, delta)?,
                "tone" => {
                    // A sum just outside the range can round to 1.
                    // Subtract the larger operand for an exact
                    // comparison near the upper limit.
                    if layer.tone.min(delta) > 1. - layer.tone.max(delta) {
                        return Err("by: tone must stay in 0..=1".into());
                    }
                    if delta != 0. {
                        layer.tone += delta;
                    }
                }
                _ => {
                    return Err(format!(
                        "by: relative set only supports param gain_db or tone, got {shown}"
                    ));
                }
            }
            // Validation and lock checks are shared with absolute edits.
            return Ok(());
        }
        (Some(_), Some(_)) => {
            let expected = match param {
                "tone" => "a number in 0..=1",
                "gain_db" => "a number in dB or \"silence\"",
                _ => return Err(format!("param: {shown} requires `value` without `by`")),
            };
            return Err(format!(
                "{shown} requires exactly one of `value` ({expected}) or numeric `by`, not both"
            ));
        }
        (None, None) => {
            return Err(match param {
                "gain_db" | "tone" => "missing field `value` or numeric `by`",
                _ => "missing field `value`",
            }
            .into());
        }
    };
    let voice = layer.voice.clone();
    let got = &value;
    let number = || {
        value.as_f64().ok_or_else(|| {
            format!(
                "value: {shown} expected number, got {}",
                crate::schema::kind(got)
            )
        })
    };
    // `"auto"` removes an optional value; it is never stored.
    let optional = || match value.as_f64() {
        Some(n) => Ok(Some(n)),
        None if value.as_str() == Some("auto") => Ok(None),
        None => Err(format!(
            "value: {shown} expected number or \"auto\", got {}",
            crate::schema::kind(got)
        )),
    };
    // `param:` names the plain form's own field; `values` has no such
    // field, so it drops the prefix the way the unknown-parameter arm
    // below already does for the same reason.
    let voice_prefix = if in_values { "" } else { "param: " };
    let synths = if param == "pulse_width" {
        "poly or velvet"
    } else {
        "poly, round or velvet"
    };
    let patch = layer.synth.as_mut().ok_or_else(|| {
        format!("{voice_prefix}{shown} expected a {synths} voice; this layer's voice is {voice}")
    });
    let drum = layer.drum.as_mut().ok_or_else(|| {
        format!(
            "{voice_prefix}{shown} expected a thump, rim or tick voice; this layer's voice is {voice}"
        )
    });
    let choice = |allowed: &str| {
        format!(
            "value: {shown} expected {allowed}, got {}",
            crate::schema::kind(got)
        )
    };
    let words = |values: &[&str]| format!("a string, one of {}", values.join(", "));
    match param {
        "gain" => layer.gain = number()?,
        "gain_db" => layer.gain = gain_from_db(&value, layer.gain)?,
        "pan" => layer.pan = number()?,
        "width" => layer.width = number()?,
        "bass_mono_hz" => layer.bass_mono_hz = number()?,
        "tone" => layer.tone = number()?,
        "space" => layer.space = number()?,
        "mute" => {
            layer.mute = value
                .as_bool()
                .ok_or_else(|| choice("boolean (true or false)"))?
        }
        "voice" => {
            let voice = value
                .as_str()
                .ok_or_else(|| choice(&format!("voice name: {}", words(&model::VOICES))))?;
            if voice != layer.voice {
                layer.voice = voice.into();
                layer.synth = Synth::for_voice(voice);
                layer.drum = Drum::for_voice(voice);
            }
        }
        "lfo_hz" => patch?.lfo_hz = number()?,
        "lfo_depth" => patch?.lfo_depth = number()?,
        "lfo_target" => {
            let patch = patch?;
            patch.lfo_target = serde_json::from_value(value.clone())
                .map_err(|_| choice(&words(&model::TARGETS)))?
        }
        "lfo_wave" => {
            let patch = patch?;
            patch.lfo_wave =
                serde_json::from_value(value.clone()).map_err(|_| choice(&words(&model::WAVES)))?
        }
        "detune_cents" => patch?.detune_cents = number()?,
        "drive" => patch?.drive = number()?,
        "attack_ms" => patch?.attack_ms = number()?,
        "release_ms" => patch?.release_ms = number()?,
        "thickness" => patch?.thickness = Some(number()?),
        "pwm" => patch?.pwm = Some(number()?),
        "cutoff_hz" => patch?.cutoff_hz = optional()?,
        "resonance" => patch?.resonance = optional()?,
        "pulse_width" => patch?.pulse_width = optional()?,
        "filter_mode" => {
            let patch = patch?;
            patch.filter_mode = serde_json::from_value(value.clone())
                .map_err(|_| choice(&words(&model::FILTER_MODES)))?
        }
        "osc_wave" => {
            let patch = patch?;
            patch.osc_wave = serde_json::from_value(value.clone())
                .map_err(|_| choice(&words(&model::OSC_WAVES)))?
        }
        "lfo2_hz" => patch?.lfo2_hz = number()?,
        "lfo2_depth" => patch?.lfo2_depth = number()?,
        "lfo2_wave" => {
            let patch = patch?;
            patch.lfo2_wave =
                serde_json::from_value(value.clone()).map_err(|_| choice(&words(&model::WAVES)))?
        }
        "lfo2_target" => {
            let patch = patch?;
            patch.lfo2_target = serde_json::from_value(value.clone())
                .map_err(|_| choice(&words(&model::TARGETS)))?
        }
        "noise" => drum?.noise = number()?,
        "strike" => drum?.strike = number()?,
        "damping" => drum?.damping = number()?,
        "decay_ms" => drum?.decay_ms = number()?,
        "tune_semitones" => drum?.tune_semitones = number()?,
        "body" => drum?.body = number()?,
        "sweep_semitones" => drum?.sweep_semitones = number()?,
        "sweep_ms" => drum?.sweep_ms = number()?,
        _ if let Some(lane) = Param::lane_only(param) => {
            let spec = lane.spec();
            if !spec.voices.contains(&voice.as_str()) {
                return Err(format!(
                    "{voice_prefix}{shown} needs one of {}; this layer's voice is {voice}",
                    spec.voices.join(", ")
                ));
            }
            let value = number()?;
            model::range(param, value, spec.min, spec.max)?;
            if let Some(g) = layer
                .gestures
                .iter()
                .find(|g| g.links.iter().any(|l| l.param == lane))
            {
                return Err(format!(
                    "{voice_prefix}{shown} is moved by gesture {}; change that gesture, or remove it first",
                    g.id
                ));
            }
            let point = crate::control::Point {
                beat: 0.,
                value,
                curve: Default::default(),
                c1: None,
                c2: None,
            };
            match layer.lanes.iter_mut().find(|l| l.param == lane) {
                Some(l) if l.points.len() > 1 => {
                    return Err(format!(
                        "{voice_prefix}{shown} moves in a lane of {} points; replace it with the lane op, or remove_lane first",
                        l.points.len()
                    ));
                }
                Some(l) => l.points = vec![point],
                None => layer.lanes.push(Lane {
                    param: lane,
                    points: vec![point],
                }),
            }
        }
        _ => {
            // A note's fields are not layer settings: point at
            // the op that changes them.
            let hint = match param {
                "vel" | "velocity" => {
                    ". A note's velocity is not a layer setting: use the velocity op ({\"op\":\"velocity\",\"layer\",\"start\",\"end\",\"delta\"}) or modify one note"
                }
                "key" | "pitch" | "note" | "beat" | "len" | "length" => {
                    ". A note's key, beat and len are not layer settings: use the modify op ({\"op\":\"modify\",\"layer\",\"index\",\"note\"}); the length op changes the score's length"
                }
                _ => "",
            };
            if in_values {
                return Err(format!(
                    "unknown parameter: {}; allowed: {}, {} (poly, round, velvet) and {} (thump, rim, tick), or a send, insert or other name under set.lane in `phyzome params`{hint}",
                    shown_or_empty(param),
                    VALUES_LAYER.join(", "),
                    SET_SYNTH.join(", "),
                    SET_DRUM.join(", ")
                ));
            }
            return Err(format!(
                "param: unknown parameter: {shown}; allowed: {}, {} (poly, round, velvet) and {} (thump, rim, tick), or a send, insert or other name under set.lane in `phyzome params`{hint}",
                SET_LAYER.join(", "),
                SET_SYNTH.join(", "),
                SET_DRUM.join(", ")
            ));
        }
    }
    Ok(())
}

/// `model::clip(s)`, with an empty result (an empty `values` entry name,
/// or a parameter name forwarded from one) shown as `""` instead of
/// vanishing from the message; every other name is unchanged.
fn shown_or_empty(s: &str) -> String {
    let c = model::clip(s);
    if c.is_empty() { "\"\"".into() } else { c }
}

/// `{"op":"set","layer":L,"values":{PARAM: VALUE or {"by": N}, ...}}`: every
/// entry applied in the order written, all or nothing with the op (an op
/// already runs on a private copy of the project, so a later failure here
/// leaves it unused).
///
/// `here` is this layer's `layers[i] (id)`, the same text the plain `set`
/// route gets from the project-wide validation every op goes through
/// (`model::at`, read from `Project::validate`'s per-layer loop), or
/// `None` if the caller could not resolve the layer's index. It is used
/// only on the range check below: that is the one place where the plain
/// route also carries a layer locator (added there by the same deferred,
/// project-wide validation, after `apply_to` returns), because every
/// other message here — an unknown or malformed entry, a rejected
/// `voice`, a parameter forwarded to `apply_param` before any value was
/// ever assigned — is also unlocated on the plain route: `apply_param`
/// runs with no layer index there either, so making its own messages
/// carry one here would make the two routes name the same mistake
/// differently instead of alike.
fn apply_values(layer: &mut Layer, input: ValuesInput, here: Option<&str>) -> Result<(), String> {
    let entries = match input {
        ValuesInput::Object(entries) => entries,
        ValuesInput::Other(v) => {
            return Err(format!(
                "values: expected an object, got {}",
                crate::schema::kind(&v)
            ));
        }
    };
    if entries.is_empty() {
        return Err("values: expected at least one entry".into());
    }
    let mut seen = std::collections::HashSet::new();
    for (key, _) in &entries {
        if !seen.insert(key.as_str()) {
            return Err(format!("values.{}: duplicate key", shown_or_empty(key)));
        }
    }
    if seen.contains("gain") && seen.contains("gain_db") {
        return Err("values.gain_db: gain and gain_db both set the layer's gain".into());
    }
    for (key, raw) in entries {
        let shown = shown_or_empty(&key);
        if key == "voice" {
            return Err(format!(
                "values.{shown}: voice resets the patch; use a standalone set op"
            ));
        }
        let (value, by) = match raw {
            ValuesInput::Object(map) => {
                if let Some((extra, _)) = map.iter().find(|(k, _)| k.as_str() != "by") {
                    return Err(format!(
                        "values.{shown}: unknown field `{}`; an entry object allows only `by`",
                        model::clip(extra)
                    ));
                }
                let mut by = map
                    .into_iter()
                    .filter(|(k, _)| k.as_str() == "by")
                    .map(|(_, v)| v);
                let Some(first) = by.next() else {
                    return Err(format!(
                        "values.{shown}: expected a value, or {{\"by\": number}}"
                    ));
                };
                if by.next().is_some() {
                    return Err(format!("values.{shown}: duplicate field `by`"));
                }
                (None, Some(first.into_value()))
            }
            other => (Some(other.into_value()), None),
        };
        apply_param(layer, &key, value, by, true).map_err(|e| format!("values.{shown}: {e}"))?;
        // apply_param leaves range checks to the shared validation that
        // every edit goes through once, after the whole op; call it here
        // too so an out-of-range absolute value names its own entry, the
        // way every other refusal in this op does, instead of surfacing
        // later as an unprefixed, layer-level message. Carry `here` as
        // well, the same locator that later, deferred validation would
        // add, so this early check does not drop it. A `values` entry can
        // only change the layer's own controls, never a note or an
        // automation point, so this checks only those controls instead of
        // the whole layer: the automation and note checks (the costly
        // part on a layer with many notes) still run once, after the
        // whole op, in the project-wide validation every edit goes
        // through.
        layer.validate_controls().map_err(|e| match here {
            Some(h) => format!("{h}: values.{shown}: {e}"),
            None => format!("values.{shown}: {e}"),
        })?;
    }
    Ok(())
}

/// Ends a note where the next on its key starts, if it would still sound and
/// one of the two is new. On a legato layer it ends just before, since a note
/// that joins another is not struck. Two that start together stay an overlap,
/// for the caller to refuse.
pub(crate) fn cut_earlier<'a>(
    old: &'a mut [Note],
    new: impl Iterator<Item = &'a mut Note>,
    legato: bool,
) {
    let mut notes: Vec<(bool, &mut Note)> = old.iter_mut().map(|n| (false, n)).collect();
    notes.extend(new.map(|n| (true, n)));
    notes.sort_by_key(|(_, n)| (n.key, model::tick(n.beat)));
    for i in 1..notes.len() {
        let (fresh, key, beat) = (notes[i].0, notes[i].1.key, notes[i].1.beat);
        let (new, old) = &mut notes[i - 1];
        if old.key != key || !(fresh || *new) || model::tick(old.beat) >= model::tick(beat) {
            continue;
        }
        let gap = if legato {
            (2. / f64::from(model::PPQ)).min((beat - old.beat) / 2.)
        } else {
            0.
        };
        // Two new notes may join on purpose; anything else is struck.
        let joins = fresh && *new;
        let from = if joins { beat } else { beat - gap };
        if old.beat + old.len > from + 1e-12 {
            let to = beat - gap;
            old.len = to - old.beat;
            while old.beat + old.len > to {
                old.len = old.len.next_down();
            }
        }
    }
}

/// Most rows one `notes` op accepts.
pub(crate) const MAX_NOTE_ROWS: usize = 1024;

/// Where one of a `notes` op's new notes came from: its row, and, in a
/// chord, its key's place in the chord's array.
#[derive(Clone, Copy)]
struct Loc {
    row: usize,
    chord: Option<usize>,
}

impl Loc {
    /// `rows[row][slot]`, or `rows[row][2][k]` for a chord's key: where
    /// this note's problem in the named slot (0 beat, 1 len, 2 key, 3 vel)
    /// lives.
    fn slot(&self, s: model::Slot) -> String {
        match s {
            model::Slot::Beat => format!("rows[{}][0]", self.row),
            model::Slot::Len => format!("rows[{}][1]", self.row),
            model::Slot::Vel => format!("rows[{}][3]", self.row),
            model::Slot::Key => self.key(),
        }
    }

    /// This note's own identity (not a particular slot): its row, and its
    /// key's place in the chord, for overlaps and other whole-note problems.
    fn key(&self) -> String {
        match self.chord {
            Some(k) => format!("rows[{}][2][{k}]", self.row),
            None => format!("rows[{}][2]", self.row),
        }
    }
}

/// `v` as a MIDI key (0..=127), at `label`, the same range `note_problem`
/// and the schema's `note_row` both use.
fn located_key(label: &str, v: &Value) -> Result<u8, String> {
    v.as_u64()
        .filter(|n| *n <= 127)
        .and_then(|n| u8::try_from(n).ok())
        .ok_or_else(|| {
            format!(
                "{label}: key must be an integer in 0..=127, got {}",
                crate::schema::kind(v)
            )
        })
}

/// `v` as a velocity (1..=127), at `label`.
fn located_vel(label: &str, v: &Value) -> Result<u8, String> {
    v.as_u64()
        .filter(|n| (1..=127).contains(n))
        .and_then(|n| u8::try_from(n).ok())
        .ok_or_else(|| {
            format!(
                "{label}: vel must be an integer in 1..=127, got {}",
                crate::schema::kind(v)
            )
        })
}

/// `{"op":"notes","layer":L,"rows":[[beat,len,key,vel], ...]}`: every row
/// is what a separate `insert` would take, with `key` either a single MIDI
/// key or a chord (a non-empty array of distinct keys, sharing the row's
/// beat, len and vel). Every row is checked, and every new note validated
/// against the others (new and existing) before any of them is kept, so an
/// invalid row, including the last, leaves the layer untouched; every
/// problem names the row (and, in a chord, the key) it came from, the
/// other side of an overlap named `notes[N]` if it already existed.
fn apply_notes(layer: &mut Layer, beats: f64, rows: Vec<Value>, cut: bool) -> Result<(), String> {
    if !(1..=MAX_NOTE_ROWS).contains(&rows.len()) {
        return Err(format!(
            "rows: expected 1..={MAX_NOTE_ROWS} rows, got {}",
            rows.len()
        ));
    }
    let mut new: Vec<(Loc, Note)> = vec![];
    for (i, row) in rows.into_iter().enumerate() {
        let items = match row.as_array() {
            Some(items) if items.len() == 4 => items,
            Some(items) => {
                return Err(format!(
                    "rows[{i}]: expected exactly [beat, len, key, vel] (4 entries), got {} entries",
                    items.len()
                ));
            }
            None => {
                return Err(format!(
                    "rows[{i}]: expected exactly [beat, len, key, vel] (4 entries), got {}",
                    crate::schema::kind(&row)
                ));
            }
        };
        let number = |slot: usize, name: &str| -> Result<f64, String> {
            items[slot].as_f64().ok_or_else(|| {
                format!(
                    "rows[{i}][{slot}]: {name} must be a number, got {}",
                    crate::schema::kind(&items[slot])
                )
            })
        };
        let beat = number(0, "beat")?;
        let len = number(1, "len")?;
        let vel = located_vel(&format!("rows[{i}][3]"), &items[3])?;
        let keys: Vec<(Option<usize>, u8)> = match &items[2] {
            Value::Array(ks) => {
                if ks.is_empty() {
                    return Err(format!("rows[{i}][2]: a chord needs at least one key"));
                }
                let mut seen = std::collections::HashSet::new();
                let mut out = Vec::with_capacity(ks.len());
                for (k, v) in ks.iter().enumerate() {
                    let key = located_key(&format!("rows[{i}][2][{k}]"), v)?;
                    if !seen.insert(key) {
                        return Err(format!(
                            "rows[{i}][2][{k}]: duplicate key {key} in the chord"
                        ));
                    }
                    out.push((Some(k), key));
                }
                out
            }
            v => vec![(None, located_key(&format!("rows[{i}][2]"), v)?)],
        };
        for (chord, key) in keys {
            let loc = Loc { row: i, chord };
            let note = Note {
                beat,
                len,
                key,
                vel,
            };
            if let Some((slot, why)) = model::note_problem(&note, beats) {
                return Err(format!("{}: {why}", loc.slot(slot)));
            }
            new.push((loc, note));
        }
    }
    if cut {
        let legato = layer.performance.is_some_and(|p| p.legato);
        let added = new.iter_mut().map(|(_, note)| note);
        cut_earlier(&mut layer.notes, added, legato);
    }
    // Overlap, against the layer's existing notes and against each other;
    // the other side of an overlap is named `notes[N]` if it already
    // existed, by its row (and chord key) if it is new.
    let mut spans: Vec<(u8, u32, u32, Option<Loc>, usize)> = layer
        .notes
        .iter()
        .enumerate()
        .map(|(n, note)| {
            (
                note.key,
                model::tick(note.beat),
                model::tick(note.beat + note.len),
                None,
                n,
            )
        })
        .collect();
    spans.extend(new.iter().enumerate().map(|(n, (loc, note))| {
        (
            note.key,
            model::tick(note.beat),
            model::tick(note.beat + note.len),
            Some(*loc),
            n,
        )
    }));
    spans.sort_by_key(|s| (s.0, s.1, s.2));
    if let Some(w) = spans
        .windows(2)
        .find(|w| w[0].0 == w[1].0 && w[0].2 > w[1].1)
    {
        let label = |s: &(u8, u32, u32, Option<Loc>, usize)| match s.3 {
            Some(loc) => loc.key(),
            None => format!("notes[{}]", s.4),
        };
        // Name whichever side is new first, so a new note's own row leads.
        let (a, b) = if w[0].3.is_none() && w[1].3.is_some() {
            (&w[1], &w[0])
        } else {
            (&w[0], &w[1])
        };
        return Err(format!(
            "overlapping notes on the same MIDI key: {} and {} both hold key {} at the same tick",
            label(a),
            label(b),
            a.0
        ));
    }
    for (_, note) in new {
        layer.notes.push(note);
    }
    Ok(())
}

impl Edit {
    fn checked(self, before: &Project) -> Result<Project, String> {
        // Even a failing op can mutate before validation or the lock check.
        // Only publish successful snapshots to the rest of this batch.
        let mut project = before.clone();
        let unlock = match &self {
            Self::Unlock { id } => Some(id.clone()),
            _ => None,
        };
        self.apply_to(&mut project)?;
        if memory::empty(&project.memory) {
            project.memory = None;
        }
        project.validate()?;
        memory::check_locks(before, &project, unlock.as_deref())?;
        Ok(project)
    }

    fn apply_to(self, project: &mut Project) -> Result<(), String> {
        match self {
            Self::Harmony(part) => {
                let spec = crate::new::LayerSpec::harmony(part.id.clone(), part.gain, part.pan);
                Self::AddLayer(spec).apply_to(project)?;
                project.validate()?;
                let clips = part.generate(project)?;
                target(project, &part.id)?.clips = clips;
            }
            Self::Duck { layer, settings } => target(project, &layer)?.duck = Some(settings),
            Self::ClearDuck { layer } => target(project, &layer)?.duck = None,
            Self::Effects {
                layer,
                off,
                on,
                remove,
            } => switches::switch(target(project, &layer)?, &off, &on, &remove)?,
            Self::Group { layers, group } => {
                target(project, &group)?;
                regroup(project, &layers, Some(&group))?;
            }
            Self::ClearGroup { layers } => regroup(project, &layers, None)?,
            Self::VoiceProcessing { layer, settings } => {
                target(project, &layer)?.voice_processing = Some(settings)
            }
            Self::ClearVoiceProcessing { layer } => {
                let layer = target(project, &layer)?;
                if layer.voice != "audio" {
                    return Err("clear_voice_processing requires voice audio".into());
                }
                layer.voice_processing = None;
            }
            Self::Resonators {
                layer,
                modes,
                resonator_key,
            } => {
                let layer = target(project, &layer)?;
                layer.resonators = Some(modes);
                layer.resonator_key = resonator_key;
            }
            Self::ClearResonators { layer } => {
                let layer = target(project, &layer)?;
                layer.resonators = None;
                layer.resonator_key = None;
            }
            Self::Continuous { layer, settings } => {
                target(project, &layer)?.continuous = Some(settings)
            }
            Self::ClearContinuous { layer } => target(project, &layer)?.continuous = None,
            Self::Clip { layer, change } => {
                let bpm = project.bpm;
                let beats = project.beats;
                let points = project.tempo_map.clone();
                let layer = target(project, &layer)?;
                if layer.voice != "audio" {
                    return Err("clip edits require voice audio".into());
                }
                change.apply(
                    &mut layer.clips,
                    crate::tempo::Clock::new(bpm, &points, beats),
                )?;
            }
            Self::Set(SetOp {
                layer,
                param,
                value,
                by,
                values,
            }) => {
                if values.is_some() && (param.is_some() || value.is_some() || by.is_some()) {
                    return Err("values: param, value and by may not appear beside values".into());
                }
                // Resolved before `target` takes the only mutable borrow,
                // from the same search `target` does, so `apply_values`
                // can carry the plain route's `layers[i] (id)` locator.
                let index = project.layers.iter().position(|l| l.id == layer);
                let layer = target(project, &layer)?;
                match values {
                    Some(values) => {
                        let here = index.map(|i| model::at("layers", i, &layer.id));
                        apply_values(layer, values, here.as_deref())?
                    }
                    None => {
                        // Decoding `SetOp` already refuses neither being
                        // present; this is defensive, never actually hit.
                        let param = param.ok_or("missing field `param` or `values`")?;
                        apply_param(layer, &param, value, by, false)?;
                    }
                }
            }
            Self::Insert { layer, note } => target(project, &layer)?.notes.push(note),
            Self::Notes { layer, rows, cut } => {
                let beats = project.beats;
                apply_notes(target(project, &layer)?, beats, rows, cut)?;
            }
            Self::Modify { layer, index, note } => {
                let layer = target(project, &layer)?;
                let count = layer.notes.len();
                *layer
                    .notes
                    .get_mut(index)
                    .ok_or_else(|| unknown_index(index, count))? = note;
            }
            Self::Remove { layer, index } => {
                let layer = target(project, &layer)?;
                if index >= layer.notes.len() {
                    return Err(unknown_index(index, layer.notes.len()));
                }
                layer.notes.remove(index);
            }
            Self::Automation { layer, points } => target(project, &layer)?.automation = points,
            Self::Lane { layer, lane } => {
                let layer = target(project, &layer)?;
                if let Some(old) = layer.lanes.iter_mut().find(|v| v.param == lane.param) {
                    *old = lane;
                } else {
                    layer.lanes.push(lane);
                }
            }
            Self::RemoveLane { layer, param } => {
                let layer = target(project, &layer)?;
                let i = layer
                    .lanes
                    .iter()
                    .position(|v| v.param == param)
                    .ok_or_else(|| {
                        let lanes: Vec<&str> = layer.lanes.iter().map(|l| l.param.id()).collect();
                        format!(
                            "param: unknown lane {}; this layer's lanes are [{}]",
                            param.id(),
                            lanes.join(", ")
                        )
                    })?;
                layer.lanes.remove(i);
            }
            Self::Gesture { layer, gesture } => {
                let layer = target(project, &layer)?;
                if let Some(old) = layer.gestures.iter_mut().find(|v| v.id == gesture.id) {
                    *old = gesture;
                } else {
                    layer.gestures.push(gesture);
                }
            }
            Self::RemoveGesture { layer, id } => {
                let layer = target(project, &layer)?;
                let i = layer
                    .gestures
                    .iter()
                    .position(|v| v.id == id)
                    .ok_or_else(|| {
                        format!(
                            "id: unknown gesture {:?}; this layer's gestures are [{}]",
                            model::clip(&id),
                            model::names(layer.gestures.iter().map(|g| g.id.as_str()))
                        )
                    })?;
                layer.gestures.remove(i);
            }
            Self::Performance { layer, performance } => {
                target(project, &layer)?.performance =
                    (performance != Performance::default()).then_some(performance);
            }
            Self::ClearPerformance { layer } => target(project, &layer)?.performance = None,
            Self::Velocity {
                layer,
                start,
                end,
                delta,
                delta_to,
            } => {
                if !(0. <= start && start < end && end <= project.beats) {
                    return Err(format!(
                        "start, end: expected 0 <= start < end <= project beats ({}), got start {start}, end {end}",
                        project.beats
                    ));
                }
                let mut found = false;
                for (i, note) in target(project, &layer)?.notes.iter_mut().enumerate() {
                    if (start..end).contains(&note.beat) {
                        found = true;
                        let (a, b) = (f64::from(delta), f64::from(delta_to.unwrap_or(delta)));
                        let delta =
                            (a + (b - a) * (note.beat - start) / (end - start)).round() as i8;
                        note.vel = note.vel.checked_add_signed(delta).ok_or_else(|| {
                            format!(
                                "delta: velocity outside 1..=127: notes[{i}] has vel {} and delta is {delta}",
                                note.vel
                            )
                        })?;
                    }
                }
                if !found {
                    return Err(format!(
                        "start, end: no onsets in velocity window [{start}, {end}) on layer {layer}"
                    ));
                }
            }
            Self::Video(video) => project.video = Some(video),
            Self::ClearVideo {} => project.video = None,
            Self::Tempo { bpm, tempo_map } => {
                project.bpm = bpm;
                project.tempo_map = tempo_map;
            }
            Self::Section { section } => project.memory.get_or_insert_default().section(section),
            Self::RemoveSection { id } => {
                let sections = &mut project.memory.get_or_insert_default().sections;
                let index = sections.iter().position(|s| s.id == id).ok_or_else(|| {
                    format!(
                        "id: unknown section {:?}; the sections are [{}]",
                        model::clip(&id),
                        ids(sections.iter().map(|s| s.id.as_str()))
                    )
                })?;
                sections.remove(index);
            }
            Self::Capture {
                id,
                layer,
                start,
                end,
            } => memory::capture(project, id, &layer, start, end)?,
            Self::Replay(replay) => replay.apply(project)?,
            Self::RemoveMotif { id } => {
                let motifs = &mut project.memory.get_or_insert_default().motifs;
                let index = motifs.iter().position(|m| m.id == id).ok_or_else(|| {
                    format!(
                        "id: unknown motif {:?}; the motifs are [{}]",
                        model::clip(&id),
                        ids(motifs.iter().map(|m| m.id.as_str()))
                    )
                })?;
                motifs.remove(index);
            }
            Self::Lock { lock } => project.memory.get_or_insert_default().locks.push(lock),
            Self::Unlock { id } => {
                let locks = &mut project.memory.get_or_insert_default().locks;
                let index = locks.iter().position(|l| l.id == id).ok_or_else(|| {
                    format!(
                        "id: unknown lock {:?}; the locks are [{}]",
                        model::clip(&id),
                        ids(locks.iter().map(|l| l.id.as_str()))
                    )
                })?;
                locks.remove(index);
            }
            Self::Preferences { preferences } => {
                project.memory.get_or_insert_default().preferences = Some(preferences)
            }
            Self::ResetPreferences {} => project.memory.get_or_insert_default().preferences = None,
            Self::Pattern { pattern } => crate::pattern::apply(project, pattern)?,
            Self::Chop { chop } => crate::chop::apply(project, chop)?,
            Self::Groove(groove) => crate::groove::apply(project, groove)?,
            Self::AddLayer(spec) => {
                unlocked(project, "add a layer", "requires the same layers")?;
                if let Some(i) = project.layers.iter().position(|l| l.id == spec.id) {
                    return Err(format!(
                        "id: invalid or duplicate layer id: {:?} is already used by layers[{i}]; choose a new id",
                        spec.id
                    ));
                }
                if project.layers.len() >= model::MAX_LAYERS {
                    return Err(format!(
                        "expected 1..={} layers: this project already has {}; remove one first",
                        model::MAX_LAYERS,
                        project.layers.len()
                    ));
                }
                project.layers.push(spec.layer()?);
            }
            Self::RemoveLayer { layer } => {
                target(project, &layer)?;
                // Before validation, which would blame the lock's own layer.
                // Sections and motifs name no layer, so they stay as they are.
                unlocked(
                    project,
                    &format!("remove layer {layer}"),
                    "requires the same layers",
                )?;
                if project.layers.len() == 1 {
                    return Err(format!(
                        "layer: cannot remove {layer}, the only layer: a project needs at least one; add_layer another first"
                    ));
                }
                project.layers.retain(|l| l.id != layer);
            }
            Self::Length { beats } => {
                unlocked(
                    project,
                    "change the length",
                    "protects tempo, length and seed",
                )?;
                project.beats = beats
            }
        }
        Ok(())
    }
}

fn ids<'a>(items: impl Iterator<Item = &'a str>) -> String {
    model::names(items)
}

/// Any lock keeps the set of layers, the length, the tempo and the seed.
fn unlocked(project: &Project, what: &str, rule: &str) -> Result<(), String> {
    match project.memory.as_ref().and_then(|m| m.locks.first()) {
        None => Ok(()),
        Some(lock) => {
            let scope = match &lock.layer {
                Some(layer) => format!(
                    "a {} lock on layer {layer}",
                    memory::KINDS[lock.kind as usize]
                ),
                None => format!(
                    "a {} lock on every layer",
                    memory::KINDS[lock.kind as usize]
                ),
            };
            Err(format!(
                "cannot {what}: lock {} {rule} ({scope}; any lock keeps the layers, length, tempo and seed); {}",
                lock.id,
                memory::remedy(&lock.id)
            ))
        }
    }
}

fn unknown_index(index: usize, count: usize) -> String {
    if count == 0 {
        format!("index: unknown note index {index}: the layer has no notes")
    } else {
        format!(
            "index: unknown note index {index}: the layer has {count} notes, indexes 0..={}",
            count - 1
        )
    }
}
