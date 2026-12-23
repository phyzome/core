use super::Performance;
use crate::model::{Drum, Synth, VOICES};
use crate::{edit, model, new};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const ALL: &[&str] = &VOICES;
pub(crate) const ANALOG: &[&str] = &["poly", "round", "velvet"];
const VELVET: &[&str] = &["velvet"];
const PULSED: &[&str] = &["poly", "velvet"];
const KIT: &[&str] = &["thump", "rim", "tick"];

#[derive(Serialize)]
#[serde(untagged)]
enum Base {
    Fixed(f64),
    Source(&'static str),
}
use Base::{Fixed, Source};

#[derive(Serialize)]
pub(crate) struct Spec {
    pub param: Param,
    pub min: f64,
    pub max: f64,
    unit: &'static str,
    pub scale: &'static str,
    pub scope: &'static str,
    pub voices: &'static [&'static str],
    default: Base,
}

// Keep wire names, lookup slots, limits and the discovery table in lockstep.
macro_rules! params {
    ($($key:ident: $id:literal, $min:expr, $max:expr, $unit:literal, $scale:literal,
       $scope:literal, $voices:ident, $default:expr;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
        #[serde(try_from = "String")]
        pub enum Param {
            $(#[serde(rename = $id)] $key,)+
        }
        impl TryFrom<String> for Param {
            type Error = String;
            fn try_from(s: String) -> Result<Self, String> {
                match s.as_str() {
                    $($id => Ok(Self::$key),)+
                    _ => Err(format!(
                        "unknown lane parameter: {:?}; allowed: {}",
                        crate::model::clip(&s),
                        [$($id,)+].join(", ")
                    )),
                }
            }
        }
        impl Param {
            pub const ALL: &[Param] = &[$(Param::$key,)+];
            /// The wire name, as in JSON.
            pub fn id(self) -> &'static str {
                match self {
                    $(Self::$key => $id,)+
                }
            }
            pub(crate) fn spec(self) -> Spec {
                match self {
                    $(Self::$key => Spec {
                        param: self, min: $min, max: $max, unit: $unit, scale: $scale,
                        scope: $scope, voices: $voices, default: $default,
                    },)+
                }
            }
        }
    }
}

params! {
    Tone: "tone", 0., 1., "fraction", "linear", "held", ANALOG, Source("layer.tone");
    Drive: "drive", 0., 1., "fraction", "linear", "held", ANALOG, Source("synth.drive");
    DetuneCents: "detune_cents", 0., 30., "cents", "linear", "held", ANALOG, Source("synth.detune_cents");
    LfoDepth: "lfo_depth", 0., 1., "fraction", "linear", "held", ANALOG, Source("synth.lfo_depth");
    LfoHz: "lfo_hz", 0.01, 30., "Hz", "log", "held", ANALOG, Source("synth.lfo_hz");
    Thickness: "thickness", 0., 1., "fraction", "linear", "held", VELVET, Source("synth.thickness");
    Pwm: "pwm", 0., 1., "fraction", "linear", "held", VELVET, Source("synth.pwm");
    CutoffHz: "cutoff_hz", 35., 16000., "Hz", "log", "held", ANALOG, Source("synth.cutoff_hz");
    Resonance: "resonance", 0., 1., "fraction", "linear", "held", ANALOG, Source("synth.resonance");
    Strike: "strike", 0., 1., "fraction", "linear", "onset", KIT, Source("drum.strike");
    Damping: "damping", 0., 1., "fraction", "linear", "onset", KIT, Source("drum.damping");
    Noise: "noise", 0., 1., "fraction", "linear", "onset", KIT, Source("drum.noise");
    Body: "body", 0., 1., "fraction", "linear", "onset", KIT, Source("drum.body");
    DecayMs: "decay_ms", 20., 600., "ms", "log", "onset", KIT, Source("drum.decay_ms");
    TuneSemitones: "tune_semitones", -12., 12., "semitones", "linear", "onset", KIT, Source("drum.tune_semitones");
    Gain: "gain", 0., 2., "amplitude", "linear", "mix", ALL, Source("layer.gain");
    Pan: "pan", -1., 1., "balance", "linear", "mix", ALL, Source("layer.pan");
    Width: "width", 0., 1.6, "factor", "linear", "mix", ALL, Source("layer.width");
    DelaySend: "delay_send", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    RoomSend: "room_send", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    ChorusSend: "chorus_send", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    DelayMs: "delay_ms", 10., 1500., "ms", "log", "mix", ALL, Fixed(375.);
    DelayFeedback: "delay_feedback", 0., 0.85, "fraction", "linear", "mix", ALL, Fixed(0.32);
    DelayHz: "delay_hz", 200., 18000., "Hz", "log", "mix", ALL, Fixed(6000.);
    RoomDecay: "room_decay", 0.2, 8., "s", "log", "mix", ALL, Fixed(1.8);
    RoomDamping: "room_damping", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.5);
    EqDb: "eq_db", -12., 12., "dB", "linear", "mix", ALL, Fixed(0.);
    EqHz: "eq_hz", 40., 16000., "Hz", "log", "mix", ALL, Fixed(1500.);
    EqQ: "eq_q", 0.25, 6., "Q", "log", "mix", ALL, Fixed(0.8);
    CompMix: "comp_mix", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    ThresholdDb: "threshold_db", -60., 0., "dB", "linear", "mix", ALL, Fixed(-18.);
    Ratio: "ratio", 1., 10., "ratio", "linear", "mix", ALL, Fixed(2.);
    CompAttackMs: "comp_attack_ms", 1., 200., "ms", "log", "mix", ALL, Fixed(25.);
    CompReleaseMs: "comp_release_ms", 10., 1500., "ms", "log", "mix", ALL, Fixed(180.);
    MakeupDb: "makeup_db", -12., 12., "dB", "linear", "mix", ALL, Fixed(0.);
    Color: "color", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    PitchSemitones: "pitch_semitones", -12., 12., "semitones", "linear", "held", ANALOG, Fixed(0.);
    NoiseLowpassHz: "noise_lowpass_hz", 0., 20000., "Hz", "linear", "continuous", ANALOG, Fixed(0.);
    NoiseHighpassHz: "noise_highpass_hz", 0., 20000., "Hz", "linear", "continuous", ANALOG, Fixed(0.);
    ModRatio: "mod_ratio", 0.25, 16., "ratio", "log", "held", ANALOG, Fixed(2.);
    AmDepth: "am_depth", 0., 1., "fraction", "linear", "held", ANALOG, Fixed(0.);
    RingMix: "ring_mix", 0., 1., "fraction", "linear", "held", ANALOG, Fixed(0.);
    FmIndex: "fm_index", 0., 2., "rad", "linear", "held", ANALOG, Fixed(0.);
    Crush: "crush", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    Fold: "fold", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    HardClip: "hard_clip", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    PingPong: "ping_pong", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    DelaySyncBeats: "delay_sync_beats", 0., 4., "beats", "linear", "mix", ALL, Fixed(0.);
    NoiseResonance: "noise_resonance", 0., 1., "fraction", "linear", "continuous", ANALOG, Fixed(0.);
    LowPassHz: "low_pass_hz", 20., 20000., "Hz", "log", "mix", ALL, Fixed(20000.);
    HighPassHz: "high_pass_hz", 20., 20000., "Hz", "log", "mix", ALL, Fixed(20.);
    PassResonance: "pass_resonance", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    PulseWidth: "pulse_width", 0.05, 0.95, "fraction", "linear", "held", PULSED, Source("synth.pulse_width");
    Dry: "dry", 0., 1., "fraction", "linear", "mix", ALL, Fixed(1.);
    DelayLevel: "delay_level", 0., 4., "factor", "linear", "mix", ALL, Fixed(1.);
    RoomLevel: "room_level", 0., 4., "factor", "linear", "mix", ALL, Fixed(1.);
    LfoSyncBeats: "lfo_sync_beats", 0., 64., "beats", "linear", "held", ANALOG, Fixed(0.);
    VowelSound: "vowel_sound", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
    VowelMix: "vowel_mix", 0., 1., "fraction", "linear", "mix", ALL, Fixed(0.);
}

