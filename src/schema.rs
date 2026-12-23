//! `schema [NAME]`: JSON Schema (2020-12) for the project format and for the
//! JSON input of every command, built from the constants and catalogs the
//! validators themselves read, so the description cannot drift from the code
//! without a test noticing.
//!
//! Only a small subset of keywords is used (`KEYWORDS`). Rules that subset
//! cannot state (one field depending on another, references to ids, byte
//! lengths) are written as `$comment` beginning `cross-field:` on the field
//! they concern, and collected in `NOTES`.
//!
//! `explain` reuses the same schema to say where a refused input is wrong
//! when serde refuses it: serde reports a line and column, an agent needs the
//! field, where it is and what is allowed. It only describes a refusal; it
//! never decides one.
use crate::{
    chop,
    control::{self, Param},
    edit, groove, memory, model, new, pattern, recipes, timing,
};
use serde_json::{Map, Value, json};

mod examples;
mod explain;
pub(crate) use explain::{explain, kind, recover_batch};

/// The longest capture `preview` allows, in frames (32 s at 48 kHz); its
/// module's tests compare this with its own constants.
const PREVIEW_FRAMES: u64 = 32 * 48_000;

pub(crate) const DIALECT: &str = "https://json-schema.org/draft/2020-12/schema";

/// Every keyword the schemas use. Annotations (`title`, `description`,
/// `default`, `examples`, `$comment`) never affect validity.
pub(crate) const KEYWORDS: [&str; 30] = [
    "$schema",
    "$defs",
    "$ref",
    "$comment",
    "title",
    "description",
    "default",
    "examples",
    "type",
    "const",
    "enum",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "prefixItems",
    "minItems",
    "maxItems",
    "uniqueItems",
    "minProperties",
    "maxProperties",
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "minLength",
    "maxLength",
    "pattern",
    "oneOf",
    "allOf",
    "not",
];

/// Constraints beyond the keyword subset, in words. Each also sits as a
/// `cross-field:` `$comment` on the field it concerns.
const NOTES: [&str; 28] = [
    "Relative set: by changes the current base value after earlier ops. Tone must stay in 0..=1. A gain_db step preserves silence; positive gain must stay representable in (0,2].",
    "Harmony: standalone edit on an unlocked project. Use an unsplit forward clip without motion except optional snap. Require min_midi <= max_midi, 1..=256 usable notes and shifts within ±48 semitones. Skipped notes leave gaps.",
    "Voice processing: only on audio layers. Supply at least one threshold or ceiling. Replacing settings bypasses omitted processors; clear_voice_processing bypasses both.",
    "Clips: only audio layers may have clips; audio takes no notes, synth, drum or performance. Place each clip with exactly one of start (seconds) or beat; optional beat_offset_frames (beat only) adds 48 kHz frames after the beat. Source from < to. Round source endpoints to 48 kHz frames, divide their span by the integral of speed(t) / stretch(t) over normalized output time t from 0 to 1, then round to frames. Pitch does not affect duration. Playback must span at least one frame and fit the score. Each fade is at most the playback duration. Total playback per layer is at most 1800 seconds.",
    "Clip curves: [] disables the curve and uses the corresponding scalar. Otherwise 2..=64 points override the scalar with linear interpolation. The at fractions of output time must increase strictly from 0 to 1.",
    "Clip edits: index names an existing clip after earlier edits. Move uses exactly one of start or beat and clears beat_offset_frames. Split strictly inside playback, outside fades. Split and repeat keep a beat-placed clip's beat and set beat_offset_frames, so the pieces stay joined when the tempo changes. Add, split and repeat must leave at most 2048 clips on the layer and 4096 in the project. Set changes at least one property.",
    "Duck: the sidechain must name a different existing layer; its signal is taken pre-duck.",
    "Continuous: only on poly, round or velvet. Each noise stream counts the full score against the combined gate budget.",
    "Integers: every field of type integer must be written as an integer literal (1, not 1.0 or 1e0). A standard JSON Schema validator accepts 1.0 as an integer; PHYZOME does not.",
    "Patterns use only ^, $, character classes and {m,n} counts, so any regular-expression engine reads them the same way.",
    "maxLength counts characters; the title is limited to 256 UTF-8 bytes and must contain something other than whitespace and no control characters. Reference titles in preferences: 1..=128 bytes, no outer spaces or control characters, distinct.",
    "Ids are unique within their list: layers, gestures of a layer, sections, motifs, locks, preference tags (across prefer and avoid), markers.",
    "References must exist: a layer named by an edit, lock, pattern held, recipe or request; a note index; a lane, gesture, section, motif or lock to remove; a take name.",
    "Length: at most 360 seconds on the tempo map (6 × bpm beats at constant tempo). A print writes one stem per layer and the mix, 288000 bytes a second each; more than 3 GiB together is refused. Every note ends by beats (beat + len, on MIDI ticks of 1/480 beat, at least one tick long); automation, lane and gesture points, sections, motifs and lock windows lie within it. Notes on one layer may not overlap on the same key. Summed note lengths are at most 10800 seconds, before and after rounding to ticks.",
    "Voice: a synth patch only on poly, round or velvet (thickness and pwm on velvet only, and then required; pulse_width on poly and velvet only); a drum patch only on thump, rim or tick. Look up (op,id) in `phyzome params` controls for set fields, lane targets (including gesture links) and non-default performance fields. Audio takes no performance settings.",
    "Curves: automation (CC1) points increase on distinct MIDI ticks; lane and gesture points increase on distinct 48 kHz frames, the last point is linear (curve omitted), c1 and c2 come with bezier only and bezier needs both. CC1, lanes and gestures use beat anchors and interpolate in elapsed frames between mapped anchors. One writer (lane or gesture link) per parameter per layer. A link's from and to differ.",
    "Totals per project: 16384 notes, 8192 automation points, 16384 lane and gesture points, 1024 motif notes.",
    "Locks: time locks need start and end and may omit layer; layer locks take no start or end; other kinds take both or neither. A lock blocks tempo, length and seed changes and adding or removing layers.",
    "Preferences: at least one of references, prefer or avoid is nonempty.",
    "new: exactly one of beats or bars; beats_per_bar only with bars; bars × beats_per_bar at most 6 × bpm.",
    "pattern: exactly one source (key, chord or held, held naming another layer); key takes octaves 1; range low <= high and at least one source pitch inside it; start < end <= beats, step and both ends on the 480 PPQ grid, at most 8192 slots; gate × step at least one tick; vary < vel <= 127 - vary; with X in rhythm, accent > vel + vary; euclid hits <= steps, steps >= 1; custom order indexes below the number of sounding keys.",
    "chop: a line holds tokens SLICE/STEPS (one step without /STEPS), - for a rest, then in any order r (reverse), t (tape stop, without r or *), p-3 (semitones), v0.5 (gain, resulting clip gain in 0..=4) and *8 (a roll of 2..=64 hits; ^ or _ bends it an octave up or down, < or > swells or fades it). A slice number counts steps at bpm from from, or indexes at; a name is a key of names. It replaces this recording's clips on the layer that start inside the passage.",
    "velocity, replay: the resulting vel stays in 1..=127 and transposed keys in 0..=127; replay omit indexes are distinct and leave at least one note.",
    "Windows: start < end in velocity, groove, capture, sections, suggest (from < at < beats), audition and preview (end at most the score's beats); fit bpm_min <= bpm_max; marker at and fade_seconds at most seconds; seconds at least one frame (1/48000 s); preview window 0.1..16 s and at most 32 s with loops, edits in frame order inside the capture, live only with paced.",
    "audition: match, aligned and gap_seconds only with compare; omit gap_seconds when aligned. Solo and mute name layers of the score once each and leave one to hear.",
    "recipes: layer, start, end, values only with an id; start and end only for timed recipes, 0 <= start < end <= 1800; values names depend on the recipe; bpm, ranges and points only for gain_ranges, which also needs layer and either values.gain or points. The query is at most 4096 bytes without points.",
    "take mix: layers maps layer ids of the base to take names (or @current) of the same tempo, length and seed.",
    "@PATH (reading a JSON argument from a file): the path must name a plain file with exactly one link, not a symbolic link.",
];

fn num(min: f64, max: f64) -> Value {
    json!({"type": "number", "minimum": min, "maximum": max})
}
fn above(min: f64) -> Value {
    json!({"type": "number", "exclusiveMinimum": min})
}
fn number() -> Value {
    json!({"type": "number"})
}
fn int(min: i64, max: u64) -> Value {
    json!({"type": "integer", "minimum": min, "maximum": max})
}
fn string() -> Value {
    json!({"type": "string"})
}
fn boolean() -> Value {
    json!({"type": "boolean"})
}
fn strings(values: &[&str]) -> Value {
    json!({"type": "string", "enum": values})
}
fn rf(name: &str) -> Value {
    json!({"$ref": format!("#/$defs/{name}")})
}
fn list(items: Value, min: usize, max: Option<usize>) -> Value {
    let mut v = json!({"type": "array", "items": items});
    if min > 0 {
        v["minItems"] = min.into();
    }
    if let Some(max) = max {
        v["maxItems"] = max.into();
    }
    v
}
/// Effects that `off` can name.
fn effects() -> Value {
    let names = strings(&crate::switches::names());
    with(list(names, 0, None), "uniqueItems", true)
}
fn object(props: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut properties = Map::new();
    for (k, v) in props {
        properties.insert(k.into(), v);
    }
    json!({"type": "object", "properties": properties, "required": required,
           "additionalProperties": false})
}
fn with(mut v: Value, key: &str, value: impl Into<Value>) -> Value {
    v[key] = value.into();
    v
}
fn cross(v: Value, text: &str) -> Value {
    with(v, "$comment", format!("cross-field: {text}"))
}
fn doc(v: Value, text: &str) -> Value {
    with(v, "description", text)
}
fn dflt(v: Value, default: impl Into<Value>) -> Value {
    with(v, "default", default)
}
fn limits(table: &model::Limits, name: &str) -> Value {
    let (min, max) = model::limit(table, name);
    num(min, max)
}
fn bass_mono() -> Value {
    dflt(
        json!({"oneOf": [{"type": "number", "const": 0}, num(model::BASS_MONO_HZ[0], model::BASS_MONO_HZ[1])]}),
        0,
    )
}
fn beats() -> Value {
    cross(
        num(1. / f64::from(model::PPQ), model::MAX_BEATS),
        "at most 360 seconds before the tail, including tempo changes",
    )
}
fn video_props() -> Vec<(&'static str, Value)> {
    vec![
        (
            "path",
            doc(
                cross(
                    json!({"type":"string","minLength":1,"maxLength":crate::video::MAX_PATH_BYTES}),
                    "nonempty components of ASCII letters, digits, . _ - and internal spaces; no trailing dots, traversal or Windows device names",
                ),
                "Video path relative to the project directory, using / separators. Metadata only; see guide delivery.",
            ),
        ),
        (
            "offset_ms",
            doc(
                int(i32::MIN.into(), i32::MAX as u64),
                "Signed milliseconds added to elapsed score time to seek the video.",
            ),
        ),
    ]
}

fn tempo_map() -> Value {
    let point = object(
        vec![
            (
                "beat",
                cross(
                    num(0., model::MAX_BEATS),
                    "strictly increasing within the score",
                ),
            ),
            (
                "bpm",
                cross(
                    num(model::BPM[0], model::BPM[1]),
                    "must match base bpm at beat zero; score at most 360 seconds",
                ),
            ),
            (
                "curve",
                cross(
                    dflt(strings(&["step", "ramp"]), "step"),
                    "ramp requires a following point",
                ),
            ),
        ],
        &["beat", "bpm"],
    );
    list(point, 0, Some(crate::tempo::MAX_POINTS))
}
fn id(text: &str) -> Value {
    cross(rf("id"), text)
}

/// A lane or gesture point whose value lies in `min..=max`: the shared
/// `native_point` with the value's range added.
fn native_point(min: f64, max: f64) -> Value {
    json!({"allOf": [rf("native_point"), {"properties": {"value": num(min, max)}}]})
}

fn native_point_def() -> Value {
    object(
        vec![
            (
                "beat",
                cross(
                    num(0., model::MAX_BEATS),
                    "at most the score's beats; increasing on distinct 48 kHz frames",
                ),
            ),
            (
                "value",
                doc(number(), "the range depends on the param or use; see allOf"),
            ),
            (
                "curve",
                cross(
                    dflt(strings(&control::CURVES), "linear"),
                    "the last point's curve is linear (omit it); bezier needs c1 and c2",
                ),
            ),
            (
                "c1",
                cross(num(0., 1.), "only, and required, with curve bezier"),
            ),
            (
                "c2",
                cross(num(0., 1.), "only, and required, with curve bezier"),
            ),
        ],
        &["beat", "value"],
    )
}

/// One branch per native parameter, so each value range is exact.
fn per_param(make: impl Fn(Param, f64, f64) -> Value) -> Value {
    let branches: Vec<Value> = Param::ALL
        .iter()
        .map(|p| {
            let spec = p.spec();
            make(*p, spec.min, spec.max)
        })
        .collect();
    json!({"oneOf": branches})
}

fn layer_spec_props() -> Vec<(&'static str, Value)> {
    let defaulted = |name| {
        let (min, max) = model::limit(model::LAYER_LIMITS, name);
        doc(
            num(min, max),
            "default: the voice's default (schema new: defaults)",
        )
    };
    vec![
        ("id", id("unique among the project's layers")),
        ("voice", strings(&model::VOICES)),
        ("gain", defaulted("gain")),
        (
            "pan",
            dflt(limits(model::LAYER_LIMITS, "pan"), new::DEFAULT_PAN),
        ),
        ("tone", defaulted("tone")),
        ("space", defaulted("space")),
    ]
}

fn resonator_key() -> Value {
    let [min, max] = model::RESONATOR_KEY;
    num(min, max)
}

