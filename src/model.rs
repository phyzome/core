use crate::control::{self, Gesture, Lane, Performance};
use crate::memory::{self, Memory};
use serde::{Deserialize, Serialize};

pub const PPQ: u16 = 480;
pub const MAX_LAYERS: usize = 32;
pub(crate) const VOICES: [&str; 15] = [
    "kick", "bass", "hat", "snare", "pad", "lead", "pluck", "poly", "round", "velvet", "thump",
    "rim", "tick", "audio", "group",
];

/// Inclusive limits of the plain numeric fields, by wire name. Validation,
/// `schema` and the error messages all read these tables, so the three cannot
/// drift apart.
pub(crate) type Limits = [(&'static str, f64, f64)];
pub(crate) const BPM: [f64; 2] = [30., 300.];
pub(crate) const LAYER_LIMITS: &Limits = &[
    ("gain", 0., 2.),
    ("pan", -1., 1.),
    ("width", 0., 1.6),
    ("tone", 0., 1.),
    ("space", 0., 1.),
];
/// `bass_mono_hz` is 0 (off) or in this range.
pub(crate) const BASS_MONO_HZ: [f64; 2] = [40., 300.];
pub(crate) const SYNTH_LIMITS: &Limits = &[
    ("lfo_hz", 0.01, 30.),
    ("lfo_depth", 0., 1.),
    ("detune_cents", 0., 30.),
    ("drive", 0., 1.),
    ("attack_ms", 1., 2500.),
    ("release_ms", 10., 3000.),
    ("thickness", 0., 1.),
    ("pwm", 0., 1.),
    ("cutoff_hz", 35., 16000.),
    ("resonance", 0., 1.),
    ("pulse_width", 0.05, 0.95),
    ("lfo2_hz", 0.01, 30.),
    ("lfo2_depth", 0., 1.),
];
pub(crate) const VOICE_PROCESSING_LIMITS: &Limits =
    &[("de_ess_db", -60., 0.), ("ceiling_dbtp", -24., 0.)];
pub(crate) const DUCK_LIMITS: &Limits = &[
    ("drop_db", 0., 60.),
    ("attack_ms", 0.1, 5000.),
    ("release_ms", 0.1, 10000.),
    ("length_ms", 1., 5000.),
];
/// Triggers of a duck besides its first.
pub(crate) const MAX_ALSO: usize = 7;
pub(crate) const MAX_RESONATORS: usize = 8;
/// The MIDI key at which a custom bank sounds as written.
pub(crate) const RESONATOR_KEY: [f64; 2] = [0., 127.];
pub(crate) const RESONATOR_LIMITS: &Limits = &[
    ("frequency_hz", 20., 18000.),
    ("amplitude", 0., 1.),
    ("decay_ms", 5., 4000.),
];
pub(crate) const DRUM_LIMITS: &Limits = &[
    ("noise", 0., 1.),
    ("strike", 0., 1.),
    ("damping", 0., 1.),
    ("decay_ms", 20., 600.),
    ("tune_semitones", -12., 12.),
    ("body", 0., 1.),
    ("sweep_semitones", -24., 24.),
    ("sweep_ms", 1., 500.),
];
pub(crate) const TITLE_BYTES: usize = 256;
pub(crate) const SAVED_BY_BYTES: usize = 64;
/// Per project, across all layers.
pub(crate) const MAX_NOTES: usize = 16384;
pub(crate) const MAX_AUTOMATION: usize = 8192;
/// Summed note gates, in seconds.
pub(crate) const MAX_HELD_SECONDS: f64 = 10800.;
/// A score lasts at most this long before the tail: `beats <= bpm * 6`.
pub(crate) const MAX_SCORE_SECONDS: f64 = 360.;
const MAX_SCORE_MINUTES: f64 = MAX_SCORE_SECONDS / 60.;
/// So no beat position is ever past this: the longest score at the fastest tempo.
pub(crate) const MAX_BEATS: f64 = MAX_SCORE_MINUTES * BPM[1];
/// The last frame a clip can start at.
pub(crate) const MAX_FRAME: u64 = MAX_SCORE_SECONDS as u64 * 48_000 - 1;
/// What one print may write, stems and mix together. Layers times length:
/// each is at its limit in a sensible score, but not both.
pub(crate) const MAX_PRINT_BYTES: u64 = 3 << 30;
pub(crate) const MAX_LAYER_CLIPS: usize = 2048;
pub(crate) const MAX_CLIPS: usize = 4096;
/// Summed clip playback per layer, in seconds.
pub(crate) const MAX_CLIP_SECONDS: usize = 1800;

/// The longest score at this tempo.
pub(crate) fn most_beats(bpm: f64) -> f64 {
    bpm * MAX_SCORE_MINUTES
}
pub(crate) const ID_PATTERN: &str = "^[a-z][a-z0-9_]{0,31}$";

/// The 24-bit stereo WAV files of a print: its stems and the mix. A layer in a
/// group has no stem of its own.
pub(crate) fn print_bytes(layers: &[Layer], frames: f64) -> u64 {
    let stems = layers.iter().filter(|l| l.group.is_none()).count();
    (stems as u64 + 1) * (44 + 6 * (frames.ceil() as u64 + 4 * 48_000))
}

/// The limits of `name` in `table`. Panics on a name that is not there: the
/// tables and their readers are both in this crate.
pub(crate) fn limit(table: &Limits, name: &str) -> (f64, f64) {
    let (_, min, max) = table
        .iter()
        .find(|(n, ..)| *n == name)
        .unwrap_or_else(|| panic!("no limit for {name}"));
    (*min, *max)
}

/// Check `value` against `name`'s limits in `table`, naming it `prefix` + `name`.
pub(crate) fn within(table: &Limits, prefix: &str, name: &str, value: f64) -> Result<(), String> {
    let (min, max) = limit(table, name);
    range(&format!("{prefix}{name}"), value, min, max)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub version: u32,
    /// The PHYZOME version that saved the file, as the file says. Saving writes
    /// the running version. Files from before 0.7.7 say nothing.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub saved_by: Option<String>,
    pub title: String,
    pub bpm: f64,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub tempo_map: Vec<crate::tempo::TempoPoint>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub video: Option<crate::video::VideoReference>,
    pub beats: f64,
    pub seed: u64,
    #[serde(deserialize_with = "objects")]
    pub layers: Vec<Layer>,
    #[serde(
        default,
        deserialize_with = "memory::read",
        skip_serializing_if = "memory::empty"
    )]
    pub memory: Option<Memory>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub voice_processing: Option<VoiceProcessing>,
    #[serde(
        default,
        deserialize_with = "present_modes",
        skip_serializing_if = "Option::is_none"
    )]
    pub resonators: Option<Vec<Resonator>>,
    /// Only with `resonators`.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub resonator_key: Option<f64>,
    /// Independent of the note scheduler and gated kit noise.
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub continuous: Option<Continuous>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub duck: Option<Duck>,
    /// The layer with voice `group` this one plays through. Its sound then
    /// reaches the mix, and the print's stems, only as part of that layer.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<String>,
    /// Effects that keep their settings and are not heard.
    #[serde(
        default,
        deserialize_with = "crate::switches::list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub off: Vec<crate::switches::Effect>,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub clips: Vec<Clip>,
    pub id: String,
    pub voice: String,
    pub gain: f64,
    pub pan: f64,
    #[serde(default = "unity", skip_serializing_if = "is_unity")]
    pub width: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bass_mono_hz: f64,
    pub tone: f64,
    pub space: f64,
    pub mute: bool,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub synth: Option<Synth>,
    #[serde(
        default,
        deserialize_with = "present_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub drum: Option<Drum>,
    /// Use `None` for defaults. JSON and MIDI omit `Some(Performance::default())`
    /// too; reading either form normalizes it to `None`.
    #[serde(
        default,
        deserialize_with = "control::performance",
        skip_serializing_if = "control::default_performance"
    )]
    pub performance: Option<Performance>,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub lanes: Vec<Lane>,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub gestures: Vec<Gesture>,
    #[serde(deserialize_with = "objects")]
    pub notes: Vec<Note>,
    #[serde(deserialize_with = "objects")]
    pub automation: Vec<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceProcessing {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub de_ess_db: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub ceiling_dbtp: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resonator {
    pub frequency_hz: f64,
    pub amplitude: f64,
    /// Time to -60 dB while the gate stays open.
    pub decay_ms: f64,
}

fn present_modes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<Resonator>>, D::Error> {
    objects(d).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Continuous {
    pub color: NoiseColor,
    pub seed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", try_from = "String")]
pub enum NoiseColor {
    White,
    Pink,
    Brown,
}

impl TryFrom<String> for NoiseColor {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "white" => Ok(Self::White),
            "pink" => Ok(Self::Pink),
            "brown" => Ok(Self::Brown),
            _ => Err("expected white, pink or brown"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Duck {
    pub layer: String,
    pub drop_db: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    /// More layers that trigger it, besides `layer`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    /// How long each note or clip of a trigger holds the layer down. Without
    /// it the trigger's own sound decides.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub length_ms: Option<f64>,
}

impl Duck {
    /// The layers it listens to.
    pub(crate) fn triggers(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.layer).chain(&self.also)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionPoint {
    pub at: f64,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub source: String,
    pub converted: String,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub start: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub beat: Option<f64>,
    // Frames after `beat`: split and repeat pieces stay joined at any tempo.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub beat_offset_frames: Option<usize>,
    #[serde(default)]
    pub from: f64,
    pub to: f64,
    #[serde(default = "unity")]
    pub speed: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pitch: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub formant_preservation: f64,
    #[serde(default = "unity", skip_serializing_if = "is_unity")]
    pub stretch: f64,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub speed_curve: Vec<MotionPoint>,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub pitch_curve: Vec<MotionPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub correction_cents: Vec<i16>,
    #[serde(
        default,
        deserialize_with = "objects",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub stretch_curve: Vec<MotionPoint>,
    #[serde(default = "unity")]
    pub gain: f64,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default)]
    pub reverse: bool,
    // A split partitions the printed clock, not independently rounded trims.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub split_frames: Option<usize>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tape_offset: Option<usize>,
    #[serde(skip)]
    pub(crate) samples: std::sync::Arc<Vec<[f32; 2]>>,
}

impl Clip {
    pub(crate) fn bounds(&self, beat: f64) -> (usize, usize, usize, usize) {
        let start = self
            .start
            .map_or_else(|| self.beat.unwrap_or_default() * beat, |s| s * 48000.);
        let a = (self.from * 48000.).round() as usize;
        let b = (self.to * 48000.).round() as usize;
        (
            (start.round() as usize).saturating_add(self.beat_offset_frames.unwrap_or(0)),
            a,
            b,
            self.split_frames
                .unwrap_or_else(|| self.playback_frames(b.saturating_sub(a))),
        )
    }

    pub(crate) fn timed_bounds(
        &self,
        clock: crate::tempo::Clock<'_>,
    ) -> (usize, usize, usize, usize) {
        let (start, a, b, len) = self.bounds(0.);
        let offset = self.beat_offset_frames.unwrap_or(0);
        let beat = |beat| clock.frame(beat).saturating_add(offset);
        (self.beat.map_or(start, beat), a, b, len)
    }

    fn validate(&self, clock: crate::tempo::Clock<'_>, frames: usize) -> Result<(), String> {
        for hash in [&self.source, &self.converted] {
            if hash.len() != 64
                || !hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("source and converted hashes must match ^[0-9a-f]{64}$".into());
            }
        }
        if let Some(s) = self.start {
            range("start", s, 0., MAX_SCORE_SECONDS)?;
        }
        if let Some(b) = self.beat {
            range("beat", b, 0., MAX_BEATS)?;
        }
        if self.start.is_some() == self.beat.is_some() {
            return Err("provide exactly one of start (seconds) or beat".into());
        }
        if let Some(n) = self.beat_offset_frames {
            if self.beat.is_none() {
                return Err("beat_offset_frames requires beat, not start".into());
            }
            range("beat_offset_frames", n as f64, 0., MAX_FRAME as f64)?;
        }
        range("from", self.from, 0., 600.)?;
        range("to", self.to, self.from, 600.)?;
        range("speed", self.speed, 1. / 16., 16.)?;
        self.validate_motion()?;
        range("gain", self.gain, 0., 4.)?;
        if let Some(n) = self.split_frames {
            range("split_frames", n as f64, 1., (MAX_FRAME + 1) as f64)?;
        }
        if let Some(n) = self.tape_offset {
            range("tape_offset", n as f64, 0., MAX_FRAME as f64)?;
        }
        let (start, a, b, len) = self.timed_bounds(clock);
        if !self.correction_cents.is_empty() {
            if a != 0
                || self.reverse
                || self.speed != 1.
                || self.stretch != 1.
                || self.pitch != 0.
                || self.split_frames.is_some()
                || !self.speed_curve.is_empty()
                || !self.pitch_curve.is_empty()
                || !self.stretch_curve.is_empty()
            {
                return Err(
                    "correction_cents requires forward, unsplit, original playback from frame zero"
                        .into(),
                );
            }
            if self.correction_cents.len() != len.div_ceil(480)
                || self
                    .correction_cents
                    .iter()
                    .any(|v| !(-150..=150).contains(v))
            {
                return Err(
                    "correction_cents: provide one integer -150..150 per 480 frames or []".into(),
                );
            }
        }
        if a >= b || len == 0 || len > frames.saturating_sub(start) {
            return Err("clip from..to must cover at least one frame and fit the score".into());
        }
        if let Some(offset) = self.tape_offset
            && (self.split_frames.is_none()
                || self.transformed()
                || offset > (MAX_FRAME as usize + 1).saturating_sub(len))
        {
            return Err("invalid tape_offset for split".into());
        }
        if self.split_frames.is_some() {
            let advance = self.advance(1.);
            let error = (len as f64 * advance - (b - a) as f64).abs();
            // A tape cut retains ceil(phase + (len-1)*speed) + 1
            // source frames. A nested cut can start almost a frame in.
            let mut tolerance = 2. + advance;
            if !self.transformed() {
                tolerance = tolerance.max(3. - self.speed);
            }
            if !error.is_finite() || error > tolerance {
                return Err("split_frames inconsistent with source trim".into());
            }
        }
        range("fade_in", self.fade_in, 0., len as f64 / 48000.)?;
        range("fade_out", self.fade_out, 0., len as f64 / 48000.)
    }
}

// serde's derived structs also accept positional arrays. Require named fields,
// without going through Value (which would silently collapse duplicate keys).
pub(crate) fn object<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<T, D::Error> {
    struct Map<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Map<T> {
        type Value = T;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a JSON object")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    d.deserialize_map(Map(std::marker::PhantomData))
}

#[derive(Deserialize)]
#[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
pub(crate) struct Object<T>(#[serde(deserialize_with = "object")] pub T);

pub(crate) fn objects<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    Vec::<Object<T>>::deserialize(d).map(|items| items.into_iter().map(|v| v.0).collect())
}

fn present_object<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    object(d).map(Some)
}

// Only an omitted field can select defaults, never an explicit JSON null.
pub(crate) fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn unity() -> f64 {
    1.
}
fn is_unity(v: &f64) -> bool {
    *v == 1.
}
fn is_zero(v: &f64) -> bool {
    *v == 0.
}
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}
fn sweep_ms() -> f64 {
    SWEEP_MS
}
fn is_sweep_ms(v: &f64) -> bool {
    *v == SWEEP_MS
}
/// The pitch sweep's length unless a drum gives its own.
pub(crate) const SWEEP_MS: f64 = 60.;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drum {
    pub noise: f64,
    pub strike: f64,
    pub damping: f64,
    pub decay_ms: f64,
    pub tune_semitones: f64,
    pub body: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sweep_semitones: f64,
    #[serde(default = "sweep_ms", skip_serializing_if = "is_sweep_ms")]
    pub sweep_ms: f64,
}

impl Drum {
    pub fn for_voice(voice: &str) -> Option<Self> {
        let [noise, strike, damping, decay_ms, body] = match voice {
            "thump" => [0.025, 0.60, 0.54, 340., 0.90],
            "rim" => [0.16, 0.58, 0.59, 175., 0.74],
            "tick" => [0.04, 0.55, 0.63, 110., 0.65],
            _ => return None,
        };
        Some(Self {
            noise,
            strike,
            damping,
            decay_ms,
            tune_semitones: 0.,
            body,
            sweep_semitones: 0.,
            sweep_ms: SWEEP_MS,
        })
    }

    fn validate(&self) -> Result<(), String> {
        let check = |name, value| within(DRUM_LIMITS, "drum.", name, value);
        check("noise", self.noise)?;
        check("strike", self.strike)?;
        check("damping", self.damping)?;
        check("decay_ms", self.decay_ms)?;
        check("tune_semitones", self.tune_semitones)?;
        check("body", self.body)?;
        check("sweep_semitones", self.sweep_semitones)?;
        check("sweep_ms", self.sweep_ms)
    }
}

/// The wire names of `Target` and `Wave`, for `schema`.
pub(crate) const TARGETS: [&str; 5] = ["filter", "pitch", "level", "pan", "pulse_width"];
pub(crate) const WAVES: [&str; 5] = ["sine", "triangle", "square", "sample_hold", "smooth_random"];
/// The wire names of `OscWave` and `FilterMode`.
pub(crate) const OSC_WAVES: [&str; 5] = ["default", "saw", "pulse", "triangle", "sine"];
pub(crate) const FILTER_MODES: [&str; 3] = ["low", "band", "high"];

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum Target {
    #[default]
    Filter,
    Pitch,
    Level,
    Pan,
    PulseWidth,
}

impl TryFrom<String> for Target {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "filter" => Ok(Self::Filter),
            "pitch" => Ok(Self::Pitch),
            "level" => Ok(Self::Level),
            "pan" => Ok(Self::Pan),
            "pulse_width" => Ok(Self::PulseWidth),
            _ => Err("expected filter, pitch, level, pan or pulse_width"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
pub enum Wave {
    #[default]
    Sine,
    Triangle,
    Square,
    SampleHold,
    SmoothRandom,
}

impl TryFrom<String> for Wave {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "sine" => Ok(Self::Sine),
            "triangle" => Ok(Self::Triangle),
            "square" => Ok(Self::Square),
            "sample_hold" => Ok(Self::SampleHold),
            "smooth_random" => Ok(Self::SmoothRandom),
            _ => Err("expected sine, triangle, square, sample_hold or smooth_random"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", try_from = "String")]
pub enum OscWave {
    #[default]
    Default,
    Saw,
    Pulse,
    Triangle,
    Sine,
}

impl TryFrom<String> for OscWave {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "default" => Ok(Self::Default),
            "saw" => Ok(Self::Saw),
            "pulse" => Ok(Self::Pulse),
            "triangle" => Ok(Self::Triangle),
            "sine" => Ok(Self::Sine),
            _ => Err("expected default, saw, pulse, triangle or sine"),
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", try_from = "String")]
pub enum FilterMode {
    #[default]
    Low,
    Band,
    High,
}

impl TryFrom<String> for FilterMode {
    type Error = &'static str;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "low" => Ok(Self::Low),
            "band" => Ok(Self::Band),
            "high" => Ok(Self::High),
            _ => Err("expected low, band or high"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Synth {
    pub lfo_hz: f64,
    pub lfo_depth: f64,
    pub lfo_target: Target,
    pub lfo_wave: Wave,
    pub detune_cents: f64,
    pub drive: f64,
    pub attack_ms: f64,
    pub release_ms: f64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub thickness: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pwm: Option<f64>,
    /// The three optional values are the voice's own when absent.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub cutoff_hz: Option<f64>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub resonance: Option<f64>,
    /// Poly and velvet only.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub pulse_width: Option<f64>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub filter_mode: FilterMode,
    #[serde(default, skip_serializing_if = "is_default")]
    pub osc_wave: OscWave,
    #[serde(default = "unity", skip_serializing_if = "is_unity")]
    pub lfo2_hz: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lfo2_depth: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub lfo2_wave: Wave,
    #[serde(default, skip_serializing_if = "is_default")]
    pub lfo2_target: Target,
}

impl Synth {
    /// How wide its pulse is without a lane: as asked, or as the voice has it.
    pub(crate) fn own_width(&self) -> f64 {
        self.pulse_width.unwrap_or(match self.osc_wave {
            OscWave::Pulse => 0.5,
            _ if self.thickness.is_some() => 0.49,
            _ => 0.45,
        })
    }

    pub fn for_voice(voice: &str) -> Option<Self> {
        let [
            lfo_hz,
            lfo_depth,
            detune_cents,
            drive,
            attack_ms,
            release_ms,
        ] = match voice {
            "poly" => [0.18, 0.28, 7., 0.5, 36., 420.],
            "round" => [0.22, 0.12, 3., 0.55, 19., 80.],
            "velvet" => [0.12, 0.34, 8., 0.55, 115., 650.],
            _ => return None,
        };
        Some(Self {
            lfo_hz,
            lfo_depth,
            detune_cents,
            drive,
            attack_ms,
            release_ms,
            lfo_wave: Wave::Sine,
            lfo_target: Target::Filter,
            thickness: (voice == "velvet").then_some(0.72),
            pwm: (voice == "velvet").then_some(0.55),
            cutoff_hz: None,
            resonance: None,
            pulse_width: None,
            filter_mode: FilterMode::default(),
            osc_wave: OscWave::default(),
            lfo2_hz: 1.,
            lfo2_depth: 0.,
            lfo2_wave: Wave::default(),
            lfo2_target: Target::default(),
        })
    }

    fn validate(&self, voice: &str) -> Result<(), String> {
        let check = |name, value| within(SYNTH_LIMITS, "synth.", name, value);
        match (voice, self.thickness, self.pwm) {
            ("velvet", Some(thickness), Some(pwm)) => {
                check("thickness", thickness)?;
                check("pwm", pwm)?;
            }
            ("velvet", _, _) => {
                return Err(
                    "synth: velvet patch needs thickness and pwm; supply both, or omit synth for the voice's defaults"
                        .into(),
                );
            }
            ("poly" | "round", None, None) => (),
            ("poly" | "round", _, _) => {
                return Err(format!(
                    "synth: thickness and pwm require velvet; this layer's voice is {voice}, so omit them"
                ));
            }
            _ => {
                return Err(format!(
                    "synth: synth settings require poly, round or velvet; this layer's voice is {voice}, so omit synth"
                ));
            }
        }
        check("lfo_hz", self.lfo_hz)?;
        check("lfo_depth", self.lfo_depth)?;
        check("detune_cents", self.detune_cents)?;
        check("drive", self.drive)?;
        check("attack_ms", self.attack_ms)?;
        check("release_ms", self.release_ms)?;
        if voice == "round" {
            if self.pulse_width.is_some() {
                return Err("synth: pulse_width requires poly or velvet; this layer's voice is round, so omit it".into());
            }
            for (name, target) in [
                ("lfo_target", self.lfo_target),
                ("lfo2_target", self.lfo2_target),
            ] {
                if target == Target::PulseWidth {
                    return Err(format!(
                        "synth: {name} pulse_width requires poly or velvet; this layer's voice is round"
                    ));
                }
            }
        }
        for (name, value) in [
            ("cutoff_hz", self.cutoff_hz),
            ("resonance", self.resonance),
            ("pulse_width", self.pulse_width),
        ] {
            if let Some(value) = value {
                check(name, value)?;
            }
        }
        check("lfo2_hz", self.lfo2_hz)?;
        check("lfo2_depth", self.lfo2_depth)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub beat: f64,
    pub len: f64,
    pub key: u8,
    pub vel: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub beat: f64,
    pub value: f64,
}

pub(crate) fn tick(beat: f64) -> u32 {
    tick_at(beat, PPQ)
}

pub(crate) fn tick_at(beat: f64, ppq: u16) -> u32 {
    let ticks = beat * f64::from(ppq);
    // The same endpoint may come from (start + duration) or the next
    // onset. Treat only floating-point noise around half ticks as a tie.
    if (ticks.fract() - 0.5).abs() <= 4. * f64::EPSILON * ticks {
        ticks.ceil() as u32
    } else {
        ticks.round() as u32
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 32
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Caller input repeated in a message, cut to 64 characters so a huge
/// wrong value cannot make a huge error.
pub(crate) fn clip(text: &str) -> String {
    const MAX: usize = 64;
    if text.chars().count() <= MAX {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX).collect();
    format!("{head}… ({} bytes)", text.len())
}

/// At most 20 names, then how many more: a "what exists" list stays short.
pub(crate) fn names<'a>(items: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = items.collect();
    let mut out: Vec<String> = all.iter().take(20).map(|s| clip(s)).collect();
    if all.len() > 20 {
        out.push(format!("and {} more", all.len() - 20));
    }
    out.join(", ")
}

/// Why `id` is not a valid id, in words an agent can act on.
pub(crate) fn id_rule(what: &str, id: &str) -> String {
    format!(
        "invalid or duplicate {what} id: {:?} must match {ID_PATTERN} (a lowercase letter, then up to 31 lowercase letters, digits or _)",
        clip(id)
    )
}

pub(crate) fn range(name: &str, value: f64, min: f64, max: f64) -> Result<(), String> {
    if !(min..=max).contains(&value) {
        return Err(format!("{name} must be in {min}..={max}, got {value}"));
    }
    Ok(())
}

/// `items[index] (id)`: where a list entry is, for error messages.
pub(crate) fn at(items: &str, index: usize, id: &str) -> String {
    format!("{items}[{index}] ({id})")
}

impl Project {
    /// The group a layer plays through.
    pub(crate) fn group_of(&self, layer: &Layer) -> Option<&Layer> {
        let id = layer.group.as_ref()?;
        self.layers.iter().find(|l| l.id == *id)
    }

    /// Muted itself or with its group.
    pub(crate) fn muted(&self, layer: &Layer) -> bool {
        layer.mute || self.group_of(layer).is_some_and(|g| g.mute)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "version: expected project version 1 (the project format version, not the tool version), got {}",
                self.version
            ));
        }
        if self.saved_by.as_ref().is_some_and(|v| {
            v.is_empty() || v.len() > SAVED_BY_BYTES || !v.bytes().all(|b| b.is_ascii_graphic())
        }) {
            return Err(format!(
                "saved_by: expected a PHYZOME version such as 0.7.7, at most {SAVED_BY_BYTES} characters; leave it out if unknown"
            ));
        }
        if self.title.trim().is_empty()
            || self.title.len() > TITLE_BYTES
            || self.title.contains(char::is_control)
        {
            return Err(format!(
                "title: expected nonempty title without controls, at most {TITLE_BYTES} bytes; got {} bytes",
                self.title.len()
            ));
        }
        if let Some(video) = &self.video {
            video.validate()?;
        }
        range("bpm", self.bpm, BPM[0], BPM[1])?;
        let clock = self.clock();
        if clock.variable() {
            range("beats", self.beats, 1. / f64::from(PPQ), MAX_BEATS)?;
        } else if !(1. / f64::from(PPQ)..=most_beats(self.bpm)).contains(&self.beats) {
            return Err(format!(
                "beats must be in {}..={} (one MIDI tick up to {MAX_SCORE_MINUTES} × bpm: {MAX_SCORE_SECONDS} seconds at {} BPM), got {}",
                1. / f64::from(PPQ),
                most_beats(self.bpm),
                self.bpm,
                self.beats
            ));
        }
        clock.validate(self.beats)?;
        if clock.variable() && clock.frames(self.beats) > MAX_SCORE_SECONDS * 48000. + 1e-6 {
            return Err(format!(
                "tempo_map: score exceeds {MAX_SCORE_SECONDS} seconds"
            ));
        }
        if !(1..=MAX_LAYERS).contains(&self.layers.len()) {
            return Err(format!(
                "layers: expected 1..={MAX_LAYERS} layers, got {}",
                self.layers.len()
            ));
        }
        let print = print_bytes(&self.layers, clock.frames(self.beats));
        if print > MAX_PRINT_BYTES {
            let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
            return Err(format!(
                "layers: {} stems of {:.0} seconds and the mix would print {:.2} GiB of audio, and a print holds at most {} GiB: shorten the score or use fewer layers",
                self.layers.iter().filter(|l| l.group.is_none()).count(),
                clock.frames(self.beats) / 48000.,
                gb(print),
                gb(MAX_PRINT_BYTES)
            ));
        }
        let clips: usize = self.layers.iter().map(|l| l.clips.len()).sum();
        if clips > MAX_CLIPS {
            return Err(format!(
                "layers: at most {MAX_CLIPS} clips per project, got {clips}"
            ));
        }
        let mut notes = 0;
        let mut points = 0;
        let mut native_points = 0;
        let mut held = 0.;
        let mut held_ticks = 0u64;
        let mut mapped = (0., 0.);
        for (i, l) in self.layers.iter().enumerate() {
            let here = at("layers", i, &l.id);
            if !valid_id(&l.id) {
                return Err(format!("layers[{i}]: {}", id_rule("layer", &l.id)));
            }
            if let Some(first) = self.layers[..i].iter().position(|o| o.id == l.id) {
                return Err(format!(
                    "layers[{i}]: invalid or duplicate layer id: {:?} is already used by layers[{first}]; ids must be unique",
                    l.id
                ));
            }
            notes += l.notes.len();
            points += l.automation.len();
            if notes > MAX_NOTES || points > MAX_AUTOMATION {
                return Err(format!(
                    "{here}: maximum {MAX_NOTES} notes and {MAX_AUTOMATION} automation points per project; \
                     {notes} notes and {points} automation points by this layer"
                ));
            }
            // The voice first: every check after it depends on the voice.
            if !VOICES.contains(&l.voice.as_str()) {
                return Err(format!(
                    "{here}: voice: unknown voice: {:?}; allowed: {}",
                    clip(&l.voice),
                    VOICES.join(", ")
                ));
            }
            if let Some(d) = &l.duck {
                if !valid_id(&d.layer) {
                    return Err(format!(
                        "{here}: duck.layer: {}",
                        id_rule("layer", &d.layer)
                    ));
                }
                let prefix = format!("{here}: duck.");
                within(DUCK_LIMITS, &prefix, "drop_db", d.drop_db)?;
                within(DUCK_LIMITS, &prefix, "attack_ms", d.attack_ms)?;
                within(DUCK_LIMITS, &prefix, "release_ms", d.release_ms)?;
                if let Some(ms) = d.length_ms {
                    within(DUCK_LIMITS, &prefix, "length_ms", ms)?;
                }
                if d.also.len() > MAX_ALSO {
                    return Err(format!(
                        "{here}: duck.also: at most {MAX_ALSO} more layers, got {}",
                        d.also.len()
                    ));
                }
                for (j, id) in d.also.iter().enumerate() {
                    if !valid_id(id) {
                        return Err(format!("{here}: duck.also[{j}]: {}", id_rule("layer", id)));
                    }
                    if d.triggers().take(j + 1).any(|other| other == id) {
                        return Err(format!("{here}: duck.also[{j}]: {id} is named twice"));
                    }
                }
            }
            if l.voice == "audio" {
                if !l.notes.is_empty()
                    || l.performance.is_some()
                    || l.synth.is_some()
                    || l.drum.is_some()
                    || l.clips.len() > MAX_LAYER_CLIPS
                {
                    return Err(format!(
                        "{here}: audio accepts up to {MAX_LAYER_CLIPS} clips, no notes, instrument patch or performance"
                    ));
                }
                let frames = clock.frame(self.beats);
                let mut total = 0;
                for (j, c) in l.clips.iter().enumerate() {
                    c.validate(clock, frames)
                        .map_err(|e| format!("{here}.clips[{j}]: {e}"))?;
                    total += c.bounds(0.).3;
                }
                if total > 48000 * MAX_CLIP_SECONDS {
                    return Err(format!(
                        "{here}: combined clip duration exceeds {MAX_CLIP_SECONDS} seconds"
                    ));
                }
            } else if l.voice == "group" && (!l.notes.is_empty() || l.performance.is_some()) {
                return Err(format!(
                    "{here}: a group has no notes or performance of its own; it plays the layers whose group names it"
                ));
            } else if !l.clips.is_empty() {
                return Err(format!("{here}: clips require voice audio"));
            }
            control::validate(l, self.beats, clock, &mut native_points)
                .map_err(|e| format!("{here}: {e}"))?;
            held_ticks += l.validate(self.beats).map_err(|e| format!("{here}: {e}"))?;
            if clock.variable() {
                for (start, end) in l
                    .notes
                    .iter()
                    .map(|n| (n.beat, n.beat + n.len))
                    .chain(l.continuous.as_ref().map(|_| (0., self.beats)))
                {
                    let (raw, quantized) = clock.gate(start, end);
                    mapped.0 += raw;
                    mapped.1 += quantized;
                }
            }
            held += l.notes.iter().map(|n| n.len).sum::<f64>();
            if l.continuous.is_some() {
                held += self.beats;
                held_ticks += u64::from(tick(self.beats));
            }
        }
        for (i, l) in self.layers.iter().enumerate() {
            if let Some(d) = &l.duck
                && (d.layer == l.id || !self.layers.iter().any(|other| other.id == d.layer))
            {
                return Err(format!("layers[{i}]: duck.layer must name another layer"));
            }
            let group = |id: &str| self.layers.iter().any(|o| o.id == id && o.voice == "group");
            for (j, id) in l.duck.iter().flat_map(|d| &d.also).enumerate() {
                if *id == l.id || !self.layers.iter().any(|other| other.id == *id) {
                    return Err(format!(
                        "layers[{i}]: duck.also[{j}] must name another layer"
                    ));
                }
                if group(id) {
                    return Err(format!(
                        "layers[{i}]: duck.also[{j}] cannot be a group; name one of the layers in {id}"
                    ));
                }
            }
            if let Some(d) = &l.duck
                && group(&d.layer)
            {
                return Err(format!(
                    "layers[{i}]: duck.layer cannot be a group; name one of the layers in {}",
                    d.layer
                ));
            }
            if let Some(id) = &l.group {
                if l.voice == "group" {
                    return Err(format!(
                        "layers[{i}]: group: {} is a group itself, and a group cannot be inside another",
                        l.id
                    ));
                }
                if !group(id) {
                    return Err(format!(
                        "layers[{i}]: group must name a layer with voice group, got {:?}; add_layer it first, or use clear_group before you remove or change it",
                        clip(id)
                    ));
                }
            }
        }
        // 10800 / 60 is exact.
        let limit = self.bpm * (MAX_HELD_SECONDS / 60.);
        // Summing many fractional gates can add a few ulps at the limit.
        let streams = self
            .layers
            .iter()
            .filter(|l| l.continuous.is_some())
            .count();
        let sum_error = (notes + streams + 1) as f64 * f64::EPSILON * limit;
        if clock.variable() {
            let max = MAX_HELD_SECONDS * 48000.;
            if mapped.0.max(mapped.1) > max + (notes + streams + 1) as f64 * f64::EPSILON * max {
                return Err(format!(
                    "tempo_map: combined note duration exceeds {MAX_HELD_SECONDS} seconds before or after MIDI quantization"
                ));
            }
        } else if held > limit + sum_error {
            return Err(format!(
                "combined note duration exceeds {MAX_HELD_SECONDS} seconds ({limit} beats at {} BPM): notes and {streams} continuous streams sum to {held} beats",
                self.bpm
            ));
        }
        if !clock.variable() && held_ticks as f64 / f64::from(PPQ) > limit {
            return Err(format!(
                "combined note duration exceeds {MAX_HELD_SECONDS} seconds after MIDI quantization ({limit} beats at {} BPM): shorten notes or continuous streams",
                self.bpm
            ));
        }
        if let Some(memory) = &self.memory {
            memory.validate(self).map_err(|e| format!("memory.{e}"))?;
        }
        Ok(())
    }
}

impl Layer {
    /// The layer's own controls: `voice` and its `synth`/`drum` patch, and
    /// the mix knobs (`gain`, `pan`, `width`, `bass_mono_hz`, `tone`,
    /// `space`). A `values` entry of `set` can only change one of these
    /// (never a note or an automation point), so checking just this part
    /// after each entry, instead of the whole layer, does not skip
    /// anything a `values` entry could have broken.
    pub(crate) fn validate_controls(&self) -> Result<(), String> {
        if !VOICES.contains(&self.voice.as_str()) {
            return Err(format!(
                "voice: unknown voice: {:?}; allowed: {}",
                clip(&self.voice),
                VOICES.join(", ")
            ));
        }
        if let Some(settings) = self.voice_processing {
            if self.voice != "audio" {
                return Err("voice_processing requires voice audio".into());
            }
            if settings.de_ess_db.is_none() && settings.ceiling_dbtp.is_none() {
                return Err("voice_processing settings require de_ess_db or ceiling_dbtp".into());
            }
            let check = |name, v| within(VOICE_PROCESSING_LIMITS, "voice_processing.", name, v);
            if let Some(v) = settings.de_ess_db {
                check("de_ess_db", v)?;
            }
            if let Some(v) = settings.ceiling_dbtp {
                check("ceiling_dbtp", v)?;
            }
        }
        if let Some(modes) = &self.resonators {
            if Drum::for_voice(&self.voice).is_none() {
                return Err("resonators requires thump, rim or tick".into());
            }
            if !(1..=MAX_RESONATORS).contains(&modes.len()) {
                return Err(format!("resonators requires 1..={MAX_RESONATORS} modes"));
            }
            for (i, m) in modes.iter().enumerate() {
                let check =
                    |name, v| within(RESONATOR_LIMITS, &format!("resonators[{i}]."), name, v);
                check("frequency_hz", m.frequency_hz)?;
                check("amplitude", m.amplitude)?;
                check("decay_ms", m.decay_ms)?;
            }
        }
        if let Some(key) = self.resonator_key {
            if self.resonators.is_none() {
                return Err("resonator_key requires a resonators bank".into());
            }
            range("resonator_key", key, RESONATOR_KEY[0], RESONATOR_KEY[1])?;
        }
        if self.continuous.is_some() && !control::ANALOG.contains(&self.voice.as_str()) {
            return Err("continuous requires poly, round or velvet".into());
        }
        if let Some(synth) = &self.synth {
            synth.validate(&self.voice)?;
        }
        if let Some(drum) = &self.drum {
            if Drum::for_voice(&self.voice).is_none() {
                return Err(format!(
                    "drum: drum settings require thump, rim or tick; this layer's voice is {}, so omit drum",
                    self.voice
                ));
            }
            drum.validate()?;
        }
        let check = |name, value| within(LAYER_LIMITS, "", name, value);
        check("gain", self.gain)?;
        check("pan", self.pan)?;
        check("width", self.width)?;
        if self.bass_mono_hz != 0. {
            range(
                "bass_mono_hz (or 0 to disable)",
                self.bass_mono_hz,
                BASS_MONO_HZ[0],
                BASS_MONO_HZ[1],
            )?;
        }
        check("tone", self.tone)?;
        check("space", self.space)?;
        Ok(())
    }

    /// Return the layer's gate budget in MIDI ticks, using the export endpoints.
    pub(crate) fn validate(&self, beats: f64) -> Result<u64, String> {
        self.validate_controls()?;
        let mut previous = None;
        for (i, point) in self.automation.iter().enumerate() {
            range(&format!("automation[{i}].beat"), point.beat, 0., beats)?;
            range(&format!("automation[{i}].value"), point.value, 0., 1.)?;
            if previous.is_some_and(|t| t >= tick(point.beat)) {
                return Err(format!(
                    "automation[{i}]: automation must be increasing on distinct MIDI ticks; beat {} is not after the previous point",
                    point.beat
                ));
            }
            previous = Some(tick(point.beat));
        }
        validate_notes(&self.notes, beats)
    }
}

/// The positional slot of a note a problem belongs to (`beat`, `len`, `key`
/// or `vel`), so a caller with its own naming for a note (the `notes` op
/// names a row, not a list index) can still point at the right one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    Beat,
    Len,
    Key,
    Vel,
}

/// `note`'s own problem, if any, independent of every other note: the slot
/// it belongs to and the words. Shared by `validate_notes` (labelled
/// `notes[i]`) and the `notes` op (labelled by row), so both read the same
/// way a single `insert` of the same note would.
pub(crate) fn note_problem(note: &Note, beats: f64) -> Option<(Slot, String)> {
    if !(0.0..beats).contains(&note.beat) {
        return Some((
            Slot::Beat,
            format!(
                "beat must be in 0..{beats} (from 0, before the end at beat {beats}), got {}",
                note.beat
            ),
        ));
    }
    if note.key > 127 {
        return Some((
            Slot::Key,
            format!("key must be in 0..=127, got {}", note.key),
        ));
    }
    if !(1..=127).contains(&note.vel) {
        return Some((
            Slot::Vel,
            format!("vel must be in 1..=127, got {}", note.vel),
        ));
    }
    let end = note.beat + note.len;
    let (on, off) = (tick(note.beat), tick(end));
    if !end.is_finite() || end > beats + 1e-9 || off > tick(beats) {
        return Some((
            Slot::Len,
            format!(
                "the note ends at beat {end} (beat + len), after the score's end at beat {beats}; shorten len or lengthen the score"
            ),
        ));
    }
    if note.len + 4. * f64::EPSILON * end < 0.5 / f64::from(PPQ) || off <= on {
        return Some((
            Slot::Len,
            format!(
                "len must be at least one MIDI tick (1/{PPQ} beat) once start and end are rounded to ticks, got {}",
                note.len
            ),
        ));
    }
    None
}

pub(crate) fn validate_notes(notes: &[Note], beats: f64) -> Result<u64, String> {
    // Preserve note indexes for editing; only sort a private list for MIDI pairing.
    let mut spans = Vec::with_capacity(notes.len());
    let mut held_ticks = 0u64;
    for (i, note) in notes.iter().enumerate() {
        if let Some((_, why)) = note_problem(note, beats) {
            return Err(format!("invalid note {i} (notes[{i}]): {why}"));
        }
        let (on, off) = (tick(note.beat), tick(note.beat + note.len));
        held_ticks += u64::from(off - on);
        spans.push((note.key, on, off, i));
    }
    spans.sort_unstable();
    if let Some(w) = spans
        .windows(2)
        .find(|w| w[0].0 == w[1].0 && w[0].2 > w[1].1)
    {
        return Err(format!(
            "overlapping notes on the same MIDI key: notes[{}] and notes[{}] both hold key {} at the same tick",
            w[0].3, w[1].3, w[0].0
        ));
    }
    Ok(held_ticks)
}