impl Param {
    /// The controls with no field in the score: `set` keeps such a value as a
    /// lane with one point.
    pub(crate) fn all_lane_only() -> impl Iterator<Item = Param> {
        let fixed = |p: &Param| matches!(p.spec().default, Fixed(_));
        Self::ALL.iter().copied().filter(fixed)
    }

    /// What is heard without a lane, of a control with no field in the score.
    pub(crate) fn fixed(self) -> Option<f64> {
        match self.spec().default {
            Fixed(value) => Some(value),
            Source(_) => None,
        }
    }

    pub(crate) fn lane_only(id: &str) -> Option<Param> {
        Self::all_lane_only().find(|p| p.id() == id)
    }
}

// The same wire name may have different defaults and applicability for
// different operations (e.g. tone, or drum vs performance decay_ms).
fn controls(patches: &Value, performance: &Value, fixed: &Value, defaults: &Value) -> Vec<Value> {
    let mut rows = vec![
        json!({"op":"duck","id":"layer","unit":"layer_id","scale":"reference",
            "default":"required","voices":ALL,"replaces":"duck","field":"settings.layer",
            "reference":"a different existing layer, sampled pre-duck"}),
        json!({"op":"duck","id":"also","unit":"layer_id","scale":"reference",
            "default":"none","voices":ALL,"replaces":"duck","field":"settings.also","max_items":model::MAX_ALSO,
            "reference":"more different existing layers"}),
        json!({"op":"tempo","id":"beat","scope":"score","voices":[],"replaces":"tempo_map",
            "unit":"beats","scale":"linear","min":0,"max":model::MAX_BEATS,"default":"required",
            "constraint":"strictly increasing within the score"}),
        json!({"op":"tempo","id":"bpm","scope":"score","voices":[],"replaces":"tempo_map",
            "unit":"BPM","scale":"linear","min":model::BPM[0],"max":model::BPM[1],"default":"required",
            "constraint":"match base bpm at beat zero; score at most 360 seconds"}),
        json!({"op":"tempo","id":"curve","scope":"score","voices":[],"replaces":"tempo_map",
            "unit":"curve","scale":"choice","choices":["step","ramp"],"default":"step",
            "constraint":"ramp requires a following point"}),
        json!({"op":"clip","id":"gain","default":1,"unit":"amplitude",
            "scale":"linear","min":0,"max":4,"voices":["audio"]}),
        json!({"op":"clip","id":"reverse","default":false,"unit":"boolean",
            "scale":"choice","choices":[false,true],"voices":["audio"]}),
        json!({"op":"clip","id":"formant_preservation","default":0,"unit":"fraction",
            "scale":"linear","min":0,"max":1,"voices":["audio"]}),
        json!({"op":"clip","id":"correction_cents","default":"bypass","unit":"cents",
            "scale":"linear","min":-150,"max":150,"voices":["audio"],"time":"10ms","max_cells":12000}),
        json!({"op":"continuous","id":"color","unit":"color","scale":"choice","choices":["white","pink","brown"],
            "default":"required","voices":ANALOG,"replaces":"continuous"}),
        json!({"op":"continuous","id":"seed","unit":"integer","scale":"linear","min":0,"max":u32::MAX,
            "default":"required","voices":ANALOG,"replaces":"continuous"}),
        json!({"op":"automation","id":"cc1","unit":"fraction","scale":"linear",
            "min":0,"max":1,"default":0.5,"voices":ALL,"time":"beats"}),
        json!({"op":"gesture","id":"position","unit":"fraction","scale":"linear",
            "min":0,"max":1,"default":"required","voices":ALL,"time":"beats","links":"lane"}),
    ];
    for &(id, min, max) in model::DUCK_LIMITS {
        let (unit, scale) = match id {
            "drop_db" => ("dB", "linear"),
            "attack_ms" | "release_ms" | "length_ms" => ("ms", "log"),
            _ => unreachable!(),
        };
        let default = if id == "length_ms" {
            "auto"
        } else {
            "required"
        };
        rows.push(
            json!({"op":"duck","id":id,"unit":unit,"scale":scale,"min":min,"max":max,
            "default":default,"voices":ALL,"replaces":"duck"}),
        );
    }
    for id in ["fade_in", "fade_out"] {
        rows.push(
            json!({"op":"clip","id":id,"default":0,"unit":"seconds","scale":"linear",
            "min":0,"max":model::MAX_SCORE_SECONDS,"voices":["audio"],
            "constraint":"at most the clip's playback duration"}),
        );
    }
    for &(id, min, max) in model::VOICE_PROCESSING_LIMITS {
        let unit = match id {
            "de_ess_db" => "dB",
            "ceiling_dbtp" => "dBTP",
            _ => unreachable!(),
        };
        rows.push(
            json!({"op":"voice_processing","id":id,"unit":unit,"scale":"linear",
            "min":min,"max":max,"default":"bypass","voices":["audio"],"replaces":"voice_processing"}),
        );
    }
    for &(id, min, max) in model::RESONATOR_LIMITS {
        let (unit, scale) = match id {
            "frequency_hz" => ("Hz", "log"),
            "decay_ms" => ("ms", "log"),
            "amplitude" => ("amplitude", "linear"),
            _ => unreachable!(),
        };
        rows.push(json!({"op":"resonators","id":id,"unit":unit,"scale":scale,"min":min,"max":max,"default":"required","voices":KIT,"replaces":"resonators","min_modes":1,"max_modes":model::MAX_RESONATORS}));
    }
    let [low, high] = model::RESONATOR_KEY;
    rows.push(
        json!({"op":"resonators","id":"resonator_key","unit":"MIDI key","scale":"linear",
        "min":low,"max":high,"default":"absent","voices":KIT,"replaces":"resonators"}),
    );
    for (id, default, unit, scale, min, max) in [
        ("pitch", 0, "semitones", "linear", -48., 48.),
        ("speed", 1, "factor", "log", 1. / 16., 16.),
        ("stretch", 1, "factor", "log", 1. / 16., 16.),
    ] {
        rows.push(
            json!({"op":"clip","id":id,"default":default,"unit":unit,"scale":scale,
            "min":min,"max":max,"voices":["audio"]}),
        );
        rows.push(
            json!({"op":"clip","id":format!("{id}_curve"),"default":format!("clip.{id}"),"unit":unit,"scale":scale,
            "min":min,"max":max,"voices":["audio"],"time":"output_fraction"}),
        );
    }
    for p in Param::ALL {
        let mut row = json!(p.spec());
        row["op"] = json!("lane");
        row["max_writers_per_layer"] = json!(1);
        row["time"] = json!("beats");
        row["id"] = row.as_object_mut().unwrap().remove("param").unwrap();
        rows.push(row);
    }
    for (group, names, voices) in [
        ("layer", &edit::SET_LAYER[..], ALL),
        ("synth", &edit::SET_SYNTH[..], ANALOG),
        ("drum", &edit::SET_DRUM[..], KIT),
    ] {
        for &name in names {
            let voices = match name {
                "thickness" | "pwm" => VELVET,
                "pulse_width" => PULSED,
                _ => voices,
            };
            let mut row = if let Some(spec) = fixed.get(name) {
                spec.clone()
            } else {
                let lane = Param::ALL.iter().find(|p| p.id() == name).unwrap().spec();
                json!({"min":lane.min,"max":lane.max,"unit":lane.unit,"scale":lane.scale})
            };
            row["op"] = json!("set");
            if let Some(rule) = crate::schema::relative_set(name) {
                row["by"] = json!(rule);
            }
            row["id"] = json!(name);
            row["group"] = json!(group);
            row["voices"] = json!(voices);
            if matches!(name, "thickness" | "pwm") {
                row["required_in_patch"] = json!(VELVET);
            }
            if matches!(name, "cutoff_hz" | "resonance" | "pulse_width") {
                row["off"] = json!("auto");
            }
            row["default"] = match name {
                // Voice is mandatory on creation. Setting the current voice is a no-op.
                "voice" => json!("layer.voice"),
                "cutoff_hz" | "resonance" | "pulse_width" => json!("auto"),
                "mute" => json!(false),
                "width" => json!(1.),
                "bass_mono_hz" => json!(0.),
                "pan" => json!(new::DEFAULT_PAN),
                _ if fixed[name].get("default").is_some() => fixed[name]["default"].clone(),
                _ => {
                    let mut values = json!({});
                    for &voice in voices {
                        let layer = &defaults["voices"][voice];
                        values[voice] = match group {
                            "layer" => layer[name].clone(),
                            _ => patches[voice][group][name].clone(),
                        };
                    }
                    values
                }
            };
            rows.push(row);
        }
    }
    for (name, spec) in performance.as_object().unwrap() {
        let mut row = spec.clone();
        row["op"] = json!("performance");
        row["replaces"] = json!("performance");
        row["id"] = json!(name);
        if row.get("min").is_none() {
            row["choices"] = json!([false, true]);
            row["unit"] = json!("boolean");
            row["scale"] = json!("choice");
        }
        if name == "glide_ms" {
            row["requires_nonzero"] = json!({"legato":true});
        }
        if name == "lfo_start" {
            row["requires_nonzero"] = json!({"lfo_restart":true});
        }
        rows.push(row);
    }
    rows
}