fn defs() -> Map<String, Value> {
    let mut d = Map::new();
    let mut def = |name: &str, v: Value| {
        d.insert(name.into(), v);
    };
    def(
        "id",
        doc(
            json!({"type": "string", "pattern": model::ID_PATTERN}),
            "a lowercase letter, then up to 31 lowercase letters, digits or _",
        ),
    );
    def(
        "note",
        cross(
            object(
                vec![
                    (
                        "beat",
                        cross(
                            num(0., model::MAX_BEATS),
                            "before the score's (or motif's) beats",
                        ),
                    ),
                    (
                        "len",
                        cross(
                            with(above(0.), "maximum", model::MAX_BEATS),
                            "at least one MIDI tick (1/480 beat) once start and end round to ticks; beat + len at most the beats",
                        ),
                    ),
                    ("key", int(0, 127)),
                    ("vel", int(1, 127)),
                ],
                &["beat", "len", "key", "vel"],
            ),
            "notes on the same key of one layer may not overlap",
        ),
    );
    def(
        "note_row",
        cross(
            json!({
                "type": "array",
                "prefixItems": [
                    cross(
                        num(0., model::MAX_BEATS),
                        "before the score's (or motif's) beats",
                    ),
                    cross(
                        with(above(0.), "maximum", model::MAX_BEATS),
                        "at least one MIDI tick (1/480 beat) once start and end round to ticks; beat + len at most the beats",
                    ),
                    doc(
                        json!({"oneOf": [int(0, 127), with(list(int(0, 127), 1, None), "uniqueItems", true)]}),
                        "a single MIDI key, or a chord: a nonempty array of distinct keys (each 0..=127), sharing this row's beat, len and vel",
                    ),
                    int(1, 127),
                ],
                "items": false,
                "minItems": 4,
                "maxItems": 4,
            }),
            "notes on the same key of one layer may not overlap",
        ),
    );
    def("native_point", native_point_def());
    def(
        "cc1_point",
        object(
            vec![
                (
                    "beat",
                    cross(
                        num(0., model::MAX_BEATS),
                        "at most the score's beats; increasing on distinct MIDI ticks",
                    ),
                ),
                ("value", num(0., 1.)),
            ],
            &["beat", "value"],
        ),
    );
    def(
        "lane",
        cross(
            per_param(|p, min, max| {
                object(
                    vec![
                        ("param", json!({"const": p.id()})),
                        (
                            "points",
                            list(native_point(min, max), 1, Some(control::MAX_CURVE)),
                        ),
                    ],
                    &["param", "points"],
                )
            }),
            "the param must be available on the layer's voice; one lane or gesture link per param per layer",
        ),
    );
    def(
        "link",
        cross(
            per_param(|p, min, max| {
                object(
                    vec![
                        ("param", json!({"const": p.id()})),
                        ("from", num(min, max)),
                        ("to", cross(num(min, max), "differs from from")),
                    ],
                    &["param", "from", "to"],
                )
            }),
            "the param must be available on the layer's voice; one lane or gesture link per param per layer",
        ),
    );
    def(
        "gesture",
        object(
            vec![
                ("id", id("unique among the layer's gestures")),
                (
                    "points",
                    list(native_point(0., 1.), 1, Some(control::MAX_CURVE)),
                ),
                ("links", list(rf("link"), 1, None)),
            ],
            &["id", "points", "links"],
        ),
    );
    let mut synth: Vec<(&str, Value)> = model::SYNTH_LIMITS
        .iter()
        .map(|(name, min, max)| {
            let v = num(*min, *max);
            let v = match *name {
                "thickness" | "pwm" => cross(v, "velvet only, and required on velvet"),
                "pulse_width" => cross(v, "poly and velvet only"),
                "lfo2_hz" => dflt(v, 1),
                "lfo2_depth" => dflt(v, 0),
                _ => v,
            };
            (*name, v)
        })
        .collect();
    synth.push(("lfo_target", strings(&model::TARGETS)));
    synth.push(("lfo_wave", strings(&model::WAVES)));
    synth.push(("filter_mode", dflt(strings(&model::FILTER_MODES), "low")));
    synth.push(("osc_wave", dflt(strings(&model::OSC_WAVES), "default")));
    synth.push(("lfo2_wave", dflt(strings(&model::WAVES), "sine")));
    synth.push(("lfo2_target", dflt(strings(&model::TARGETS), "filter")));
    def(
        "synth",
        doc(
            object(
                synth,
                &[
                    "lfo_hz",
                    "lfo_depth",
                    "lfo_target",
                    "lfo_wave",
                    "detune_cents",
                    "drive",
                    "attack_ms",
                    "release_ms",
                ],
            ),
            "the patch of a poly, round or velvet layer; omit it for the voice's defaults",
        ),
    );
    let fields = model::VOICE_PROCESSING_LIMITS
        .iter()
        .map(|&(name, min, max)| (name, num(min, max)))
        .collect();
    def(
        "voice_processing",
        with(object(fields, &[]), "minProperties", 1),
    );
    let fields = model::RESONATOR_LIMITS
        .iter()
        .map(|&(name, min, max)| (name, num(min, max)))
        .collect();
    def(
        "resonator",
        object(fields, &["frequency_hz", "amplitude", "decay_ms"]),
    );
    def(
        "resonators",
        list(rf("resonator"), 1, Some(model::MAX_RESONATORS)),
    );
    let drum: Vec<(&str, Value)> = model::DRUM_LIMITS
        .iter()
        .map(|(name, min, max)| {
            let v = num(*min, *max);
            let v = match *name {
                "sweep_semitones" => dflt(v, 0),
                "sweep_ms" => dflt(v, model::SWEEP_MS),
                _ => v,
            };
            (*name, v)
        })
        .collect();
    // The sweep is left out of a file at its default.
    let names: Vec<&str> = model::DRUM_LIMITS
        .iter()
        .map(|(n, ..)| *n)
        .filter(|n| !n.starts_with("sweep_"))
        .collect();
    def(
        "drum",
        doc(
            object(drum, &names),
            "the patch of a thump, rim or tick layer; omit it for the voice's defaults",
        ),
    );
    let catalog = control::Performance::catalog();
    let mut performance = vec![];
    for (name, spec) in catalog.as_object().unwrap() {
        let voices = spec["voices"].as_array().unwrap();
        let v = match (spec["min"].as_f64(), spec["max"].as_f64()) {
            _ if spec["unit"] == "integer" => dflt(
                int(spec["min"].as_i64().unwrap(), spec["max"].as_u64().unwrap()),
                spec["default"].clone(),
            ),
            (Some(min), Some(max)) => dflt(num(min, max), spec["default"].clone()),
            _ => dflt(boolean(), false),
        };
        let v = if voices.len() < model::VOICES.len() {
            let names: Vec<&str> = voices.iter().filter_map(Value::as_str).collect();
            cross(
                v,
                &format!(
                    "anything but the default only on {}{}",
                    names.join(", "),
                    match name.as_str() {
                        "glide_ms" => "; nonzero only with legato",
                        "lfo_start" => "; nonzero only with lfo_restart",
                        _ => "",
                    }
                ),
            )
        } else {
            v
        };
        performance.push((name.as_str(), v));
    }
    def("performance", object(performance, &[]));
    def("clip", clip_def());
    def("clip_edit", clip_edit_def());
    def(
        "continuous",
        object(
            vec![
                ("color", strings(&["white", "pink", "brown"])),
                ("seed", int(0, u32::MAX.into())),
            ],
            &["color", "seed"],
        ),
    );
    def(
        "duck",
        object(
            vec![
                (
                    "layer",
                    doc(
                        id("a different existing layer, sampled pre-duck"),
                        "The pre-duck sidechain source.",
                    ),
                ),
                ("drop_db", limits(model::DUCK_LIMITS, "drop_db")),
                ("attack_ms", limits(model::DUCK_LIMITS, "attack_ms")),
                ("release_ms", limits(model::DUCK_LIMITS, "release_ms")),
                (
                    "also",
                    cross(
                        list(rf("id"), 0, Some(model::MAX_ALSO)),
                        "different existing layers, none of them a group, this layer or layer",
                    ),
                ),
                ("length_ms", limits(model::DUCK_LIMITS, "length_ms")),
            ],
            &["layer", "drop_db", "attack_ms", "release_ms"],
        ),
    );
    def(
        "layer",
        object(
            vec![
                ("id", id("unique among the project's layers")),
                (
                    "voice",
                    cross(
                        strings(&model::VOICES),
                        "decides which patches and controls are allowed; audio takes no notes, synth, drum or performance",
                    ),
                ),
                ("gain", limits(model::LAYER_LIMITS, "gain")),
                ("pan", limits(model::LAYER_LIMITS, "pan")),
                ("width", dflt(limits(model::LAYER_LIMITS, "width"), 1)),
                ("bass_mono_hz", bass_mono()),
                ("tone", limits(model::LAYER_LIMITS, "tone")),
                ("space", limits(model::LAYER_LIMITS, "space")),
                ("mute", boolean()),
                ("synth", cross(rf("synth"), "only on poly, round or velvet")),
                (
                    "resonators",
                    cross(rf("resonators"), "only on thump, rim or tick"),
                ),
                ("drum", cross(rf("drum"), "only on thump, rim or tick")),
                (
                    "resonator_key",
                    cross(resonator_key(), "only with resonators"),
                ),
                ("performance", rf("performance")),
                ("duck", rf("duck")),
                (
                    "group",
                    cross(
                        id("an existing layer with voice group"),
                        "not on a layer with voice group itself",
                    ),
                ),
                (
                    "voice_processing",
                    cross(rf("voice_processing"), "only on audio"),
                ),
                ("off", effects()),
                (
                    "continuous",
                    cross(rf("continuous"), "only on poly, round or velvet"),
                ),
                (
                    "clips",
                    cross(
                        list(rf("clip"), 0, Some(model::MAX_LAYER_CLIPS)),
                        "nonempty only on audio; at most 1800 seconds of combined playback; 4096 clips in the whole project",
                    ),
                ),
                (
                    "lanes",
                    cross(list(rf("lane"), 0, None), "one writer per param"),
                ),
                (
                    "gestures",
                    cross(
                        list(rf("gesture"), 0, None),
                        "unique gesture ids; one writer per param",
                    ),
                ),
                (
                    "notes",
                    cross(
                        list(rf("note"), 0, Some(model::MAX_NOTES)),
                        "16384 notes in the whole project",
                    ),
                ),
                (
                    "automation",
                    cross(
                        list(rf("cc1_point"), 0, Some(model::MAX_AUTOMATION)),
                        "8192 automation points in the whole project",
                    ),
                ),
            ],
            &[
                "id",
                "voice",
                "gain",
                "pan",
                "tone",
                "space",
                "mute",
                "notes",
                "automation",
            ],
        ),
    );
    let window = |what: &str| -> [(&'static str, Value); 2] {
        [
            (
                "start",
                cross(num(0., model::MAX_BEATS), &format!("below end; {what}")),
            ),
            (
                "end",
                cross(
                    with(above(0.), "maximum", model::MAX_BEATS),
                    &format!("above start; {what}"),
                ),
            ),
        ]
    };
    let [start, end] = window("end at most the score's beats");
    def(
        "section",
        object(
            vec![("id", id("unique among sections")), start, end],
            &["id", "start", "end"],
        ),
    );
    def(
        "motif",
        object(
            vec![
                ("id", id("unique among motifs")),
                (
                    "beats",
                    cross(
                        with(above(0.), "maximum", model::MAX_BEATS),
                        "at most the score's beats; notes end by it",
                    ),
                ),
                (
                    "notes",
                    cross(
                        list(rf("note"), 1, Some(memory::MOTIF_NOTES)),
                        "1024 motif notes in total",
                    ),
                ),
            ],
            &["id", "beats", "notes"],
        ),
    );
    let [start, end] = window(
        "end at most the score's beats; time locks need both, layer locks take neither, others both or neither",
    );
    def(
        "lock",
        object(
            vec![
                ("id", id("unique among locks")),
                (
                    "kind",
                    cross(
                        strings(&memory::KINDS),
                        "decides whether layer, start and end are allowed",
                    ),
                ),
                (
                    "layer",
                    id("an existing layer; only time locks may omit it"),
                ),
                start,
                end,
            ],
            &["id", "kind"],
        ),
    );
    let tags = |text: &str| list(id(text), 0, Some(memory::PREFERENCES));
    def(
        "preferences",
        cross(
            object(
                vec![
                    (
                        "references",
                        list(
                            cross(
                                json!({"type": "string", "minLength": 1, "maxLength": 128}),
                                "1..=128 bytes, no control characters or outer spaces, distinct",
                            ),
                            0,
                            Some(memory::PREFERENCES),
                        ),
                    ),
                    ("prefer", tags("distinct across prefer and avoid")),
                    ("avoid", tags("distinct across prefer and avoid")),
                ],
                &[],
            ),
            "at least one list is nonempty",
        ),
    );
    def(
        "memory",
        object(
            vec![
                ("sections", list(rf("section"), 0, Some(memory::SECTIONS))),
                ("motifs", list(rf("motif"), 0, Some(memory::MOTIFS))),
                ("locks", list(rf("lock"), 0, Some(memory::LOCKS))),
                ("preferences", rf("preferences")),
            ],
            &[],
        ),
    );
    def(
        "project",
        object(
            vec![
                (
                    "version",
                    doc(
                        json!({"type": "integer", "const": 1}),
                        "The project FORMAT version, always 1. Not the tool version: that is `version` in the output of `--version` and `schema`.",
                    ),
                ),
                (
                    "saved_by",
                    cross(
                        json!({"type": "string", "minLength": 1, "maxLength": model::SAVED_BY_BYTES}),
                        "visible ASCII without spaces",
                    ),
                ),
                (
                    "title",
                    cross(
                        json!({"type": "string", "minLength": 1, "maxLength": model::TITLE_BYTES}),
                        "at most 256 UTF-8 bytes; not only whitespace; no control characters",
                    ),
                ),
                (
                    "bpm",
                    cross(
                        num(model::BPM[0], model::BPM[1]),
                        "base rate before the first tempo point",
                    ),
                ),
                ("tempo_map", tempo_map()),
                (
                    "video",
                    doc(
                        object(video_props(), &["path", "offset_ms"]),
                        "Optional video reference; does not change the sound.",
                    ),
                ),
                ("beats", beats()),
                ("seed", int(0, u64::MAX)),
                (
                    "layers",
                    cross(
                        list(rf("layer"), 1, Some(model::MAX_LAYERS)),
                        "unique layer ids",
                    ),
                ),
                ("memory", rf("memory")),
            ],
            &["version", "title", "bpm", "beats", "seed", "layers"],
        ),
    );
    def(
        "layer_spec",
        doc(
            object(layer_spec_props(), &["id", "voice"]),
            "A starting layer: no notes; the voice's patch; omitted gain, tone and space take the voice's defaults, pan 0.",
        ),
    );
    def("pattern", pattern_def());
    def("chop", chop_def());
    def("edit_op", edit_op());
    def(
        "marker",
        object(
            vec![
                (
                    "id",
                    cross(
                        json!({"type": "string", "pattern": timing::MARKER_PATTERN}),
                        "unique among markers",
                    ),
                ),
                (
                    "at",
                    cross(
                        num(0., timing::MAX_SECONDS),
                        "seconds from the start, at most seconds",
                    ),
                ),
                ("land", strings(&timing::LANDS)),
            ],
            &["id", "at"],
        ),
    );
    for (name, v) in d.iter_mut() {
        describe_fields(v, name);
    }
    d
}

fn placed(mut schema: Value) -> Value {
    schema["oneOf"] = json!([{"required": ["start"]}, {"required": ["beat"]}]);
    cross(schema, "exactly one of start (seconds) or beat")
}

fn clip_placement() -> [(&'static str, Value); 2] {
    let rule = "exactly one of start or beat; playback must fit the score";
    [
        ("start", cross(num(0., model::MAX_SCORE_SECONDS), rule)),
        ("beat", cross(num(0., model::MAX_BEATS), rule)),
    ]
}

const MAX_CLIP_POINTS: usize = 64;

fn clip_curve(value: Value) -> Value {
    let point = object(
        vec![
            (
                "at",
                cross(num(0., 1.), "strictly increasing; first 0 and last 1"),
            ),
            ("value", value),
        ],
        &["at", "value"],
    );
    let mut curve = list(point, 0, Some(MAX_CLIP_POINTS));
    curve["oneOf"] = json!([{"maxItems": 0}, {"minItems": 2}]);
    cross(
        curve,
        "[] disables the curve; otherwise linearly interpolate over output time, overriding the scalar",
    )
}

fn corrections() -> Value {
    list(int(-150, 150), 0, Some(12_000))
}

fn clip_controls() -> [(&'static str, Value); 12] {
    let ratio = || {
        cross(
            num(1. / 16., 16.),
            "playback must span at least one frame, accommodate each fade and fit the score",
        )
    };
    let pitch = || num(-48., 48.);
    let fade = || {
        cross(
            num(0., model::MAX_SCORE_SECONDS),
            "at most the clip's playback duration",
        )
    };
    [
        ("gain", num(0., 4.)),
        ("speed", ratio()),
        ("pitch", pitch()),
        ("formant_preservation", num(0., 1.)),
        ("stretch", ratio()),
        ("speed_curve", clip_curve(ratio())),
        ("pitch_curve", clip_curve(pitch())),
        (
            "correction_cents",
            cross(
                corrections(),
                "[] disables; otherwise one value per 480 frames of unsplit, forward playback from zero without other motion",
            ),
        ),
        ("stretch_curve", clip_curve(ratio())),
        ("fade_in", fade()),
        ("fade_out", fade()),
        ("reverse", boolean()),
    ]
}

fn clip_from() -> Value {
    cross(
        num(0., 600.),
        "below to; the source interval must play for at least one frame, accommodate each fade and fit the score",
    )
}

fn clip_end() -> Value {
    cross(
        with(above(0.), "maximum", 600.),
        "above from; playback after speed, stretch and frame rounding must span at least one frame and fit the score",
    )
}

fn clip_def() -> Value {
    let hash = || json!({"type": "string", "pattern": "^[0-9a-f]{64}$"});
    let mut fields = vec![
        ("source", hash()),
        ("converted", hash()),
        ("from", dflt(clip_from(), 0)),
        ("to", clip_end()),
        (
            "split_frames",
            cross(
                int(1, model::MAX_FRAME + 1),
                "must agree with the source trim and fit the score",
            ),
        ),
        (
            "tape_offset",
            cross(
                int(0, model::MAX_FRAME),
                "requires split_frames on tape; sum at most 17280000",
            ),
        ),
        (
            "beat_offset_frames",
            cross(
                int(0, model::MAX_FRAME),
                "requires beat, not start; playback from the beat's frame plus this offset must fit the score",
            ),
        ),
    ];
    fields.extend(clip_placement());
    for (name, schema) in clip_controls() {
        let default = match name {
            "reverse" => json!(false),
            "gain" | "speed" | "stretch" => json!(1),
            "speed_curve" | "pitch_curve" | "stretch_curve" | "correction_cents" => json!([]),
            _ => json!(0),
        };
        fields.push((name, dflt(schema, default)));
    }
    placed(object(fields, &["source", "converted", "to"]))
}

fn clip_edit_def() -> Value {
    let indexed = |action: &str| {
        vec![
            ("action", json!({"const": action})),
            (
                "index",
                cross(int(0, 255), "an existing clip after earlier edits"),
            ),
        ]
    };
    let required = &["action", "index"];
    let add = object(
        vec![("action", json!({"const": "add"})), ("clip", rf("clip"))],
        &["action", "clip"],
    );
    let mut reposition = indexed("move");
    reposition.extend(clip_placement());
    let mut trim = indexed("trim");
    trim.extend([("from", clip_from()), ("to", clip_end())]);
    let mut split = indexed("split");
    split.push((
        "at",
        cross(above(0.), "strictly inside playback, outside fades"),
    ));
    let mut repeat = indexed("repeat");
    repeat.push((
        "count",
        cross(int(1, 255), "at most 2048 clips after repeating"),
    ));
    let mut set = indexed("set");
    set.extend(clip_controls());
    let actions = [
        add,
        object(indexed("remove"), required),
        placed(object(reposition, required)),
        object(trim, &["action", "index", "from", "to"]),
        object(split, &["action", "index", "at"]),
        object(repeat, &["action", "index", "count"]),
        with(object(set, required), "minProperties", 3),
    ];
    cross(
        json!({"oneOf": actions}),
        "add and split need room for another clip; set needs at least one control",
    )
}

fn pattern_def() -> Value {
    use pattern::{MAX_CYCLE, defaults as p};
    let p = p();
    let source = "exactly one source: key, chord or held";
    object(
        vec![
            ("layer", id("an existing layer")),
            (
                "start",
                cross(num(0., model::MAX_BEATS), "below end; on the 480 PPQ grid"),
            ),
            (
                "end",
                cross(
                    with(above(0.), "maximum", model::MAX_BEATS),
                    "above start, at most the score's beats; on the 480 PPQ grid",
                ),
            ),
            (
                "step",
                cross(
                    with(above(0.), "maximum", model::MAX_BEATS),
                    "at most the score's beats; on the 480 PPQ grid; at most 8192 slots",
                ),
            ),
            (
                "key",
                cross(int(0, 127), &format!("{source}; key takes octaves 1")),
            ),
            (
                "chord",
                cross(
                    list(int(0, 127), 1, Some(MAX_CYCLE)),
                    &format!("{source}; distinct keys"),
                ),
            ),
            (
                "held",
                id(&format!("{source}; a different, existing layer")),
            ),
            (
                "order",
                cross(
                    dflt(
                        json!({"oneOf": [strings(&pattern::ORDERS), list(int(0, 127), 1, Some(MAX_CYCLE))]}),
                        p["order"].clone(),
                    ),
                    "custom indexes below the number of sounding keys",
                ),
            ),
            (
                "octave",
                cross(
                    dflt(int(-3, 3), p["octave"].clone()),
                    "at least one source pitch stays inside range",
                ),
            ),
            (
                "octaves",
                cross(dflt(int(1, 4), p["octaves"].clone()), "1 with key"),
            ),
            (
                "range",
                cross(
                    dflt(list(int(0, 127), 2, Some(2)), p["range"].clone()),
                    "[low, high]: low <= high, at least one source pitch inside",
                ),
            ),
            ("phase", dflt(strings(&pattern::PHASES), p["phase"].clone())),
            (
                "rhythm",
                dflt(
                    json!({"type": "string", "pattern": pattern::RHYTHM_PATTERN}),
                    p["rhythm"].clone(),
                ),
            ),
            (
                "euclid",
                cross(
                    list(int(0, MAX_CYCLE as u64), 2, Some(2)),
                    "[hits, steps]: hits <= steps, steps at least 1",
                ),
            ),
            ("rotate", dflt(int(0, MAX_CYCLE as u64 - 1), 0)),
            (
                "gate",
                cross(
                    dflt(
                        json!({"type": "number", "exclusiveMinimum": 0, "maximum": 1}),
                        p["gate"].clone(),
                    ),
                    "gate × step rounds to at least one tick",
                ),
            ),
            (
                "vel",
                cross(
                    dflt(int(1, 127), p["vel"].clone()),
                    "vary < vel <= 127 - vary; with X in rhythm, below accent - vary",
                ),
            ),
            (
                "accent",
                cross(
                    dflt(int(1, 127), p["accent"].clone()),
                    "with X in rhythm, above vel + vary",
                ),
            ),
            ("omit", dflt(num(0., 1.), 0)),
            (
                "vary",
                cross(dflt(int(0, 12), 0), "vel ± vary stays in 1..=127"),
            ),
            ("seed", doc(int(0, u64::MAX), "default: the project's seed")),
            ("cut", dflt(boolean(), false)),
        ],
        &["layer", "start", "end", "step"],
    )
}

fn chop_def() -> Value {
    use crate::model::BPM;
    use chop::{LINE_PATTERN, MAX_LINES, MAX_POINTS, MAX_STEPS, NAME_PATTERN, defaults as d};
    let d = d();
    let hash = || json!({"type": "string", "pattern": "^[0-9a-f]{64}$"});
    let seconds = || num(0., 600.);
    let inside = "a slice in use starts from from up to, not including, to";
    object(
        vec![
            ("layer", id("an existing audio layer")),
            ("source", hash()),
            ("converted", hash()),
            (
                "beat",
                cross(
                    dflt(num(0., model::MAX_BEATS), d["beat"].clone()),
                    "below the score's beats",
                ),
            ),
            ("step", dflt(num(1. / 64., 16.), d["step"].clone())),
            (
                "from",
                cross(dflt(seconds(), d["from"].clone()), "at most to"),
            ),
            (
                "to",
                cross(seconds(), "above from; at most the recording's length"),
            ),
            (
                "bpm",
                cross(num(BPM[0], BPM[1]), "slice numbers need bpm or at"),
            ),
            ("at", cross(list(seconds(), 0, Some(MAX_POINTS)), inside)),
            (
                "names",
                cross(
                    json!({"type": "object", "additionalProperties": seconds(), "maxProperties": MAX_POINTS}),
                    &format!("names match {NAME_PATTERN}; {inside}"),
                ),
            ),
            (
                "speed",
                cross(
                    num(1. / 16., 16.),
                    "with p and a bent roll it stays in 1/16..=16",
                ),
            ),
            ("gain", dflt(num(0., 4.), d["gain"].clone())),
            ("fade_in", dflt(num(0., 1.), d["fade_in"].clone())),
            ("fade_out", dflt(num(0., 1.), d["fade_out"].clone())),
            (
                "bar",
                cross(
                    num(1. / 64., MAX_STEPS),
                    "every line fills exactly this many steps",
                ),
            ),
            (
                "pattern",
                cross(
                    list(
                        json!({"type": "string", "pattern": LINE_PATTERN}),
                        1,
                        Some(MAX_LINES),
                    ),
                    "tokens as in guide chop; the lines together end within the score",
                ),
            ),
        ],
        &["layer", "source", "converted", "to", "pattern"],
    )
}

fn op(name: &str, mut props: Vec<(&str, Value)>, required: &[&str]) -> Value {
    props.insert(0, ("op", json!({"const": name})));
    let mut req = vec!["op"];
    req.extend_from_slice(required);
    object(props, &req)
}

pub(crate) fn relative_set(param: &str) -> Option<&'static str> {
    match param {
        "gain_db" => Some(
            "Instead of value, multiply the current gain by 10^(by/20). Silence stays silent; a nonzero result must be representable and at most 2.",
        ),
        "tone" => {
            Some("Instead of value, add by to the current tone. The result must be in 0..=1.")
        }
        _ => None,
    }
}

fn edit_op() -> Value {
    let layer = || ("layer", id("an existing layer"));
    let index = || {
        (
            "index",
            cross(
                int(0, model::MAX_NOTES as u64 - 1),
                "an existing note index of the layer, after earlier ops",
            ),
        )
    };
    let exists = |what: &str| ("id", id(&format!("an existing {what}")));
    let delta = |name: &'static str, what: &str| (name, cross(dflt(int(-128, 127), 0), what));
    // `set`: one branch per param, so each value has its own type and range.
    let mut set = vec![];
    // One property per param (`voice` excluded: it resets the patch and
    // must stay its own op), reused for the `values` branch below.
    let mut values_props: Vec<(&str, Value)> = vec![];
    for (group, needs) in [
        (&edit::SET_LAYER[..], None),
        (
            &edit::SET_SYNTH[..],
            Some(
                "a layer whose voice is poly, round or velvet (thickness and pwm: velvet; pulse_width: poly, velvet)",
            ),
        ),
        (
            &edit::SET_DRUM[..],
            Some("a layer whose voice is thump, rim or tick"),
        ),
    ] {
        for &param in group {
            let value = match param {
                "gain_db" => {
                    let (min, max) = edit::gain_db_limits();
                    doc(
                        json!({"oneOf": [num(min, max), {"type":"string","const":"silence"}]}),
                        "Edit alias for layer gain: 20 * log10(amplitude), or silence for zero. Automation uses gain in amplitude.",
                    )
                }
                "bass_mono_hz" => bass_mono(),
                "mute" => boolean(),
                "voice" => doc(
                    strings(&model::VOICES),
                    "a new voice resets synth and drum to its defaults",
                ),
                "lfo_target" => strings(&model::TARGETS),
                "lfo_wave" => strings(&model::WAVES),
                "cutoff_hz" | "resonance" | "pulse_width" => json!({"oneOf": [
                    limits(model::SYNTH_LIMITS, param),
                    {"type":"string","const":"auto"},
                ]}),
                "filter_mode" => strings(&model::FILTER_MODES),
                "osc_wave" => strings(&model::OSC_WAVES),
                "lfo2_wave" => strings(&model::WAVES),
                "lfo2_target" => strings(&model::TARGETS),
                p if model::LAYER_LIMITS.iter().any(|(n, ..)| *n == p) => {
                    limits(model::LAYER_LIMITS, p)
                }
                p if model::SYNTH_LIMITS.iter().any(|(n, ..)| *n == p) => {
                    limits(model::SYNTH_LIMITS, p)
                }
                p => limits(model::DRUM_LIMITS, p),
            };
            if param != "voice" {
                let entry = match relative_set(param) {
                    Some(rule) => json!({"oneOf": [value.clone(),
                        doc(object(vec![("by", cross(number(), rule))], &["by"]), rule)]}),
                    None => value.clone(),
                };
                // A synth or drum param inside `values` still needs the
                // right voice; the single-param branches carry that need on
                // their own `layer` property (its own example already uses
                // the right voice), but `values` has no room for a note per
                // entry, so it goes here instead.
                let entry = match needs {
                    Some(text) => cross(entry, text),
                    None => entry,
                };
                values_props.push((param, entry));
            }
            let target = match needs {
                Some(text) => ("layer", id(text)),
                None => layer(),
            };
            let mut fields = vec![target, ("param", json!({"const": param})), ("value", value)];
            let branch = if let Some(rule) = relative_set(param) {
                fields.push(("by", doc(cross(number(), rule), rule)));
                let mut branch = op("set", fields, &["layer", "param"]);
                branch["oneOf"] = json!([{"required":["value"]}, {"required":["by"]}]);
                branch
            } else {
                op("set", fields, &["layer", "param", "value"])
            };
            set.push(branch);
        }
    }
    let mut names = vec![];
    for p in control::Param::all_lane_only() {
        let spec = p.spec();
        names.push(p.id());
        let entry = num(spec.min, spec.max);
        values_props.push((
            p.id(),
            if spec.voices.len() == model::VOICES.len() {
                entry
            } else {
                cross(entry, "a layer whose voice is poly, round or velvet")
            },
        ));
    }
    set.push(op(
        "set",
        vec![
            (
                "layer",
                id("an existing layer; poly, round or velvet where `phyzome params` says so"),
            ),
            (
                "param",
                cross(
                    strings(&names),
                    "no gesture and no lane of several points moves it",
                ),
            ),
            (
                "value",
                doc(
                    cross(
                        number(),
                        "within the limits listed for the param under values",
                    ),
                    "Kept as a lane with one point; remove_lane takes it away.",
                ),
            ),
        ],
        &["layer", "param", "value"],
    ));
    set.push(op(
        "set",
        vec![
            layer(),
            (
                "values",
                doc(
                    cross(
                        with(
                            with(object(values_props, &[]), "minProperties", 1),
                            "not",
                            json!({"required": ["gain", "gain_db"]}),
                        ),
                        "not both gain and gain_db",
                    ),
                    "Several parameters of this layer in one op: each entry is what value would be for that param, or {\"by\": number} where a relative form exists.",
                ),
            ),
        ],
        &["layer", "values"],
    ));
    let set = json!({"type": "object", "properties": {"op": {"const": "set"}}, "required": ["op"],
                     "oneOf": set});
    let mut add = layer_spec_props();
    add[0].1 = id("unique among the project's layers");
    let ops = vec![
        set,
        op(
            "clip",
            vec![
                ("layer", id("an existing audio layer")),
                ("change", rf("clip_edit")),
            ],
            &["layer", "change"],
        ),
        op(
            "duck",
            vec![
                ("layer", id("an existing layer to attenuate")),
                ("settings", rf("duck")),
            ],
            &["layer", "settings"],
        ),
        op("clear_duck", vec![layer()], &["layer"]),
        {
            let some = || cross(effects(), "none named twice in the op");
            op(
                "effects",
                vec![layer(), ("off", some()), ("on", some()), ("remove", some())],
                &["layer"],
            )
        },
        op(
            "group",
            vec![
                (
                    "layers",
                    list(id("an existing layer"), 1, Some(model::MAX_LAYERS)),
                ),
                ("group", id("an existing layer with voice group")),
            ],
            &["layers", "group"],
        ),
        op(
            "clear_group",
            vec![(
                "layers",
                list(id("a layer in a group"), 1, Some(model::MAX_LAYERS)),
            )],
            &["layers"],
        ),
        op(
            "voice_processing",
            vec![
                ("layer", id("an existing audio layer")),
                ("settings", rf("voice_processing")),
            ],
            &["layer", "settings"],
        ),
        op(
            "clear_voice_processing",
            vec![("layer", id("an existing audio layer"))],
            &["layer"],
        ),
        op(
            "resonators",
            vec![
                layer(),
                ("modes", rf("resonators")),
                ("resonator_key", resonator_key()),
            ],
            &["layer", "modes"],
        ),
        op("clear_resonators", vec![layer()], &["layer"]),
        op(
            "continuous",
            vec![layer(), ("settings", rf("continuous"))],
            &["layer", "settings"],
        ),
        op("clear_continuous", vec![layer()], &["layer"]),
        op(
            "insert",
            vec![layer(), ("note", rf("note"))],
            &["layer", "note"],
        ),
        op(
            "notes",
            vec![
                layer(),
                ("rows", list(rf("note_row"), 1, Some(edit::MAX_NOTE_ROWS))),
                ("cut", dflt(boolean(), false)),
            ],
            &["layer", "rows"],
        ),
        op(
            "modify",
            vec![layer(), index(), ("note", rf("note"))],
            &["layer", "index", "note"],
        ),
        op("remove", vec![layer(), index()], &["layer", "index"]),
        op(
            "automation",
            vec![
                layer(),
                (
                    "points",
                    list(rf("cc1_point"), 0, Some(model::MAX_AUTOMATION)),
                ),
            ],
            &["layer", "points"],
        ),
        op(
            "lane",
            vec![layer(), ("lane", rf("lane"))],
            &["layer", "lane"],
        ),
        op(
            "remove_lane",
            vec![
                layer(),
                (
                    "param",
                    cross(strings(&params()), "an existing lane of the layer"),
                ),
            ],
            &["layer", "param"],
        ),
        op(
            "gesture",
            vec![layer(), ("gesture", rf("gesture"))],
            &["layer", "gesture"],
        ),
        op(
            "remove_gesture",
            vec![layer(), exists("gesture of the layer")],
            &["layer", "id"],
        ),
        op(
            "performance",
            vec![layer(), ("performance", rf("performance"))],
            &["layer", "performance"],
        ),
        op("clear_performance", vec![layer()], &["layer"]),
        op(
            "velocity",
            vec![
                layer(),
                (
                    "start",
                    cross(
                        num(0., model::MAX_BEATS),
                        "below end; at least one note starts in [start, end)",
                    ),
                ),
                (
                    "end",
                    cross(
                        with(above(0.), "maximum", model::MAX_BEATS),
                        "above start, at most the score's beats",
                    ),
                ),
                (
                    "delta",
                    cross(int(-128, 127), "every changed vel stays in 1..=127"),
                ),
                (
                    "delta_to",
                    cross(int(-128, 127), "every changed vel stays in 1..=127"),
                ),
            ],
            &["layer", "start", "end", "delta"],
        ),
        op(
            "tempo",
            vec![
                (
                    "bpm",
                    cross(num(model::BPM[0], model::BPM[1]), "refused under any lock"),
                ),
                ("tempo_map", tempo_map()),
            ],
            &["bpm"],
        ),
        op("video", video_props(), &["path", "offset_ms"]),
        op("clear_video", vec![], &[]),
        op(
            "length",
            vec![(
                "beats",
                cross(
                    beats(),
                    "every note, curve, section and motif fits; refused under any lock",
                ),
            )],
            &["beats"],
        ),
        op("section", vec![("section", rf("section"))], &["section"]),
        op("remove_section", vec![exists("section")], &["id"]),
        op(
            "capture",
            vec![
                ("id", id("a new motif id")),
                layer(),
                (
                    "start",
                    cross(
                        num(0., model::MAX_BEATS),
                        "below end; no note crosses start or end",
                    ),
                ),
                (
                    "end",
                    cross(
                        with(above(0.), "maximum", model::MAX_BEATS),
                        "above start, at most the score's beats",
                    ),
                ),
            ],
            &["id", "layer", "start", "end"],
        ),
        op(
            "replay",
            vec![
                exists("motif"),
                layer(),
                (
                    "start",
                    cross(
                        num(0., model::MAX_BEATS),
                        "start + the motif's beats at most the score's beats",
                    ),
                ),
                delta("transpose", "every key stays in 0..=127"),
                delta("velocity_delta", "every vel stays in 1..=127"),
                (
                    "omit",
                    cross(
                        dflt(
                            list(int(0, memory::MOTIF_NOTES as u64 - 1), 0, None),
                            json!([]),
                        ),
                        "distinct indexes of the motif's notes; at least one note left",
                    ),
                ),
                ("replace", dflt(boolean(), false)),
            ],
            &["id", "layer", "start"],
        ),
        op("remove_motif", vec![exists("motif")], &["id"]),
        op("lock", vec![("lock", rf("lock"))], &["lock"]),
        op("unlock", vec![exists("lock")], &["id"]),
        op(
            "preferences",
            vec![("preferences", rf("preferences"))],
            &["preferences"],
        ),
        op("reset_preferences", vec![], &[]),
        op("pattern", vec![("pattern", rf("pattern"))], &["pattern"]),
        op("chop", vec![("chop", rf("chop"))], &["chop"]),
        op(
            "groove",
            vec![
                layer(),
                (
                    "start",
                    cross(
                        dflt(num(0., model::MAX_BEATS), 0),
                        "below end; at least one note starts in [start, end)",
                    ),
                ),
                (
                    "end",
                    cross(
                        with(above(0.), "maximum", model::MAX_BEATS),
                        "above start, at most the score's beats",
                    ),
                ),
                (
                    "swing",
                    cross(
                        dflt(num(groove::SWING[0], groove::SWING[1]), groove::SWING[0]),
                        "one of swing above 0.5, late_ms and spread_ms moves a note",
                    ),
                ),
                (
                    "step",
                    cross(
                        dflt(num(groove::STEP[0], groove::STEP[1]), groove::DEFAULT_STEP),
                        "only with swing",
                    ),
                ),
                (
                    "late_ms",
                    cross(
                        dflt(num(groove::LATE_MS[0], groove::LATE_MS[1]), 0),
                        "every note keeps some length",
                    ),
                ),
                (
                    "spread_ms",
                    cross(
                        dflt(num(groove::SPREAD_MS[0], groove::SPREAD_MS[1]), 0),
                        "every note keeps some length",
                    ),
                ),
                ("seed", int(0, u64::MAX)),
            ],
            &["layer"],
        ),
        doc(
            op("add_layer", add, &["id", "voice"]),
            "a new, empty layer at the end, set up as new sets up a starting layer; refused under any lock",
        ),
        doc(
            op(
                "remove_layer",
                vec![("layer", id("an existing layer, not the only one"))],
                &["layer"],
            ),
            "refused under any lock",
        ),
        doc(
            op(
                "harmony",
                vec![
                    ("layer", id("an existing audio layer")),
                    (
                        "index",
                        cross(int(0, 255), "a forward, unsplit clip at original timing"),
                    ),
                    ("id", id("a new audio layer")),
                    ("root", doc(int(0, 11), "Tonic pitch class, C=0.")),
                    (
                        "scale",
                        json!({"type":"string","enum":["major","minor"],"description":"Major or natural minor."}),
                    ),
                    (
                        "interval",
                        json!({"type":"integer","enum":[-15,-14,-13,-12,-11,-10,-9,-8,-7,-6,-5,-4,-3,-2,2,3,4,5,6,7,8,9,10,11,12,13,14,15],"description":"Signed inclusive degree count; 3 is a third up."}),
                    ),
                    (
                        "min_midi",
                        doc(int(0, 127), "Lowest target key, inclusive."),
                    ),
                    ("max_midi", cross(int(0, 127), "at least min_midi")),
                    ("gain", limits(model::LAYER_LIMITS, "gain")),
                    ("pan", limits(model::LAYER_LIMITS, "pan")),
                ],
                &[
                    "layer", "index", "id", "root", "scale", "interval", "min_midi", "max_midi",
                    "gain", "pan",
                ],
            ),
            "Standalone edit. Generate up to 256 aligned voiced clips; requires verified media and no locks. See guide harmony.",
        ),
    ];
    json!({"oneOf": ops})
}

fn params() -> Vec<&'static str> {
    Param::ALL.iter().map(|p| p.id()).collect()
}

/// The common fields of `fit JSON`, `fit FILE JSON` and `deliver`.
fn timing_props() -> Vec<(&'static str, Value)> {
    use timing::*;
    vec![
        (
            "seconds",
            cross(
                json!({"type": "number", "exclusiveMinimum": 0, "maximum": MAX_SECONDS}),
                "at least one frame (1/48000 s)",
            ),
        ),
        ("markers", list(rf("marker"), 0, Some(MAX_MARKERS))),
        (
            "tolerance_ms",
            dflt(num(TOLERANCE_MS[0], TOLERANCE_MS[1]), DEFAULT_TOLERANCE_MS),
        ),
        ("subdivision", dflt(int(1, MAX_SUBDIVISION as u64), 1)),
        ("beats_per_bar", dflt(int(1, MAX_BEATS_PER_BAR as u64), 4)),
        ("land", dflt(strings(&LANDS), "grid")),
    ]
}

fn finish_props(deliver: bool) -> Vec<(&'static str, Value)> {
    use timing::*;
    let lufs = num(TARGET_LUFS[0], TARGET_LUFS[1]);
    vec![
        (
            "gain",
            cross(
                json!({"type":"number","exclusiveMinimum":0}),
                "exact positive linear factor instead of target_lufs; omit both for unity; excludes loudest",
            ),
        ),
        (
            "ceiling_dbtp",
            cross(
                dflt(num(CEILING_DBFS[0], CEILING_DBFS[1]), DEFAULT_CEILING),
                "delivery refuses if the finished level cannot fit this true-peak ceiling, even without a target",
            ),
        ),
        (
            "limiter",
            cross(dflt(boolean(), false), "with loudest it needs target_lufs"),
        ),
        (
            "loudest",
            cross(
                dflt(boolean(), false),
                "true excludes gain, and limiter without target_lufs",
            ),
        ),
        (
            "fade_seconds",
            cross(
                dflt(num(0., MAX_SECONDS), DEFAULT_FADE),
                "at most seconds; the default 1 s shortens to fit",
            ),
        ),
        (
            "target_lufs",
            if deliver {
                cross(
                    lufs,
                    "refused when the requested processing cannot reach the target under both ceilings, unless loudest is true; excludes gain",
                )
            } else {
                lufs
            },
        ),
        ("ceiling_dbfs", {
            let v = doc(
                num(CEILING_DBFS[0], CEILING_DBFS[1]),
                "default -1 when target_lufs is given or loudest is true",
            );
            if deliver {
                cross(
                    v,
                    "refused, never clipped, when the gain to reach target_lufs would pass it, unless loudest is true",
                )
            } else {
                v
            }
        }),
    ]
}

struct Input {
    name: &'static str,
    usage: &'static str,
    root: Value,
}

fn inputs() -> Vec<Input> {
    let mut all = raw_inputs();
    for input in &mut all {
        describe_fields(&mut input.root, input.name);
    }
    all
}

fn raw_inputs() -> Vec<Input> {
    use timing::*;
    let mut fit = timing_props();
    fit.extend([
        (
            "bpm_min",
            cross(
                dflt(num(BPM_SEARCH[0], BPM_SEARCH[1]), DEFAULT_BPM_SEARCH[0]),
                "at most bpm_max",
            ),
        ),
        (
            "bpm_max",
            cross(
                dflt(num(BPM_SEARCH[0], BPM_SEARCH[1]), DEFAULT_BPM_SEARCH[1]),
                "at least bpm_min",
            ),
        ),
        (
            "bpm_step",
            dflt(json!({"type": "number", "enum": BPM_STEPS}), 1),
        ),
        ("count", dflt(int(1, MAX_COUNT as u64), DEFAULT_COUNT)),
    ]);
    let mut fit_file = timing_props();
    fit_file.extend(finish_props(false));
    let mut deliver = timing_props();
    deliver.extend(finish_props(true));
    deliver.push(("overwrite", dflt(boolean(), false)));
    let tag = |text: &str| cross(list(string(), 0, None), text);
    let window = [
        ("start", cross(num(0., model::MAX_BEATS), "below end")),
        (
            "end",
            cross(
                with(above(0.), "maximum", model::MAX_BEATS),
                "above start, at most the score's beats",
            ),
        ),
    ];
    vec![
        Input {
            name: "project",
            usage: "a project FILE: what inspect prints and new, edit and import write",
            root: rf("project"),
        },
        Input {
            name: "new",
            usage: "new FILE JSON",
            root: doc(
                object(
                    vec![
                        (
                            "title",
                            cross(
                                json!({"type": "string", "minLength": 1, "maxLength": model::TITLE_BYTES}),
                                "at most 256 UTF-8 bytes; not only whitespace; no control characters",
                            ),
                        ),
                        (
                            "bpm",
                            cross(
                                num(model::BPM[0], model::BPM[1]),
                                "the length is at most 6 × bpm beats",
                            ),
                        ),
                        ("beats", cross(beats(), "exactly one of beats or bars")),
                        (
                            "bars",
                            cross(
                                int(1, model::MAX_BEATS as u64),
                                "exactly one of beats or bars; bars × beats_per_bar at most 6 × bpm",
                            ),
                        ),
                        (
                            "beats_per_bar",
                            cross(
                                dflt(
                                    int(1, u64::from(new::MAX_BEATS_PER_BAR)),
                                    new::DEFAULT_BEATS_PER_BAR,
                                ),
                                "only with bars",
                            ),
                        ),
                        ("seed", dflt(int(0, u64::MAX), new::DEFAULT_SEED)),
                        (
                            "layers",
                            cross(
                                list(rf("layer_spec"), 1, Some(model::MAX_LAYERS)),
                                "unique ids",
                            ),
                        ),
                    ],
                    &["title", "bpm", "layers"],
                ),
                "A new project with no notes. The length is beats (fit JSON's score_beats) or bars × beats_per_bar.",
            ),
        },
        Input {
            name: "edit",
            usage: "edit FILE JSON [--if-match HASH] and diff FILE JSON: one op or an array of ops",
            root: json!({"oneOf": [rf("edit_op"), list(rf("edit_op"), 1, Some(edit::MAX_EDITS))]}),
        },
        Input {
            name: "recipes",
            usage: "recipes [JSON]",
            root: object(
                vec![
                    (
                        "id",
                        cross(
                            strings(&recipes::ids()),
                            "the other fields must suit the chosen recipe",
                        ),
                    ),
                    (
                        "kind",
                        doc(
                            string(),
                            "a filter; recipe kinds are instrument, fx, gesture, groove, motif, level",
                        ),
                    ),
                    ("role", doc(string(), "a filter")),
                    ("character", doc(string(), "a filter")),
                    ("tags", tag("a filter: every tag must match")),
                    (
                        "match_values",
                        json!({"type": "object", "additionalProperties": {"type": "number"}}),
                    ),
                    ("layer", id("only with id")),
                    (
                        "start",
                        cross(
                            num(0., recipes::MAX_BEATS),
                            "only with id, timed recipes only; below end",
                        ),
                    ),
                    (
                        "end",
                        cross(
                            with(above(0.), "maximum", recipes::MAX_BEATS),
                            "only with id, timed recipes only; above start",
                        ),
                    ),
                    (
                        "values",
                        cross(
                            json!({"type": "object", "additionalProperties": {"type": "number"}}),
                            "only with id; the names, and their ranges, are each recipe's own (its values in the recipes output)",
                        ),
                    ),
                    (
                        "bpm",
                        cross(num(model::BPM[0], model::BPM[1]), "gain_ranges only"),
                    ),
                    (
                        "ranges",
                        cross(
                            list(
                                object(
                                    vec![
                                        (
                                            "start",
                                            cross(num(0., model::MAX_SCORE_SECONDS), "below end"),
                                        ),
                                        (
                                            "end",
                                            cross(
                                                with(
                                                    above(0.),
                                                    "maximum",
                                                    model::MAX_SCORE_SECONDS,
                                                ),
                                                "above start; with its fade, within the score",
                                            ),
                                        ),
                                    ],
                                    &["start", "end"],
                                ),
                                1,
                                Some(recipes::MAX_RANGES),
                            ),
                            "gain_ranges only; in order and apart with their fades",
                        ),
                    ),
                    (
                        "points",
                        cross(
                            list(native_point(0., 2.), 1, Some(control::MAX_CURVE)),
                            "gain_ranges only: the layer's existing gain lane",
                        ),
                    ),
                ],
                &[],
            ),
        },
        Input {
            name: "suggest",
            usage: "suggest FILE JSON",
            root: object(
                vec![
                    ("layer", id("an existing layer")),
                    ("from", cross(num(0., model::MAX_BEATS), "below at")),
                    (
                        "at",
                        cross(
                            with(above(0.), "maximum", model::MAX_BEATS),
                            "above from, below the score's beats",
                        ),
                    ),
                    (
                        "range",
                        cross(
                            list(int(0, 127), 2, Some(2)),
                            "[low, high], low <= high, at most 36 apart",
                        ),
                    ),
                ],
                &["layer", "from", "at", "range"],
            ),
        },
        Input {
            name: "preview",
            usage: "preview FILE OUT.wav JSON",
            root: object(
                vec![
                    (
                        "layer",
                        id("an existing, unmuted poly, round or velvet layer"),
                    ),
                    window[0].clone(),
                    window[1].clone(),
                    (
                        "loops",
                        cross(
                            dflt(int(1, 8), 2),
                            "window 0.1..16 s, at most 32 s with loops",
                        ),
                    ),
                    (
                        "block_frames",
                        dflt(
                            json!({"type": "integer", "enum": [64, 128, 256, 512, 1024]}),
                            256,
                        ),
                    ),
                    (
                        "join_ms",
                        dflt(
                            json!({"oneOf": [{"type": "number", "const": 0}, num(1., 50.)]}),
                            5,
                        ),
                    ),
                    ("paced", dflt(boolean(), false)),
                    ("live", cross(dflt(boolean(), false), "only with paced")),
                    (
                        "edits",
                        cross(
                            list(
                                json!({"oneOf": [
                                    object(vec![("frame", cross(int(0, PREVIEW_FRAMES - 1), "inside the capture")), ("param", json!({"const": "gain"})), ("value", num(0., 2.))], &["frame", "param", "value"]),
                                    object(vec![("frame", cross(int(0, PREVIEW_FRAMES - 1), "inside the capture")), ("param", json!({"const": "tone_offset"})), ("value", num(-1., 1.))], &["frame", "param", "value"]),
                                ]}),
                                0,
                                Some(128),
                            ),
                            "in frame order",
                        ),
                    ),
                ],
                &["layer", "start", "end"],
            ),
        },
        Input {
            name: "audition",
            usage: "audition FILE OUT.wav JSON: a range, optionally soloed or muted; with compare, A, a gap, then B. For aligned:true use audition FILE NEW_DIR JSON",
            root: object(
                vec![
                    (
                        "start",
                        cross(
                            dflt(num(0., model::MAX_BEATS), 0),
                            "below end, at most the score's beats",
                        ),
                    ),
                    (
                        "end",
                        cross(
                            with(above(0.), "maximum", model::MAX_BEATS),
                            "above start, at most the score's beats; omit for the end of the print",
                        ),
                    ),
                    (
                        "solo",
                        tag("layer ids of the score, each once, not in mute"),
                    ),
                    (
                        "mute",
                        tag("layer ids of the score, each once, not in solo"),
                    ),
                    (
                        "compare",
                        cross(
                            list(string(), 2, Some(2)),
                            "two different versions: take names or @current",
                        ),
                    ),
                    ("match", cross(dflt(boolean(), true), "only with compare")),
                    (
                        "aligned",
                        cross(
                            dflt(boolean(), false),
                            "only with compare; true excludes gap_seconds",
                        ),
                    ),
                    (
                        "gap_seconds",
                        cross(dflt(num(0., 5.), 0.5), "only with compare"),
                    ),
                ],
                &[],
            ),
        },
        Input {
            name: "fit",
            usage: "fit JSON: propose tempos for a length and markers",
            root: object(fit, &["seconds"]),
        },
        Input {
            name: "fit_file",
            usage: "fit FILE JSON: check a score against a length, markers and loudness",
            root: object(fit_file, &["seconds"]),
        },
        Input {
            name: "deliver",
            usage: "deliver FILE OUT.wav JSON: write the finished file; markers are checked and reported, never enforced",
            root: object(deliver, &["seconds"]),
        },
        Input {
            name: "cues",
            usage: "cues FILE [JSON]",
            root: object(
                vec![
                    ("beats_per_bar", int(1, MAX_BEATS_PER_BAR as u64)),
                    (
                        "export",
                        doc(
                            object(
                                vec![
                                    (
                                        "seek_frame",
                                        doc(
                                            cross(
                                                dflt(int(0, u32::MAX as u64), 0),
                                                "must not exceed print.frames",
                                            ),
                                            "Inclusive first frame, at most the print length.",
                                        ),
                                    ),
                                    (
                                        "offset_frames",
                                        doc(
                                            dflt(int(i32::MIN.into(), i32::MAX as u64), 0),
                                            "Signed frame shift applied after seeking.",
                                        ),
                                    ),
                                ],
                                &[],
                            ),
                            "Include ordered note and clip events for this revision.",
                        ),
                    ),
                ],
                &["beats_per_bar"],
            ),
        },
        Input {
            name: "take_mix",
            usage: "take FILE mix JSON [--if-match HASH]",
            root: object(
                vec![
                    (
                        "base",
                        cross(dflt(string(), "@current"), "a take of FILE or @current"),
                    ),
                    (
                        "layers",
                        cross(
                            json!({"type": "object", "additionalProperties": {"type": "string"}, "minProperties": 1, "maxProperties": model::MAX_LAYERS}),
                            "layer ids of the base to take names (or @current) of the same tempo, length and seed",
                        ),
                    ),
                ],
                &["layers"],
            ),
        },
        Input {
            name: "snap",
            usage: "audio snap SOURCE.wav JSON",
            root: snap_options(),
        },
    ]
}

/// The `$ref` names a schema uses, transitively.
fn closure(root: &Value, defs: &Map<String, Value>) -> Map<String, Value> {
    fn refs(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                if let Some(Value::String(r)) = m.get("$ref") {
                    out.push(r.trim_start_matches("#/$defs/").to_string());
                }
                m.values().for_each(|v| refs(v, out));
            }
            Value::Array(a) => a.iter().for_each(|v| refs(v, out)),
            _ => {}
        }
    }
    let mut used = Map::new();
    let mut todo = vec![];
    refs(root, &mut todo);
    while let Some(name) = todo.pop() {
        if used.contains_key(&name) {
            continue;
        }
        let def = defs[&name].clone();
        refs(&def, &mut todo);
        used.insert(name, def);
    }
    used
}

/// `input.root`, resolved if it is itself a bare `$ref` (the project's root
/// is its definition, so other inputs can refer to it).
fn resolved_root(input: &Input, defs: &Map<String, Value>) -> Value {
    match input.root.get("$ref").and_then(Value::as_str) {
        Some(r) => defs[r.trim_start_matches("#/$defs/")].clone(),
        None => input.root.clone(),
    }
}

/// One input's complete, self-contained JSON Schema document.
fn document(input: &Input, defs: &Map<String, Value>) -> Value {
    let body = resolved_root(input, defs);
    let mut out = json!({"$schema": DIALECT, "title": input.name});
    for (k, v) in body.as_object().unwrap() {
        out[k] = v.clone();
    }
    let used = closure(&out, defs);
    if !used.is_empty() {
        out["$defs"] = Value::Object(used);
    }
    if let Some(examples) = examples::all().get(input.name) {
        out["examples"] = examples.clone();
    }
    out
}

fn entry(input: &Input, defs: &Map<String, Value>) -> Value {
    let mut v = json!({"usage": input.usage, "schema": document(input, defs)});
    if input.name == "new" {
        v["defaults"] = new::defaults();
    }
    v
}

fn limits_report() -> Value {
    json!({
        "format_version": 1,
        "layers": model::MAX_LAYERS,
        "clips": model::MAX_CLIPS,
        "clips_per_layer": model::MAX_LAYER_CLIPS,
        "clip_seconds_per_layer": model::MAX_CLIP_SECONDS,
        "print_bytes": model::MAX_PRINT_BYTES,
        "points_per_clip_curve": MAX_CLIP_POINTS,
        "notes": model::MAX_NOTES,
        "automation_points": model::MAX_AUTOMATION,
        "recording_bytes": crate::media::PROJECT_AUDIO,
        "tempo_points": crate::tempo::MAX_POINTS,
        "native_points": control::MAX_POINTS,
        "points_per_curve": control::MAX_CURVE,
        "held_seconds": model::MAX_HELD_SECONDS,
        "score_seconds": model::MAX_SCORE_SECONDS,
        "ppq": model::PPQ,
        "project_bytes": crate::store::PROJECT_LIMIT,
        "edit_bytes": edit::MAX_INPUT,
        "edits_per_batch": edit::MAX_EDITS,
        "sections": memory::SECTIONS,
        "motifs": memory::MOTIFS,
        "locks": memory::LOCKS,
        "motif_notes": memory::MOTIF_NOTES,
        "motif_notes_total": memory::TOTAL_NOTES,
        // new, recipes, fit, deliver and cues from their constants; suggest,
        // preview, audition and take mix live in private modules, whose tests
        // compare these numbers with their constants.
        "request_bytes": {"new": new::MAX_REQUEST, "recipes": recipes::MAX_QUERY,
                          "recipes_with_points": recipes::MAX_QUERY_WITH_POINTS, "suggest": 4096,
                          "preview": 65536, "audition": 65536, "fit": timing::MAX_REQUEST,
                          "deliver": timing::MAX_REQUEST, "cues": timing::MAX_CUES_REQUEST,
                          "take_mix": 65536},
    })
}