// A static field left out of the file at its default.
fn plain(table: &model::Limits, id: &str, unit: &str, scale: &str, default: f64) -> Value {
    let (min, max) = model::limit(table, id);
    json!({"min":min,"max":max,"unit":unit,"scale":scale,"default":default})
}

pub fn catalog() -> Value {
    let (min_db, max_db) = edit::gain_db_limits();
    let defaults = new::defaults();
    let mut gain_db = json!({});
    for voice in VOICES {
        gain_db[voice] = json!(20. * defaults["voices"][voice]["gain"].as_f64().unwrap().log10());
    }
    let mut patches = json!({});
    for voice in VOICES {
        if let Some(p) = Synth::for_voice(voice) {
            patches[voice] = json!({"synth": p});
        }
        if let Some(p) = Drum::for_voice(voice) {
            patches[voice] = json!({"drum": p});
        }
    }
    let performance = Performance::catalog();
    let [low, high] = model::BASS_MONO_HZ;
    let (attack_min, attack_max) = model::limit(model::SYNTH_LIMITS, "attack_ms");
    let (release_min, release_max) = model::limit(model::SYNTH_LIMITS, "release_ms");
    let (space_min, space_max) = model::limit(model::LAYER_LIMITS, "space");
    let fixed = json!({
        "gain_db": {"alias_for":"gain","unit":"dB","scale":"linear","min":min_db,"max":max_db,
            "off":"silence","default":gain_db,"conversion":"20 * log10(gain); silence for zero"},
        "voice": {"choices": VOICES, "on_change": "reset synth and drum","unit":"voice","scale":"choice",
            "requires_compatible":["lanes","gestures","performance","notes","clips","continuous","resonators","voice_processing"]},
        "mute": {"choices": [false,true],"unit":"boolean","scale":"choice"},
        "space": {"min":space_min,"max":space_max,"unit":"fraction","scale":"linear"},
        "bass_mono_hz": {"min":low,"max":high,"off":0,"default":0,"unit":"Hz","scale":"log"},
        "lfo_target": {"choices":model::TARGETS,"unit":"target","scale":"choice"},
        "lfo_wave": {"choices":model::WAVES,"unit":"waveform","scale":"choice"},
        "attack_ms": {"min":attack_min,"max":attack_max,"unit":"ms","scale":"log"},
        "release_ms": {"min":release_min,"max":release_max,"unit":"ms","scale":"log"},
        "filter_mode": {"choices":model::FILTER_MODES,"unit":"filter","scale":"choice","default":"low"},
        "osc_wave": {"choices":model::OSC_WAVES,"unit":"waveform","scale":"choice","default":"default"},
        "lfo2_hz": plain(model::SYNTH_LIMITS, "lfo2_hz", "Hz", "log", 1.),
        "lfo2_depth": plain(model::SYNTH_LIMITS, "lfo2_depth", "fraction", "linear", 0.),
        "lfo2_wave": {"choices":model::WAVES,"unit":"waveform","scale":"choice","default":"sine"},
        "lfo2_target": {"choices":model::TARGETS,"unit":"target","scale":"choice","default":"filter"},
        "sweep_semitones": plain(model::DRUM_LIMITS, "sweep_semitones", "semitones", "linear", 0.),
        "sweep_ms": plain(model::DRUM_LIMITS, "sweep_ms", "ms", "log", model::SWEEP_MS)
    });
    json!({
        "controls": controls(&patches, &performance, &fixed, &defaults),
        "version": env!("CARGO_PKG_VERSION"), "time": "beats", "voices": VOICES,
        "about": {
            "controls": "Key by (op,id). Inclusive min/max, choices or a reference; off is an extra value. Defaults are constants, per-voice maps or fallback sources; required means no default. Voices permit non-default settings; score-scoped tempo_map points have no layer. See schema edit OP and schema edit full for request forms and cross-field rules.",
            "params": "lane targets: each control a lane or gesture can move over time, and the voices a lane can move it on. It is not the list of what `set` accepts.",
            "set": "what the `set` op accepts: `layer` fields (tone among them) on any layer of any voice; `synth` fields on poly, round and velvet; `drum` fields on thump, rim and tick. `static_only` fields are set, never laned. `lane` names are kept as a lane with one point, on the voices and within the limits `params` gives them; one that already moves is refused. Use absolute `value` or, for gain_db and tone only, numeric `by` (not both). Limits describe absolute values. Several params of one layer can instead be set in one op with `values` (an object of param to value, or to {\"by\": number} where a relative change exists), applied all or nothing; `voice` is not allowed there.",
            "fixed_per_layer": "a layer's fixed controls are its `set` fields: the layer fields plus its voice's patch, whose defaults are in `patch_defaults`. `performance` lists the performance options and the voices each applies to."
        },
        "params": Param::ALL.iter().map(|p| p.spec()).collect::<Vec<_>>(),
        "patch_defaults": patches,
        "performance": performance,
        "curves": ["linear","smooth","hold","exponential","log","bezier"],
        "limits": {"native_points": super::MAX_POINTS, "points_per_curve": super::MAX_CURVE},
        "set": {
            "layer": ["gain","gain_db","pan","width","tone","space","bass_mono_hz","mute","voice"],
            "synth": ["drive","detune_cents","lfo_depth","lfo_hz","lfo_target","lfo_wave","attack_ms","release_ms","thickness","pwm","cutoff_hz","resonance","pulse_width","filter_mode","osc_wave","lfo2_hz","lfo2_depth","lfo2_wave","lfo2_target"],
            "drum": ["noise","strike","damping","body","decay_ms","tune_semitones","sweep_semitones","sweep_ms"],
            "lane": Param::all_lane_only().collect::<Vec<_>>(),
            "static_only": fixed
        }
    })
}