fn required(properties: Value) -> Value {
    json!({"type":"object",
        "required":properties.as_object().unwrap().keys().collect::<Vec<_>>(),
        "properties":properties})
}

fn aligned_output() -> Value {
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let frames = json!({"type":"integer","minimum":1});
    let side = required(json!({
        "version":string(),"revision":hash,"render_id":hash,
        "file":{"enum":["A.wav","B.wav"]},"wav_start_frame":{"const":0},
        "frames":frames,"padding_frames":{"type":"integer","minimum":0},
        "start_frame":{"type":"integer","minimum":0},"end_frame":frames,
        "layers":list(string(),1,Some(model::MAX_LAYERS)),
        "gain_db":number(),"print_exact":boolean()
    }));
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"audition"},"version":string(),
            "aligned":{"const":true},"sample_rate":{"const":48000},
            "compare":list(string(),2,Some(2)),"match":boolean(),
            "frames":frames,"seconds":above(0.),"versions":list(side,2,Some(2))
        })),
        "$schema",
        DIALECT,
    )
}

pub(crate) fn snap_options() -> Value {
    object(
        vec![
            ("root", int(0, 11)),
            (
                "scale",
                json!({"type":"string","enum":["major","minor","chromatic"]}),
            ),
            ("hysteresis_cents", dflt(int(0, 49), 10)),
            ("max_cents", dflt(int(1, 150), 120)),
            ("retune_ms", dflt(int(0, 500), 0)),
            ("strength", dflt(num(0., 1.), 1.)),
            ("vibrato", dflt(num(0., 1.), 0.)),
        ],
        &["root", "scale"],
    )
}

fn snap_output() -> Value {
    let mut doc = pitch_output();
    let props = &mut doc["properties"];
    props["action"] = json!({"const":"snap"});
    props["options"] = snap_options();
    props["options"]["required"] = json!([
        "root",
        "scale",
        "hysteresis_cents",
        "max_cents",
        "retune_ms",
        "strength",
        "vibrato"
    ]);
    props["correction_cents"] = corrections();
    for row in props["observations"]["items"]["oneOf"]
        .as_array_mut()
        .unwrap()
    {
        row["properties"]["target_key"] = json!({"oneOf":[int(0,127),{"const":null}]});
        row["required"]
            .as_array_mut()
            .unwrap()
            .push(json!("target_key"));
    }
    doc["required"]
        .as_array_mut()
        .unwrap()
        .extend([json!("options"), json!("correction_cents")]);
    doc
}

fn slices_output() -> Value {
    let span = || {
        json!({
            "start_frame":int(0,1_439_999),"end_frame":int(1,1_440_000),
            "start_seconds":num(0.,30.),"end_seconds":num(0.,30.),"reason":string(),
            "confidence":num(0.,1.)
        })
    };
    let mut tone = span();
    tone["hz"] = num(65., 1100.);
    tone["midi"] = num(0., 127.);
    tone["cents"] = num(-50., 50.);
    let cut = |mut fields: Value| {
        fields["fade_in_frames"] = int(0, 96);
        fields["fade_out_frames"] = int(0, 96);
        with(required(fields), "additionalProperties", false)
    };
    let cuts = json!({"oneOf":[cut(span()),cut(tone.clone())]});
    let mut region = span();
    region["kind"] = strings(&[
        "stable_vowel",
        "unvoiced_consonant",
        "breath",
        "percussive",
        "syllable",
    ]);
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"audio"},"version":string(),
            "action":{"const":"slices"},"slices_version":{"const":1},
            "source":{"type":"string","pattern":"^[0-9a-f]{64}$"},
            "sample_rate":{"type":"integer","minimum":8000},"frames":int(0,60_000_000),
            "analysis_rate":{"const":48000},"analysis_frames":int(0,1_440_000),
            "transients":list(required(json!({"frame":int(0,1_439_999),"confidence":num(0.,1.)})),0,Some(64)),
            "tone":list(required(tone),0,Some(600)),
            "regions":list(required(region),0,Some(3600)),
            "cuts":list(cuts,0,Some(32)),
            "loops":list(required(span()),0,Some(16))
        })),
        "$schema",
        DIALECT,
    )
}

fn pitch_output() -> Value {
    let row = |voiced: bool| {
        let pitch = |field: Value| if voiced { field } else { json!({"const":null}) };
        required(json!({
            "start_frame":int(0,60_000_000),"end_frame":int(1,60_000_000),
            "start_seconds":num(0.,600.),"end_seconds":num(0.,600.),
            "confidence":if voiced { num(0.6,1.) } else { json!({"const":0}) },
            "hz":pitch(num(65.,1100.)),"midi":pitch(num(0.,127.)),
            "key":pitch(int(0,127)),"cents":pitch(num(-50.,50.))
        }))
    };
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"audio"},"version":string(),
            "action":{"const":"pitch"},"pitch_version":{"const":1},
            "sample_rate":{"type":"integer","minimum":8000},"frames":int(0,60_000_000),
            "source":{"type":"string","pattern":"^[0-9a-f]{64}$"},
            "observations":list(json!({"oneOf":[row(true),row(false)]}),0,Some(60_000)),
            "notes":list(row(true),0,Some(12_000))
        })),
        "$schema",
        DIALECT,
    )
}

fn levels_output() -> Value {
    let silence = json!({"const":"silence"});
    let (min, max) = edit::gain_db_limits();
    let window = required(json!({
        "start_frame":{"type":"integer","minimum":0},
        "start_seconds":{"type":"integer","minimum":0},
        "frames":{"type":"integer","minimum":1,"maximum":48000},
        "seconds":num(0.,1.),"peak":{"type":"number","minimum":0},
        "peak_dbfs":{"oneOf":[number(),silence]}
    }));
    let layer = required(json!({
        "id":{"type":"string","pattern":"^[a-z][a-z0-9_]{0,31}$"},
        "gain":num(0.,2.),"gain_db":{"oneOf":[num(min,max),silence]},
        "mute":boolean(),"outline":list(window,0,Some(model::MAX_SCORE_SECONDS as usize + 4))
    }));
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"levels"},"version":string(),
            "levels_version":{"const":1},"sample_rate":{"const":48000},
            "revision":{"type":"string","pattern":"^[0-9a-f]{64}$"},
            "duration_frames":{"type":"integer","minimum":0},
            "duration_seconds":{"type":"number","minimum":0},
            "layers":list(layer,0,Some(model::MAX_LAYERS))
        })),
        "$schema",
        DIALECT,
    )
}

fn transport_output() -> Value {
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let frames = json!({"type":"integer","minimum":0});
    let seconds = json!({"type":"number","minimum":0});
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"transport"},"version":string(),
            "transport_version":{"const":1},"revision":hash,"cursor":hash,"render_id":hash,
            "sample_rate":{"const":48000},"token":{"type":"string","minLength":1,"maxLength":1024},
            "playing":boolean(),"elapsed_frames":frames,"total_frames":frames,
            "elapsed_seconds":seconds,"total_seconds":seconds
        })),
        "$schema",
        DIALECT,
    )
}

fn watch_output() -> Value {
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let event = required(json!({
        "cursor":hash,"revision":hash,"previous_revision":hash,
        "command":{"enum":["edit","undo","redo","take restore","take mix"]},
        "affected_layers":list(string(),0,None)
    }));
    with(
        required(json!({
            "ok":{"const":true},"command":{"const":"watch"},"version":string(),
            "watch_version":{"const":1},"revision":hash,"cursor":hash,
            "resync":boolean(),"events":list(event,0,None)
        })),
        "$schema",
        DIALECT,
    )
}

fn summary_output() -> Value {
    let id = json!({"type":"string","pattern":"^[a-z][a-z0-9_]{0,31}$"});
    let properties = json!({
        "ok":{"const":true}, "command":{"const":"summary"}, "version":string(),
        "summary_version":{"const":crate::store::SUMMARY_VERSION},
        "revision":{"type":"string","pattern":"^[0-9a-f]{64}$"},
        "active_take":{"oneOf":[id,{"type":"null"}]},
        "title":string(), "bpm":number(), "beats":beats(),
        "layers":list(id,0,Some(model::MAX_LAYERS)),
        "sample_rate":{"const":timing::RATE as usize},
        "duration_frames":{"type":"integer","minimum":0},
        "duration_seconds":{"type":"number","minimum":0}
    });
    json!({"$schema":DIALECT,"type":"object",
        "required":properties.as_object().unwrap().keys().collect::<Vec<_>>(),
        "properties":properties})
}

/// `schema` and `schema NAME`.
pub(crate) fn command(name: Option<&str>) -> Result<Value, String> {
    let defs = defs();
    let all = inputs();
    let names: Vec<&str> = all.iter().map(|i| i.name).collect();
    match name {
        None => {
            let mut map = Map::new();
            for input in &all {
                map.insert(input.name.into(), entry(input, &defs));
            }
            Ok(json!({
                "ok": true, "command": "schema", "version": env!("CARGO_PKG_VERSION"),
                "dialect": DIALECT, "keywords": KEYWORDS, "names": names,
                "format_version": 1, "limits": limits_report(), "notes": NOTES,
                "inputs": map,
                "outputs": {"summary":summary_output(), "watch":watch_output(), "transport":transport_output(),
                    "pitch":pitch_output(),"slices":slices_output(),"snap":snap_output(),
                    "levels":levels_output(), "audition_aligned":aligned_output()},
            }))
        }
        Some(name) => {
            let input = all.iter().find(|i| i.name == name).ok_or_else(|| {
                format!(
                    "unknown schema name: {}; the names are {}",
                    model::clip(name),
                    names.join(", ")
                )
            })?;
            let mut out = json!({
                "ok": true, "command": "schema", "version": env!("CARGO_PKG_VERSION"),
                "name": name, "dialect": DIALECT, "keywords": KEYWORDS, "notes": NOTES,
            });
            for (k, v) in entry(input, &defs).as_object().unwrap() {
                out[k] = v.clone();
            }
            Ok(out)
        }
    }
}

/// What each edit op does, for the `schema edit` index. An op that is not
/// here takes the first sentence of its own description.
const OP_SUMMARIES: &[(&str, &str)] = &[
    ("set", "Set one layer param (value or by), or several."),
    ("clip", "Add or change an audio layer's clips."),
    ("chop", "Cut a recording into slices from a line of text."),
    ("groove", "Swing, push, lay back or loosen written notes."),
    ("duck", "Dip a layer under another."),
    ("clear_duck", "Remove a layer's duck."),
    (
        "effects",
        "Switch a layer's effects off or on, or remove them.",
    ),
    ("group", "Send layers through a layer with voice group."),
    ("clear_group", "Take layers out of their group."),
    ("voice_processing", "De-ess and limit an audio layer."),
    ("clear_voice_processing", "Remove that processing."),
    ("resonators", "Ring a layer through tuned modes."),
    ("clear_resonators", "Remove a layer's resonators."),
    ("continuous", "Add a continuous noise source."),
    ("clear_continuous", "Remove a layer's noise source."),
    ("insert", "Add one note."),
    ("notes", "Add notes as rows [beat, len, key or keys, vel]."),
    ("modify", "Replace the note at an index."),
    ("remove", "Remove the note at an index."),
    ("automation", "Replace a layer's tone automation."),
    ("lane", "Set one param's automation curve."),
    ("remove_lane", "Remove a param's curve."),
    ("gesture", "Set one curve that moves several params."),
    ("remove_gesture", "Remove a gesture."),
    ("performance", "Set envelope, glide, FM and playing feel."),
    ("clear_performance", "Remove a layer's performance."),
    ("velocity", "Add delta to the velocities in a window."),
    ("tempo", "Set the tempo or tempo map."),
    ("video", "Attach a video to score against."),
    ("clear_video", "Detach the video."),
    ("length", "Set the score's length in beats."),
    ("section", "Name a span of the score."),
    ("remove_section", "Remove a section."),
    ("capture", "Save a layer's notes in a window as a motif."),
    ("replay", "Write a motif into a layer."),
    ("remove_motif", "Remove a motif."),
    ("lock", "Protect part of the score from edits."),
    ("unlock", "Remove a lock."),
    ("preferences", "Record taste preferences."),
    ("reset_preferences", "Clear the preferences."),
    ("pattern", "Generate repeating notes over a window."),
    ("remove_layer", "Remove a layer and its notes."),
    ("harmony", "Add a harmony layer from an audio layer."),
];

/// What the index says an op does; empty if nothing does.
fn op_summary(name: &str, branch: &Value) -> String {
    match OP_SUMMARIES.iter().find(|(op, _)| *op == name) {
        Some((_, text)) => (*text).into(),
        None => {
            let text = branch["description"].as_str().unwrap_or_default();
            let end = text.find(['.', ';']).unwrap_or(text.len());
            text[..end].into()
        }
    }
}

/// `schema edit`: a line for each op, instead of the whole document.
pub(crate) fn command_edit_index() -> Value {
    let defs = defs();
    let usage = inputs().iter().find(|i| i.name == "edit").unwrap().usage;
    let mut ops = Map::new();
    for branch in defs["edit_op"]["oneOf"].as_array().unwrap() {
        let name = branch["properties"]["op"]["const"].as_str().unwrap();
        // `set` has a form per param; a field is required if every form has it.
        let forms: Vec<&Value> = match branch["oneOf"].as_array() {
            Some(forms) => forms.iter().collect(),
            None => vec![branch],
        };
        let mut fields: Vec<&str> = vec![];
        for form in &forms {
            for field in form["properties"].as_object().unwrap().keys() {
                if field != "op" && !fields.contains(&field.as_str()) {
                    fields.push(field);
                }
            }
        }
        let (required, optional): (Vec<&str>, Vec<&str>) = fields.iter().partition(|field| {
            forms.iter().all(|form| {
                let names = form["required"].as_array().unwrap();
                names.iter().any(|r| r == **field)
            })
        });
        let mut row = json!({"does": op_summary(name, branch)});
        for (key, list) in [("required", required), ("optional", optional)] {
            if !list.is_empty() {
                row[key] = json!(list);
            }
        }
        ops.insert(name.into(), row);
    }
    json!({
        "ok": true, "command": "schema", "version": env!("CARGO_PKG_VERSION"),
        "name": "edit", "usage": usage, "ops": ops, "examples": index_examples(),
        "more": "`schema edit OP`: one op's fields, ranges and examples. `schema edit full`: the whole document.",
    })
}

/// Three ops of the worked `edit` batch that also apply, in this order, to
/// the score the first `new` example writes: a layer, notes into it, and a
/// relative set.
fn index_examples() -> Vec<Value> {
    let all = examples::all();
    let batch = all["edit"][0].as_array().unwrap();
    let find = |wanted: &dyn Fn(&Value) -> bool| batch.iter().find(|o| wanted(o)).unwrap().clone();
    let notes = find(&|o| o["op"] == "notes");
    let layer = find(&|o| o["op"] == "add_layer" && o["id"] == notes["layer"]);
    let relative = find(&|o| o["op"] == "set" && !o["by"].is_null());
    vec![layer, notes, relative]
}

/// `schema edit OP`: one op's branch of `edit_op`, with only the
/// definitions it reaches, and without the `notes` and `keywords` fields
/// that `schema NAME` replies carry. `examples` is that op's own
/// occurrences in the worked `edit` examples, each as a single op object,
/// in document order, without duplicates; omitted if there are none. The
/// op names come from `edit_op`'s own branches, so a new op needs no
/// change here.
pub(crate) fn command_edit_op(op: &str) -> Result<Value, String> {
    let defs = defs();
    let all = inputs();
    let input = all.iter().find(|i| i.name == "edit").unwrap();
    let branches = defs["edit_op"]["oneOf"].as_array().unwrap();
    let names = || {
        branches
            .iter()
            .filter_map(|b| b["properties"]["op"]["const"].as_str())
    };
    let branch = branches
        .iter()
        .find(|b| b["properties"]["op"]["const"].as_str() == Some(op))
        .ok_or_else(|| {
            format!(
                "unknown edit op: {}; the ops are {}",
                model::clip(op),
                names().collect::<Vec<_>>().join(", ")
            )
        })?;
    let mut one_op_defs = defs.clone();
    one_op_defs.insert("edit_op".into(), json!({"oneOf": [branch.clone()]}));
    let body = resolved_root(input, &one_op_defs);
    let mut doc = json!({"$schema": DIALECT, "title": input.name});
    for (k, v) in body.as_object().unwrap() {
        doc[k] = v.clone();
    }
    let used = closure(&doc, &one_op_defs);
    if !used.is_empty() {
        doc["$defs"] = Value::Object(used);
    }
    if let Some(examples) = examples::all().get("edit") {
        let occurrences: Vec<Value> = examples
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|ex| match ex.as_array() {
                Some(ops) => ops
                    .iter()
                    .filter(|o| o["op"].as_str() == Some(op))
                    .cloned()
                    .collect::<Vec<_>>(),
                None if ex["op"].as_str() == Some(op) => vec![ex.clone()],
                None => vec![],
            })
            .collect();
        let occurrences = dedup(occurrences);
        if !occurrences.is_empty() {
            doc["examples"] = json!(occurrences);
        }
    }
    Ok(json!({
        "ok": true, "command": "schema", "version": env!("CARGO_PKG_VERSION"),
        "name": "edit", "op": op, "dialect": DIALECT, "usage": input.usage, "schema": doc,
    }))
}

/// The schema document of one input, for `explain` and tests.
pub(crate) fn of(name: &str) -> Option<Value> {
    let defs = defs();
    inputs()
        .iter()
        .find(|i| i.name == name)
        .map(|i| document(i, &defs))
}

pub(super) fn dedup(mut values: Vec<Value>) -> Vec<Value> {
    let mut seen = vec![];
    values.retain(|v| {
        let new = !seen.contains(v);
        seen.push(v.clone());
        new
    });
    values
}

/// JSON equality, comparing numbers by value (0 equals 0.0).
pub(super) fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// One line per field: unit and musical meaning. `context.field` (a
/// definition, an input or an edit op) wins over `field`.
const MEANINGS: &[(&str, &str)] = &[
    (
        "snap.retune_ms",
        "Linear step response in milliseconds; zero snaps immediately.",
    ),
    (
        "snap.strength",
        "Linear fraction of correction; zero bypasses.",
    ),
    (
        "snap.vibrato",
        "Linear blend toward local note-average correction to retain vibrato.",
    ),
    ("snap.root", "Tonic pitch class, C=0 through B=11."),
    (
        "snap.scale",
        "Major, natural minor or all twelve semitones.",
    ),
    (
        "snap.hysteresis_cents",
        "Hold the previous target this far beyond the midpoint; zero disables.",
    ),
    (
        "snap.max_cents",
        "Largest permitted correction in cents; larger moves stay dry.",
    ),
    (
        "correction_cents",
        "Signed pitch correction per 10 ms cell; zero is dry, [] disables.",
    ),
    // The project and its layers.
    (
        "saved_by",
        "The PHYZOME version that saved the file, written on every save; missing before 0.7.7. No effect on the sound.",
    ),
    ("title", "The piece's name, written into the MIDI export."),
    ("bpm", "Tempo in beats (quarter notes) per minute."),
    (
        "tempo_map",
        "Tempo points replacing the whole map. Omit for constant tempo.",
    ),
    (
        "tempo_map.curve",
        "Hold this BPM (step) or change it linearly in beats to the next BPM (ramp).",
    ),
    (
        "beats",
        "The score's length in beats (quarter notes), before the 4 s release tail a render adds (none when every layer is a dry audio layer).",
    ),
    (
        "project.seed",
        "Seeds note variation, drift and gated noise. Continuous noise uses its own seed.",
    ),
    (
        "new.seed",
        "Seeds note variation, drift and gated noise. Continuous noise uses its own seed.",
    ),
    (
        "layers",
        "The parts of the piece, each one instrument voice with its own notes and mix settings; rendered as one stem each, or as one per group.",
    ),
    (
        "memory",
        "Notes about the score that make no sound: named sections, captured motifs, locks and preferences.",
    ),
    (
        "id",
        "An id: a lowercase letter, then up to 31 lowercase letters, digits or _.",
    ),
    (
        "voice",
        "The instrument: kick, bass, hat, snare, pad, lead and pluck are the original voices; poly, round and velvet are analog-style synths (patch in synth); thump, rim and tick are modelled drums (patch in drum); audio plays clips.",
    ),
    ("clips", "Audio clips in edit index order."),
    ("clip.source", "Lowercase BLAKE3 hash of the source."),
    (
        "clip.converted",
        "Lowercase BLAKE3 hash of the converted audio.",
    ),
    (
        "clip.start",
        "Playback start in seconds from the score start.",
    ),
    (
        "clip.beat",
        "Playback anchor in beats from the score start, before beat_offset_frames.",
    ),
    ("clip.from", "Source interval start in seconds."),
    ("clip.to", "Source interval end in seconds."),
    ("clip.gain", "Linear clip level before layer gain."),
    ("clip.speed", "Playback speed multiplier."),
    (
        "clip.formant_preservation",
        "Vocal envelope correction for pitch, pitch_curve or correction_cents. Zero bypasses.",
    ),
    (
        "clip.pitch",
        "Pitch shift in semitones, independent of duration.",
    ),
    ("clip.stretch", "Time-stretch multiplier."),
    (
        "clip.speed_curve",
        "Linear playback speed curve; [] uses speed.",
    ),
    (
        "clip.pitch_curve",
        "Linear pitch shift curve in semitones; [] uses pitch.",
    ),
    (
        "clip.stretch_curve",
        "Linear time-stretch curve; [] uses stretch.",
    ),
    ("speed_curve.at", "Fraction of output playback time."),
    ("pitch_curve.at", "Fraction of output playback time."),
    ("stretch_curve.at", "Fraction of output playback time."),
    ("speed_curve.value", "Playback speed multiplier."),
    ("pitch_curve.value", "Pitch shift in semitones."),
    ("stretch_curve.value", "Time-stretch multiplier."),
    ("clip.fade_in", "Fade-in duration in playback seconds."),
    (
        "clip.split_frames",
        "Printed duration retained by a split, in frames.",
    ),
    (
        "clip.tape_offset",
        "Original playback frame for split tape interpolation.",
    ),
    (
        "clip.beat_offset_frames",
        "Frames from beat to playback start; split and repeat write it.",
    ),
    ("clip.fade_out", "Fade-out duration in playback seconds."),
    ("clip.reverse", "Play the source interval backwards."),
    ("clip.change", "One audio clip operation."),
    ("clip.action", "The change to make to the clip list."),
    ("clip.clip", "The clip to append."),
    ("clip.index", "Zero-based clip index after earlier edits."),
    ("clip.at", "Split time in seconds from the score start."),
    ("clip.count", "Number of additional consecutive copies."),
    ("duck", "Sidechain attenuation of this layer."),
    (
        "off",
        "Effects that keep their settings and are not heard: the layer sounds as if those settings were not in the score.",
    ),
    ("effects.off", "Effects to switch off; their settings stay."),
    ("effects.on", "Effects to switch on again."),
    (
        "effects.remove",
        "Effects to take out: their lanes and gesture links go, and their fields go back to doing nothing.",
    ),
    (
        "group",
        "The voice group layer this layer plays through; a print then holds the group's stem instead of this layer's.",
    ),
    (
        "continuous",
        "Optional score-length noise on poly, round or velvet.",
    ),
    (
        "resonators",
        "Replace fixed kit tones with absolute-frequency modes.",
    ),
    (
        "resonators.modes",
        "Replace all modes on thump, rim or tick, 1 to 8 of them.",
    ),
    (
        "resonator.frequency_hz",
        "Sine frequency in Hz, as heard at resonator_key or, without one, at every key.",
    ),
    ("resonator.amplitude", "Linear weight before hit gain."),
    (
        "resonator.decay_ms",
        "Milliseconds to fall by 60 dB under a held gate.",
    ),
    (
        "voice_processing",
        "Optional audio layer processing. Omit to bypass both processors.",
    ),
    (
        "voice_processing.settings",
        "Replace all voice processing settings. Omitted processors are bypassed.",
    ),
    ("voice_processing.de_ess_db", "De-esser threshold in dB."),
    (
        "voice_processing.ceiling_dbtp",
        "True-peak limiter ceiling in dBTP.",
    ),
    ("continuous.color", "Spectrum of the noise source."),
    ("continuous.seed", "Independent noise stream seed."),
    (
        "continuous.settings",
        "Replace the noise color and seed together.",
    ),
    ("duck.drop_db", "Attenuation in decibels."),
    ("duck.attack_ms", "Ducking attack time in milliseconds."),
    ("duck.release_ms", "Ducking release time in milliseconds."),
    (
        "duck.also",
        "More layers that trigger the duck, such as the snare beside the kick.",
    ),
    (
        "duck.length_ms",
        "Holds the layer down this long from the start of each note or clip of a trigger, in milliseconds. The way down is smooth and starts early, by twice attack_ms and at most 20. Left out, the trigger's sound decides.",
    ),
    (
        "duck.settings",
        "Replacement sidechain settings for the target layer.",
    ),
    (
        "gain",
        "Linear level of the layer's stem: 1 leaves the voice at its own level, 0.5 is about -6 dB, 2 about +6 dB.",
    ),
    (
        "pan",
        "Stereo position: -1 hard left, 0 centre, 1 hard right.",
    ),
    (
        "width",
        "Stereo width of the layer: 1 as the voice makes it, 0 mono, up to 1.6 wider.",
    ),
    (
        "bass_mono_hz",
        "Below about this frequency the layer's stereo difference is gradually removed, keeping lows centred; 0 turns it off.",
    ),
    (
        "tone",
        "Base brightness of the layer: 0 dark, 1 bright; CC1, lanes and an LFO on the filter move around it.",
    ),
    (
        "space",
        "How much of the layer goes into its built-in room (reverb), 0 dry to 1; poly also adds chorus with it.",
    ),
    (
        "layer.mute",
        "Silences the layer in the audio; its notes stay in the score and the MIDI export.",
    ),
    (
        "synth",
        "The patch of a poly, round or velvet layer; omit it for the voice's defaults.",
    ),
    (
        "drum",
        "The patch of a thump, rim or tick layer; omit it for the voice's defaults.",
    ),
    (
        "layer.performance",
        "How each note plays: legato and glide, envelopes, velocity, FM, note noise, drift (see phyzome params); omit for defaults.",
    ),
    (
        "lanes",
        "Curves over time, one per parameter (cutoff, sends, inserts, gain and more), each overriding that parameter's static value.",
    ),
    (
        "gestures",
        "Named shapes over time (0..1) that move one or more parameters together between their from and to values.",
    ),
    (
        "notes",
        "The notes the layer plays, in any order; an index counts from 0 in this list.",
    ),
    (
        "automation",
        "The layer's CC1 (mod wheel) curve, 0..1, interpolated linearly; empty means a constant 0.5. It moves brightness over time, and on some voices more (phyzome guide motion).",
    ),
    // Notes and curves.
    (
        "note.beat",
        "Start, in beats (quarter notes) from the start of the score; fractions allowed (0.5 is an eighth note).",
    ),
    (
        "note.len",
        "Length in beats: 1 is a quarter note, 0.25 a sixteenth.",
    ),
    (
        "note.key",
        "MIDI note number: 60 is middle C, 69 is A 440 Hz, 12 per octave.",
    ),
    (
        "note.vel",
        "Velocity, 1 (softest) to 127 (hardest): mainly loudness; on some voices also a little brightness.",
    ),
    (
        "cc1_point.beat",
        "Position in beats from the start of the score.",
    ),
    (
        "cc1_point.value",
        "The CC1 (mod wheel) value at this beat, 0..1.",
    ),
    (
        "native_point.beat",
        "Position in beats from the start of the score.",
    ),
    (
        "points.value",
        "The value at this point, in its parameter's unit and range (0..1 along a gesture).",
    ),
    (
        "native_point.value",
        "The value at this point, in the unit of its parameter (or 0..1 along a gesture).",
    ),
    (
        "curve",
        "How the value moves from this point to the next: linear, hold (step), smooth (ease), exponential, log or bezier (with c1, c2).",
    ),
    ("c1", "Bezier control: the first handle's height, 0..1."),
    ("c2", "Bezier control: the second handle's height, 0..1."),
    (
        "lane.param",
        "The parameter this lane writes (units and voices in phyzome params).",
    ),
    (
        "lane.points",
        "The curve: points in increasing beats; the value holds before the first and after the last.",
    ),
    (
        "gesture.points",
        "The shape over time, 0..1: 0 is each link's from value, 1 its to value.",
    ),
    (
        "links",
        "The parameters the gesture moves, each from one value to another.",
    ),
    ("link.param", "The parameter this link moves."),
    ("from", "The parameter's value where the gesture is at 0."),
    ("to", "The parameter's value where the gesture is at 1."),
    // Patches.
    (
        "lfo_hz",
        "LFO rate in cycles per second, independent of the tempo (0.08 is one cycle per 12.5 s).",
    ),
    (
        "lfo_depth",
        "LFO amount, 0 off. At 1: filter ±1.65 octaves, pitch ±45 cents, level dips to silence, pan reaches both sides, pulse_width moves ±0.45.",
    ),
    (
        "lfo_target",
        "What the LFO moves: filter (brightness), pitch (vibrato), level (tremolo), pan or pulse_width (poly and velvet).",
    ),
    (
        "lfo_wave",
        "LFO shape: sine, triangle, square, sample_hold (a new random level each cycle) or smooth_random (glides between them).",
    ),
    (
        "cutoff_hz",
        "Fixed filter cutoff in Hz: tone, CC1, velocity and key no longer move it. Omitted, the voice's own, which set restores with \"auto\".",
    ),
    (
        "resonance",
        "Peak at the cutoff, 0..1 (1 is about 12 dB); omitted, the voice's own, which set restores with \"auto\".",
    ),
    (
        "pulse_width",
        "Poly and velvet: pulse width, 0.5 hollow, towards 0.05 or 0.95 thin; omitted, the voice's own, which set restores with \"auto\".",
    ),
    (
        "filter_mode",
        "What the filter keeps: low (below the cutoff), band (around it) or high (above it). Band and high are quieter; use gain_db.",
    ),
    (
        "osc_wave",
        "Oscillator waveform; default is the voice's own. Round keeps its sine sub, velvet its lower octave.",
    ),
    (
        "lfo2_hz",
        "Second LFO rate in cycles per second; no lane moves it.",
    ),
    (
        "lfo2_depth",
        "Second LFO amount, 0 off; it reaches as far as lfo_depth.",
    ),
    ("lfo2_wave", "The second LFO's shape, as lfo_wave."),
    (
        "lfo2_target",
        "What the second LFO moves, as lfo_target; two on one target add up.",
    ),
    (
        "sweep_semitones",
        "Where each strike's tone starts, in semitones from its pitch, before it settles; the noise stays. 0 is none.",
    ),
    (
        "sweep_ms",
        "How fast the strike's sweep settles, in milliseconds: about a third is left after this time.",
    ),
    (
        "resonator_key",
        "MIDI key at which the custom bank sounds as written; other keys and tune_semitones move it. Omitted, every key sounds alike.",
    ),
    (
        "mod_attack_ms",
        "Modulation envelope: rise time in milliseconds.",
    ),
    (
        "mod_decay_ms",
        "Modulation envelope: decay time in milliseconds, down to mod_sustain.",
    ),
    (
        "mod_sustain",
        "Modulation envelope: level held while the note lasts, 0..1 of each amount.",
    ),
    (
        "mod_release_ms",
        "Modulation envelope: release time after the note ends, in milliseconds; it does not lengthen the note.",
    ),
    (
        "mod_pitch_semitones",
        "How far the modulation envelope moves the pitch, in semitones.",
    ),
    (
        "mod_cutoff_octaves",
        "How far the modulation envelope moves the cutoff, in octaves.",
    ),
    (
        "mod_resonance",
        "How far the modulation envelope moves the resonance, within 0..1.",
    ),
    (
        "mod_fm_index",
        "How far the modulation envelope moves the FM index, in radians: 2 with a short decay is a bell.",
    ),
    (
        "mod_level_db",
        "How far the modulation envelope moves the note's level, in dB.",
    ),
    (
        "performance.fm_index",
        "FM index of each note, in radians; an fm_index lane or gesture wins over it.",
    ),
    (
        "mod_filter",
        "Share of the operator (fm_index, am_depth, ring_mix) sent through the voice's filter instead of around it, 0..1.",
    ),
    (
        "cutoff_tracking",
        "How far a set or laned cutoff follows the note's key: 1 is an octave per octave from key 60, 0 not at all.",
    ),
    (
        "vel_cutoff_octaves",
        "How far full velocity moves the cutoff, in octaves; softer notes move it less.",
    ),
    (
        "vel_fm_index",
        "How far full velocity moves the FM index, in radians; softer notes move it less.",
    ),
    (
        "vel_mod_amount",
        "How much velocity scales the five mod_ amounts: 0 not at all, 1 fully.",
    ),
    (
        "noise_level",
        "Noise inside each note, before the filter, 0..1; at 1 about as loud as the oscillators.",
    ),
    (
        "noise_attack_ms",
        "The note noise's rise time in milliseconds.",
    ),
    (
        "noise_decay_ms",
        "The note noise's decay time in milliseconds, down to silence; it never outlasts the note.",
    ),
    (
        "detune_cents",
        "Pitch spread between the oscillators, in cents: more is wider and more chorused.",
    ),
    ("drive", "Saturation, 0 clean to 1 driven."),
    (
        "attack_ms",
        "Time for a note to rise to full level, in milliseconds.",
    ),
    (
        "release_ms",
        "Time for a note to fade after it ends, in milliseconds.",
    ),
    (
        "thickness",
        "Velvet only: detuned oscillator pairs and the lower octave underneath, 0..1.",
    ),
    (
        "pwm",
        "Velvet only: pulse-width movement, 0 still to 1 moving.",
    ),
    (
        "noise",
        "Hiss around the pitched hit; 0 turns the noise off.",
    ),
    (
        "strike",
        "Upper modes of the attack: more is a harder, brighter hit.",
    ),
    (
        "damping",
        "Higher shortens the ring and darkens the upper partials and noise.",
    ),
    (
        "drum.decay_ms",
        "How long the hit rings at most, in milliseconds; a shorter note can cut it.",
    ),
    (
        "tune_semitones",
        "Tuning relative to the note played, in semitones.",
    ),
    ("body", "Weight of the lower modes beneath the attack."),
    // Performance.
    (
        "gear_num",
        "Linked oscillator turns per gear_den master turns.",
    ),
    (
        "gear_den",
        "Master turns per gear_num linked oscillator turns.",
    ),
    ("gear_phase", "Linked oscillator phase offset in cycles."),
    (
        "gear_mix",
        "Blend from normal voice to synchronized sine pair.",
    ),
    (
        "stable",
        "Drops the note's start time from its small variations (seeded by key, not by time). The synths' LFOs still follow the clock, so identical strikes there also need lfo_depth and lfo2_depth 0.",
    ),
    (
        "legato",
        "Mono legato: touching or overlapping notes join into one connected line.",
    ),
    (
        "lfo_restart",
        "Each new note starts the first LFO again. It is one LFO for the layer, so notes still sounding go with it; notes joined by legato do not restart it.",
    ),
    (
        "lfo_start",
        "With lfo_restart, where in its cycle the LFO begins: 0.75 is the bottom of a sine, 0 the bottom of a triangle.",
    ),
    (
        "glide_ms",
        "With legato, the time to slide in pitch from one note to the next, in milliseconds; 0 steps.",
    ),
    (
        "performance.decay_ms",
        "Amp decay after the attack, in milliseconds, down to sustain.",
    ),
    (
        "sustain",
        "Amp level held while the note lasts, 0..1 of full.",
    ),
    (
        "filter_attack_ms",
        "Filter contour: rise time in milliseconds.",
    ),
    (
        "filter_decay_ms",
        "Filter contour: decay time in milliseconds, down to filter_sustain.",
    ),
    (
        "filter_sustain",
        "Filter contour: level held while the note lasts, 0..1.",
    ),
    (
        "filter_release_ms",
        "Filter contour: release time after the note ends, in milliseconds.",
    ),
    (
        "filter_octaves",
        "How far the filter contour moves the cutoff, in octaves (negative closes it).",
    ),
    (
        "drift",
        "Scales the slow pitch wander of the oscillators: 0 steady, 1 the voice's own.",
    ),
    (
        "scoop",
        "Scales the small pitch bend into each note: 0 none, 1 the voice's own.",
    ),
    (
        "stack",
        "Poly and velvet: scales the side voices and velvet's lower octave; 0 is the centre voice alone.",
    ),
    // Memory.
    (
        "sections",
        "Named spans of the score (intro, verse...), for cues, locks and the reader; they make no sound.",
    ),
    ("section.start", "Start, in beats."),
    ("section.end", "End, in beats (exclusive)."),
    (
        "motifs",
        "Phrases captured from a layer, to replay elsewhere.",
    ),
    (
        "motif.beats",
        "The phrase's length in beats, including any final rest.",
    ),
    (
        "motif.notes",
        "The phrase's notes, beats counted from the phrase's start.",
    ),
    (
        "locks",
        "Guards against edits: each refuses changes to what it protects until unlocked.",
    ),
    (
        "lock.kind",
        "layer: the whole layer; notes: its notes and gaps; harmony: pitches, gates, voice and legato; time: everything in a window.",
    ),
    (
        "lock.layer",
        "The protected layer; only time locks may omit it (then every layer).",
    ),
    ("lock.start", "Start of the protected window, in beats."),
    (
        "lock.end",
        "End of the protected window, in beats (exclusive).",
    ),
    (
        "preferences",
        "The person's stated references and tags; notes only, they change nothing.",
    ),
    ("references", "Titles of pieces the person points to."),
    ("prefer", "Tags the person likes."),
    ("avoid", "Tags the person dislikes."),
    // new.
    ("bars", "The length in bars; beats = bars × beats_per_bar."),
    (
        "new.beats_per_bar",
        "Beats per bar when the length is given in bars.",
    ),
    (
        "new.layers",
        "The starting layers: an id and a voice each; no notes are written.",
    ),
    // Edit ops.
    ("op", "The operation."),
    ("layer", "The id of an existing layer."),
    (
        "set.param",
        "The setting to change; each param has its own value type and range.",
    ),
    ("set.value", "The new value of the setting."),
    (
        "set.values",
        "Several settings of this layer at once, applied in the order written; all or nothing with the op.",
    ),
    (
        "group.layers",
        "The ids of the layers to send through the group.",
    ),
    (
        "group.group",
        "The id of the group layer they play through.",
    ),
    (
        "clear_group.layers",
        "The ids of the layers to take out of their group.",
    ),
    ("insert.note", "The note to append to the layer's notes."),
    (
        "notes.rows",
        "Several notes to append in one op: each row [beat, len, key, vel], key a single MIDI key or a chord (a nonempty array of distinct keys), appended in row order, a chord's notes kept in the order written, not sorted; index follows that same order.",
    ),
    ("modify.note", "The note that replaces the one at index."),
    (
        "index",
        "A note's place in the layer's notes, counting from 0, after any earlier ops in the batch.",
    ),
    (
        "harmony.index",
        "The source clip's place in the layer's clips, counting from 0.",
    ),
    (
        "automation.points",
        "The layer's new CC1 curve, replacing the old one; [] resets it to a constant 0.5.",
    ),
    (
        "lane.lane",
        "The lane to add, or to replace the layer's lane for the same param.",
    ),
    ("remove_lane.param", "The param whose lane is removed."),
    (
        "gesture.gesture",
        "The gesture to add, or to replace the one with the same id.",
    ),
    ("remove_gesture.id", "The id of the gesture to remove."),
    (
        "performance.performance",
        "The layer's whole performance setting; omitted fields return to their defaults.",
    ),
    (
        "velocity.start",
        "Window start, in beats: notes starting at or after it change.",
    ),
    ("velocity.end", "Window end, in beats (exclusive)."),
    (
        "delta",
        "Added to the velocity of every note starting in the window.",
    ),
    (
        "velocity.delta_to",
        "The amount goes evenly from delta at start to this at end: a crescendo or a fading roll. Omitted, it stays at delta.",
    ),
    (
        "tempo.bpm",
        "The new tempo; note positions stay in beats, so the piece plays faster or slower.",
    ),
    ("length.beats", "The new length of the score in beats."),
    (
        "section.section",
        "The section to add, or to replace the one with the same id.",
    ),
    ("remove_section.id", "The id of the section to remove."),
    ("capture.id", "A new motif id."),
    (
        "capture.start",
        "Phrase start, in beats; no note may cross it.",
    ),
    (
        "capture.end",
        "Phrase end, in beats (exclusive); no note may cross it.",
    ),
    ("replay.id", "The motif to replay."),
    ("replay.start", "Where the phrase starts, in beats."),
    (
        "transpose",
        "Semitones to move every replayed note (12 is an octave).",
    ),
    (
        "velocity_delta",
        "Added to the velocity of every replayed note.",
    ),
    (
        "replay.omit",
        "Indexes (from 0) of motif notes to leave out.",
    ),
    (
        "replace",
        "Replace notes already in the span (whole span, rests included); otherwise an occupied span is refused.",
    ),
    ("remove_motif.id", "The id of the motif to remove."),
    ("lock.lock", "The lock to add."),
    ("unlock.id", "The id of the lock to remove."),
    (
        "preferences.preferences",
        "The whole preferences object, replacing the old one.",
    ),
    (
        "pattern.pattern",
        "The pattern to print as notes into a layer.",
    ),
    ("add_layer.id", "The new layer's id."),
    (
        "remove_layer.layer",
        "The layer to remove, with its notes and settings.",
    ),
    // Patterns.
    (
        "groove.start",
        "Window start, in beats: notes starting at or after it move.",
    ),
    (
        "groove.end",
        "Window end, in beats (exclusive). Omitted: the score's end.",
    ),
    (
        "groove.swing",
        "Where the second of two steps falls within the pair: 0.5 is straight, 0.667 a triplet. Notes more than a tenth of a step from it stay.",
    ),
    (
        "groove.step",
        "The step that swings, in beats: 0.5 for eighths, 0.25 for sixteenths.",
    ),
    (
        "groove.late_ms",
        "Moves every note later by this many milliseconds; negative is earlier, never before beat 0.",
    ),
    (
        "groove.spread_ms",
        "Moves each note by up to this either way, small amounts likelier.",
    ),
    (
        "groove.seed",
        "Chooses the spread; the same seed gives the same notes. Omitted: the score's seed.",
    ),
    ("chop.layer", "The audio layer that receives the clips."),
    (
        "chop.source",
        "The recording's source hash from audio import.",
    ),
    ("chop.converted", "Its converted hash from audio import."),
    ("chop.beat", "Where the first line starts, in beats."),
    ("chop.step", "Beats per step; 0.25 is a sixteenth."),
    (
        "chop.from",
        "Start of the used part of the recording, in seconds.",
    ),
    (
        "chop.to",
        "End of it, in seconds: at most the length_seconds audio import returned.",
    ),
    (
        "chop.bpm",
        "The recording's own tempo. Slices then follow the score's tempo by tape speed, and without at slice N starts N steps after from.",
    ),
    (
        "chop.at",
        "Start of each slice in seconds; slice 0 is the first.",
    ),
    ("chop.names", "More slice starts in seconds, by name."),
    (
        "chop.speed",
        "Tape speed of every slice, instead of the one from bpm; 1 without bpm.",
    ),
    ("chop.gain", "Linear gain of every slice."),
    (
        "chop.fade_in",
        "Fade in, in seconds, at most a third of a slice.",
    ),
    (
        "chop.fade_out",
        "Fade out, in seconds, at most a third of a slice.",
    ),
    (
        "chop.bar",
        "Steps in each line; a line of another length is refused.",
    ),
    ("chop.pattern", "Lines of tokens, played one after another."),
    ("pattern.layer", "The layer that receives the notes."),
    ("pattern.start", "Start, in beats, on the 1/480-beat grid."),
    ("pattern.end", "End, in beats (exclusive), on the grid."),
    (
        "step",
        "Spacing of the slots in beats: 1 quarter notes, 0.5 eighths, 0.25 sixteenths.",
    ),
    ("pattern.key", "One MIDI note to repeat (60 is middle C)."),
    (
        "chord",
        "MIDI notes to play in turn (an arpeggio), in the order given.",
    ),
    (
        "held",
        "Follow the notes held by another layer at each slot (an arpeggio over its chords).",
    ),
    (
        "order",
        "The order of pitches: played, up, down, up_down, down_up, or a list of indexes.",
    ),
    ("octave", "Octaves to shift every pitch, -3..3."),
    (
        "octaves",
        "How many octaves the pitches span, copying them upwards.",
    ),
    (
        "pattern.range",
        "Lowest and highest MIDI note kept, [low, high]; pitches outside are left out.",
    ),
    (
        "phase",
        "reset: the order starts at start; continue: it runs as if it had started at beat 0.",
    ),
    (
        "rhythm",
        "One character per slot, repeating: x a hit, X an accented hit, . a rest.",
    ),
    (
        "euclid",
        "[hits, steps]: spread hits as evenly as possible over steps slots, masking the rhythm.",
    ),
    (
        "rotate",
        "Slots to shift the rhythm and euclid masks ahead.",
    ),
    (
        "gate",
        "Note length as a fraction of the step, above 0 to 1 (1 joins notes on a legato layer).",
    ),
    ("pattern.vel", "Velocity of x hits, 1..127."),
    ("accent", "Velocity of X hits, above vel + vary."),
    (
        "pattern.omit",
        "Probability of skipping each x hit, 0..1 (the pitch order still advances).",
    ),
    ("vary", "Random ± velocity on x hits."),
    (
        "cut",
        "Where a new note starts while an earlier one holds the same key, end the earlier note there instead of refusing. A new note that runs into a later one ends there too.",
    ),
    (
        "pattern.seed",
        "Seeds omit and vary; default: the project's seed.",
    ),
    // Recipes.
    (
        "recipes.id",
        "Select one recipe, to adapt its values and get its ops.",
    ),
    ("recipes.kind", "Filter by kind."),
    (
        "role",
        "Filter by musical role (bed, answer, anchor, space...).",
    ),
    ("character", "Filter by character (warm, dark, sparse...)."),
    ("tags", "Filter: every tag must match."),
    ("match_values", "Filter by the recipe's default values."),
    ("recipes.layer", "The layer the ops will write to."),
    ("recipes.start", "Where a timed recipe starts, in beats."),
    ("recipes.end", "Where a timed recipe ends, in beats."),
    (
        "values",
        "Override the recipe's numeric values by name (see each recipe's values).",
    ),
    (
        "recipes.bpm",
        "gain_ranges: the score's tempo, to turn seconds into beats.",
    ),
    (
        "ranges",
        "gain_ranges: the time ranges to lower, in seconds.",
    ),
    (
        "ranges.start",
        "Start, in seconds from the start of the piece.",
    ),
    ("ranges.end", "End, in seconds."),
    (
        "recipes.points",
        "gain_ranges: the layer's existing gain lane, to merge the dips into.",
    ),
    // Requests.
    ("suggest.from", "The earlier chord's beat."),
    ("suggest.at", "The chord to revoice, by beat."),
    (
        "suggest.range",
        "Lowest and highest MIDI note allowed, [low, high].",
    ),
    ("preview.start", "Window start, in beats."),
    ("preview.end", "Window end, in beats (exclusive)."),
    ("loops", "How many times the window plays."),
    ("block_frames", "Processing block size in frames."),
    (
        "join_ms",
        "Fade at each edge of every loop pass, through zero, in milliseconds (not a crossfade); 0 turns the fades off and can click.",
    ),
    ("paced", "Run in real time instead of as fast as possible."),
    (
        "live",
        "Read edits from standard input while it runs (needs paced).",
    ),
    ("edits", "Changes during the capture, in frame order."),
    (
        "frame",
        "When, in 48 kHz frames from the start of the capture.",
    ),
    (
        "edits.param",
        "gain: a factor on the layer; tone_offset: added to its tone.",
    ),
    ("edits.value", "The new gain factor or tone offset."),
    ("audition.start", "Start, in beats."),
    (
        "audition.end",
        "End, in beats (exclusive); omit for the end of the print, 4 s tail included.",
    ),
    ("solo", "Hear only these layers (the score is unchanged)."),
    (
        "audition.mute",
        "Leave out these layers (the score is unchanged).",
    ),
    ("compare", "Two versions: take names or @current."),
    (
        "aligned",
        "Write A.wav and B.wav to a new directory, padding the shorter with trailing silence.",
    ),
    (
        "match",
        "Turn the louder version down to the quieter one's loudness.",
    ),
    (
        "gap_seconds",
        "Silence between the two versions, in seconds.",
    ),
    ("seconds", "The target length of the file, in seconds."),
    ("markers", "Moments that must land, in seconds."),
    ("marker.id", "A name for the moment."),
    ("at", "When, in seconds from the start."),
    (
        "land",
        "What the moment must land on: a grid line of the tempo, or the start of a note.",
    ),
    (
        "tolerance_ms",
        "How far a moment may be from its landing, in milliseconds.",
    ),
    (
        "subdivision",
        "Grid lines per beat: 1 beats, 2 eighths, 3 triplets, 4 sixteenths.",
    ),
    ("beats_per_bar", "Beats per bar, for bars in the report."),
    ("bpm_min", "Slowest tempo to try."),
    ("bpm_max", "Fastest tempo to try."),
    ("bpm_step", "Tempo step to search in."),
    ("count", "How many candidates to return."),
    (
        "fade_seconds",
        "Fade-out at the end of the file, in seconds; 0 cuts.",
    ),
    (
        "target_lufs",
        "Loudness to reach by one gain, in LUFS (integrated).",
    ),
    ("ceiling_dbfs", "Highest sample peak allowed, in dBFS."),
    (
        "ceiling_dbtp",
        "Highest delivery true peak allowed in dBTP, including at unity.",
    ),
    (
        "limiter",
        "Opt in to linked stereo limiting before quantization if constant gain alone cannot fit.",
    ),
    (
        "loudest",
        "As loud as both ceilings allow by one constant gain: without target_lufs, or instead of refusing a target that does not fit.",
    ),
    (
        "deliver.gain",
        "Exact linear delivery gain; mutually exclusive with target_lufs.",
    ),
    (
        "fit_file.gain",
        "Exact linear delivery gain; mutually exclusive with target_lufs.",
    ),
    (
        "overwrite",
        "Allow replacement of an unverified regular WAV destination. Verified deliveries need no flag.",
    ),
    (
        "cues.beats_per_bar",
        "Beats per bar, for bar numbers in the cue sheet.",
    ),
    (
        "base",
        "The version to start from: a take name or @current.",
    ),
    (
        "take_mix.layers",
        "For each layer id, the take (or @current) to take it from.",
    ),
];

/// The integer rule, on every integer field.
const INTEGER: &str = "Write an integer literal (1, not 1.0): PHYZOME refuses 1.0 here although JSON Schema accepts it.";

fn meaning(context: &str, field: &str) -> Option<&'static str> {
    let context = if context == "clip_edit" {
        "clip"
    } else {
        context
    };
    let key = format!("{context}.{field}");
    MEANINGS
        .iter()
        .find(|(k, _)| *k == key)
        .or_else(|| MEANINGS.iter().find(|(k, _)| *k == field))
        .map(|(_, m)| *m)
}

/// Give every property its meaning, unless it already has a description,
/// and every integer the integer rule.
fn describe_fields(schema: &mut Value, context: &str) {
    let Value::Object(map) = schema else { return };
    if map.get("type").and_then(Value::as_str) == Some("integer") {
        let text = match map.get("description").and_then(Value::as_str) {
            Some(d) if !d.contains(INTEGER) => format!("{d} {INTEGER}"),
            Some(d) => d.to_string(),
            None => INTEGER.to_string(),
        };
        map.insert("description".into(), text.into());
    }
    // An edit op names its own context.
    let context = map
        .get("properties")
        .and_then(|p| p.get("op"))
        .and_then(|o| o.get("const"))
        .and_then(Value::as_str)
        .unwrap_or(context)
        .to_string();
    if let Some(Value::Object(props)) = map.get_mut("properties") {
        for (name, sub) in props.iter_mut() {
            if let Some(m) = meaning(&context, name)
                && let Value::Object(s) = sub
            {
                let text = match s.get("description").and_then(Value::as_str) {
                    Some(d) if !d.starts_with(m) => format!("{m} {d}"),
                    Some(d) => d.to_string(),
                    None => m.to_string(),
                };
                s.insert("description".into(), text.into());
            }
            // An inline object's fields read in the property's context.
            describe_fields(sub, name);
        }
    }
    for key in ["items", "additionalProperties"] {
        if let Some(sub) = map.get_mut(key) {
            describe_fields(sub, &context);
        }
    }
    if let Some(Value::Array(prefix)) = map.get_mut("prefixItems") {
        for sub in prefix {
            describe_fields(sub, &context);
        }
    }
    for key in ["oneOf", "allOf"] {
        if let Some(Value::Array(subs)) = map.get_mut(key) {
            for sub in subs {
                describe_fields(sub, &context);
            }
        }
    }
}

/// Test helpers: compare the schema with what serde itself accepts.
#[cfg(test)]
pub(crate) mod check {
    use serde::de::DeserializeOwned;
    use serde_json::{Value, json};

    /// The names serde lists after "expected" in `error`.
    pub(crate) fn listed(error: &str) -> Vec<String> {
        let tail = error.split_once("expected").map_or("", |(_, t)| t);
        let tail = tail.split(" at line").next().unwrap_or(tail);
        let mut names: Vec<String> = tail
            .split('`')
            .skip(1)
            .step_by(2)
            .map(String::from)
            .collect();
        names.sort();
        names
    }

    /// The fields serde accepts for `T`: it lists them when it refuses an
    /// unknown one. `base` carries a tag (`op`) where `T` needs one.
    pub(crate) fn serde_fields<T: DeserializeOwned>(base: Value) -> Vec<String> {
        let mut v = base;
        v["zz_unknown"] = json!(0);
        let error = match serde_json::from_value::<T>(v) {
            Ok(_) => panic!("an unknown field was accepted"),
            Err(e) => e.to_string(),
        };
        assert!(error.contains("unknown field"), "{error}");
        listed(&error)
    }

    /// The properties the schema of `name` allows at `pointer`, through
    /// `$ref` and `allOf`.
    pub(crate) fn schema_fields(name: &str, pointer: &str) -> Vec<String> {
        let doc = super::of(name).unwrap();
        let node = doc
            .pointer(pointer)
            .unwrap_or_else(|| panic!("{name}{pointer}"));
        let mut names = vec![];
        collect(&doc, node, &mut names);
        names.sort();
        names.dedup();
        names
    }

    fn collect(doc: &Value, node: &Value, names: &mut Vec<String>) {
        if let Some(r) = node.get("$ref").and_then(Value::as_str) {
            let target = &doc["$defs"][r.trim_start_matches("#/$defs/")];
            collect(doc, target, names);
        }
        if let Some(props) = node.get("properties").and_then(Value::as_object) {
            names.extend(props.keys().cloned());
        }
        for sub in node
            .get("allOf")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect(doc, sub, names);
        }
    }

    pub(crate) fn assert_fields<T: DeserializeOwned>(name: &str, pointer: &str, base: Value) {
        let mut schema = schema_fields(name, pointer);
        // The tag is the schema's own property, not the struct's.
        if base.get("op").is_some() {
            schema.retain(|k| k != "op");
        }
        assert_eq!(serde_fields::<T>(base), schema, "{name}{pointer}");
    }
}

#[cfg(test)]
mod tests {
    use super::check::{assert_fields, listed, schema_fields};
    use super::*;
    use crate::{
        control::{Curve, Gesture, Lane, Link, Performance, Point as NativePoint},
        memory::{Kind, Lock, Memory, Motif, Preferences, Section},
        model::{Drum, Layer, Note, Point, Project, Synth, Target, Wave},
    };

    #[test]
    fn levels_outline_fits_the_longest_print() {
        let mut p = crate::testing::ensemble();
        p.beats = model::most_beats(p.bpm);
        p.validate().unwrap();
        let (_, frames) = crate::audio::grid(&p);
        let props = &levels_output()["properties"];
        let rate = props["sample_rate"]["const"].as_u64().unwrap() as usize;
        let limit = &props["layers"]["items"]["properties"]["outline"]["maxItems"];
        assert_eq!(frames, (model::MAX_SCORE_SECONDS as usize + 4) * rate);
        assert_eq!(limit, &json!(frames.div_ceil(rate)));
        p.beats = p.beats.next_up();
        assert!(p.validate().is_err());
    }

    #[test]
    fn every_object_lists_exactly_the_fields_serde_accepts() {
        let none = json!({});
        assert_fields::<Project>("project", "", none.clone());
        assert_fields::<crate::video::VideoReference>("project", "/properties/video", none.clone());
        assert_fields::<crate::tempo::TempoPoint>(
            "project",
            "/properties/tempo_map/items",
            none.clone(),
        );
        assert_fields::<Layer>("project", "/$defs/layer", none.clone());
        assert_fields::<model::VoiceProcessing>("project", "/$defs/voice_processing", none.clone());
        assert_fields::<model::Resonator>("project", "/$defs/resonator", none.clone());
        assert_fields::<model::Continuous>("project", "/$defs/continuous", none.clone());
        assert_fields::<Synth>("project", "/$defs/synth", none.clone());
        assert_fields::<Drum>("project", "/$defs/drum", none.clone());
        assert_fields::<Note>("project", "/$defs/note", none.clone());
        assert_fields::<Point>("project", "/$defs/cc1_point", none.clone());
        assert_fields::<NativePoint>("project", "/$defs/native_point", none.clone());
        assert_fields::<Lane>("project", "/$defs/lane/oneOf/0", none.clone());
        assert_fields::<Gesture>("project", "/$defs/gesture", none.clone());
        assert_fields::<Link>("project", "/$defs/link/oneOf/0", none.clone());
        assert_fields::<Performance>("project", "/$defs/performance", none.clone());
        assert_fields::<Memory>("project", "/$defs/memory", none.clone());
        assert_fields::<Section>("project", "/$defs/section", none.clone());
        assert_fields::<Motif>("project", "/$defs/motif", none.clone());
        assert_fields::<Lock>("project", "/$defs/lock", none.clone());
        assert_fields::<Preferences>("project", "/$defs/preferences", none.clone());
        assert_fields::<new::LayerSpec>("new", "/$defs/layer_spec", none.clone());
        assert_fields::<pattern::Pattern>("edit", "/$defs/pattern", none.clone());
        assert_fields::<chop::Chop>("edit", "/$defs/chop", none.clone());
        assert_fields::<timing::Marker>("fit", "/$defs/marker", none.clone());
        // One request type serves fit, fit FILE and deliver; each refuses
        // the fields the others use.
        let mut timing: Vec<String> = ["fit", "fit_file", "deliver"]
            .iter()
            .flat_map(|n| schema_fields(n, ""))
            .collect();
        timing.sort();
        timing.dedup();
        assert_eq!(check::serde_fields::<timing::Request>(none), timing);
    }

    #[test]
    fn every_edit_op_has_a_summary_in_the_index() {
        let doc = of("edit").unwrap();
        let ops = doc["$defs"]["edit_op"]["oneOf"].as_array().unwrap();
        let name = |op: &Value| {
            op["properties"]["op"]["const"]
                .as_str()
                .unwrap()
                .to_string()
        };
        for op in ops {
            let summary = op_summary(&name(op), op);
            assert!(!summary.is_empty(), "{}: no summary", name(op));
        }
        for (listed, _) in OP_SUMMARIES {
            assert!(
                ops.iter().any(|op| name(op) == *listed),
                "{listed}: no such op"
            );
        }
    }

    #[test]
    fn every_edit_op_and_its_fields_match_serde() {
        let doc = of("edit").unwrap();
        let ops = doc["$defs"]["edit_op"]["oneOf"].as_array().unwrap();
        let names: Vec<String> = ops
            .iter()
            .map(|b| b["properties"]["op"]["const"].as_str().unwrap().to_string())
            .collect();
        let error = serde_json::from_value::<edit::Edit>(json!({"op": "zz"}))
            .err()
            .unwrap()
            .to_string();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(listed(&error), sorted);
        for (i, name) in names.iter().enumerate() {
            if name == "set" {
                // `Edit::Set` carries the fields of both its single-param
                // branches (gain_db has both the absolute and relative
                // ones) and its `values` branch (several params at once):
                // union the two before comparing with what serde accepts.
                let branches = ops[i]["oneOf"].as_array().unwrap();
                let j = branches
                    .iter()
                    .position(|b| b["properties"]["param"]["const"] == "gain_db")
                    .unwrap();
                let k = branches
                    .iter()
                    .position(|b| b["properties"].get("values").is_some())
                    .unwrap();
                let mut schema =
                    schema_fields("edit", &format!("/$defs/edit_op/oneOf/{i}/oneOf/{j}"));
                schema.extend(schema_fields(
                    "edit",
                    &format!("/$defs/edit_op/oneOf/{i}/oneOf/{k}"),
                ));
                schema.sort();
                schema.dedup();
                schema.retain(|f| f != "op");
                assert_eq!(
                    check::serde_fields::<edit::Edit>(json!({"op": name})),
                    schema
                );
                continue;
            }
            let pointer = format!("/$defs/edit_op/oneOf/{i}");
            assert_fields::<edit::Edit>("edit", &pointer, json!({"op": name}));
        }
    }

    #[test]
    fn enums_match_the_types_that_read_them() {
        let error = |v: Value| {
            serde_json::from_value::<Curve>(v)
                .err()
                .map(|e| e.to_string())
        };
        let mut curves: Vec<String> = control::CURVES.iter().map(|c| c.to_string()).collect();
        curves.sort();
        assert_eq!(listed(&error(json!("zz")).unwrap()), curves);
        for (i, c) in control::CURVES.iter().enumerate() {
            let curve: Curve = serde_json::from_value(json!(c)).unwrap();
            assert_eq!(curve as usize, i, "CURVES is in the enum's order");
        }
        let lands = serde_json::from_value::<timing::Land>(json!("zz"))
            .err()
            .unwrap()
            .to_string();
        assert_eq!(listed(&lands), timing::LANDS);
        for t in model::TARGETS {
            serde_json::from_value::<Target>(json!(t)).unwrap();
        }
        for w in model::WAVES {
            serde_json::from_value::<Wave>(json!(w)).unwrap();
        }
        for k in memory::KINDS {
            serde_json::from_value::<Kind>(json!(k)).unwrap();
        }
        assert!(serde_json::from_value::<Target>(json!("zz")).is_err());
        assert!(serde_json::from_value::<Wave>(json!("zz")).is_err());
        assert!(serde_json::from_value::<Kind>(json!("zz")).is_err());
        // Every param, as lanes and links describe them, with its own range.
        let doc = of("project").unwrap();
        for def in ["lane", "link"] {
            let branches = doc["$defs"][def]["oneOf"].as_array().unwrap();
            assert_eq!(branches.len(), Param::ALL.len());
            for (b, p) in branches.iter().zip(Param::ALL) {
                assert_eq!(b["properties"]["param"]["const"], p.id());
                serde_json::from_value::<Param>(json!(p.id())).unwrap();
            }
        }
        assert_eq!(
            doc["$defs"]["layer"]["properties"]["voice"]["enum"],
            json!(model::VOICES)
        );
    }

    #[test]
    fn only_the_declared_keywords_are_used() {
        fn walk(v: &Value, at: &str) {
            if let Value::Object(m) = v {
                for (k, x) in m {
                    assert!(KEYWORDS.contains(&k.as_str()), "{at}: {k}");
                    match k.as_str() {
                        "properties" | "$defs" => {
                            for (name, sub) in x.as_object().unwrap() {
                                walk(sub, &format!("{at}/{k}/{name}"));
                            }
                        }
                        "items" | "additionalProperties" => walk(x, &format!("{at}/{k}")),
                        "oneOf" | "allOf" => {
                            for (i, sub) in x.as_array().unwrap().iter().enumerate() {
                                walk(sub, &format!("{at}/{k}/{i}"));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let all = command(None).unwrap();
        for (name, entry) in all["inputs"].as_object().unwrap() {
            walk(&entry["schema"], name);
            let entry_doc = &entry["schema"];
            assert_eq!(entry_doc["$schema"], DIALECT);
            assert!(
                !entry_doc["examples"].as_array().unwrap().is_empty(),
                "{name}"
            );
        }
        assert_eq!(all["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            all["inputs"]["project"]["schema"]["properties"]["version"]["const"],
            1
        );
    }

    #[test]
    fn explain_names_the_field_where_it_is_and_what_is_allowed() {
        // Through the real parsers: the message up to serde's position.
        let say = |name: &str, input: &str| {
            let text = match name {
                "edit" => edit::apply(&crate::testing::ensemble(), input).unwrap_err(),
                "new" => new::run(std::path::Path::new("/nonexistent/n.json"), input).unwrap_err(),
                "fit" => timing::fit(input).unwrap_err(),
                _ => {
                    let e = serde_json::from_str::<crate::model::Project>(input).unwrap_err();
                    explain(name, input, &e)
                }
            };
            let text = text.split(" (at line ").next().unwrap().to_string();
            text.split_once(": ")
                .filter(|(head, _)| head.starts_with("invalid "))
                .map_or(text.clone(), |(_, rest)| rest.to_string())
        };
        assert_eq!(
            say(
                "edit",
                r#"[{"op":"tempo","bpm":120},{"op":"insert","layer":"bass","note":{"beat":0,"len":1,"key":300,"vel":9}}]"#
            ),
            "op 1 (insert): note.key must be in 0..=127, got 300"
        );
        assert_eq!(
            say("edit", r#"{"op":"sett"}"#),
            "op 0 (sett): op: unknown variant \"sett\"; allowed: \"set\", \"clip\", \"duck\", \"clear_duck\", \"effects\", \"group\", \"clear_group\", \"voice_processing\", \"clear_voice_processing\", \"resonators\", \"clear_resonators\", \"continuous\", \"clear_continuous\", \"insert\", \"notes\", \"modify\", \"remove\", \"automation\", \"lane\", \"remove_lane\", \"gesture\", \"remove_gesture\", \"performance\", \"clear_performance\", \"velocity\", \"tempo\", \"video\", \"clear_video\", \"length\", \"section\", \"remove_section\", \"capture\", \"replay\", \"remove_motif\", \"lock\", \"unlock\", \"preferences\", \"reset_preferences\", \"pattern\", \"chop\", \"groove\", \"add_layer\", \"remove_layer\", \"harmony\""
        );
        assert_eq!(
            say(
                "edit",
                r#"{"op":"set","layer":"bass","param":"drive","value":"x"}"#
            ),
            // set's value is any JSON for serde; the op itself checks it.
            "op 0 (set): value: drive expected number, got string \"x\""
        );
        assert_eq!(
            say(
                "new",
                r#"{"title":"t","bpm":90,"beats":8,"layers":[{"id":"a","voice":"pad","gian":1}]}"#
            ),
            "layers[0] (a): unknown field `gian`; allowed fields: gain, id, pan, space, tone, voice"
        );
        assert_eq!(
            say(
                "fit",
                r#"{"seconds":3,"markers":[{"id":"m","at":1,"land":"beat"}]}"#
            ),
            "markers[0] (m): land: unknown variant \"beat\"; allowed: \"grid\", \"note\""
        );
        assert_eq!(
            say(
                "project",
                r#"{"version":1,"title":"t","bpm":90,"beats":8,"seed":0,"layers":[{"id":"a","voice":"pad","gain":1,"pan":0,"tone":0,"space":0,"mute":false,"notes":[],"automation":[],"bass_mono_hz":"x"}]}"#
            ),
            "layers[0] (a): bass_mono_hz must be a number: 0 or in 40..=300, got string \"x\""
        );
    }

    #[test]
    fn dedup_keeps_the_first_of_each_repeated_value_in_order() {
        let a = json!({"op":"set","layer":"x","param":"tone","value":0.1});
        let b = json!({"op":"set","layer":"y","param":"tone","value":0.2});
        assert_eq!(
            dedup(vec![a.clone(), b.clone(), a.clone(), a.clone(), b.clone()]),
            vec![a, b]
        );
    }
}
