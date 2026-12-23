//! What a hand can turn while a layer plays, and where a score keeps it.
use crate::control::{ANALOG, Curve, Gesture, Lane, Link, Param, Performance, Point};
use crate::model::{self, Drum, Layer, Synth};
use crate::switches::Effect;

/// A setting [`super::LayerVoice::set`] can change while the layer plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// One that a lane can move, too.
    Lane(Param),
    /// One that is the same for a whole score.
    Field(Field),
}
use Setting::{Field as F, Lane as L};

macro_rules! fields {
    ($($key:ident: $id:literal, $effect:expr;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Field {
            $($key,)+
        }

        impl Field {
            pub const ALL: &[Field] = &[$(Field::$key,)+];

            fn id(self) -> &'static str {
                match self {
                    $(Self::$key => $id,)+
                }
            }

            fn effect(self) -> Option<Effect> {
                match self {
                    $(Self::$key => $effect,)+
                }
            }
        }
    };
}

fields! {
    Space: "space", Some(Effect::Space);
    BassMonoHz: "bass_mono_hz", None;
    AttackMs: "attack_ms", None;
    ReleaseMs: "release_ms", None;
    Lfo2Depth: "lfo2_depth", Some(Effect::Lfo2);
    Lfo2Hz: "lfo2_hz", Some(Effect::Lfo2);
    SweepSemitones: "sweep_semitones", None;
    SweepMs: "sweep_ms", None;
    DecayMs: "performance.decay_ms", None;
    Sustain: "performance.sustain", None;
    FilterAttackMs: "performance.filter_attack_ms", Some(Effect::FilterEnv);
    FilterDecayMs: "performance.filter_decay_ms", Some(Effect::FilterEnv);
    FilterSustain: "performance.filter_sustain", Some(Effect::FilterEnv);
    FilterReleaseMs: "performance.filter_release_ms", Some(Effect::FilterEnv);
    FilterOctaves: "performance.filter_octaves", Some(Effect::FilterEnv);
    ModAttackMs: "performance.mod_attack_ms", Some(Effect::FreeEnv);
    ModDecayMs: "performance.mod_decay_ms", Some(Effect::FreeEnv);
    ModSustain: "performance.mod_sustain", Some(Effect::FreeEnv);
    ModReleaseMs: "performance.mod_release_ms", Some(Effect::FreeEnv);
    ModPitchSemitones: "performance.mod_pitch_semitones", Some(Effect::FreeEnv);
    ModCutoffOctaves: "performance.mod_cutoff_octaves", Some(Effect::FreeEnv);
    ModResonance: "performance.mod_resonance", Some(Effect::FreeEnv);
    ModLevelDb: "performance.mod_level_db", Some(Effect::FreeEnv);
    ModFmIndex: "performance.mod_fm_index", Some(Effect::FreeEnv);
    NoiseAttackMs: "performance.noise_attack_ms", Some(Effect::Noise);
    NoiseDecayMs: "performance.noise_decay_ms", Some(Effect::Noise);
    NoiseLevel: "performance.noise_level", Some(Effect::Noise);
    GlideMs: "performance.glide_ms", None;
    Drift: "performance.drift", None;
    Scoop: "performance.scoop", None;
    Stack: "performance.stack", None;
    GearNum: "performance.gear_num", None;
    GearDen: "performance.gear_den", None;
    GearPhase: "performance.gear_phase", None;
    GearMix: "performance.gear_mix", None;
    FmIndex: "performance.fm_index", None;
    ModFilter: "performance.mod_filter", Some(Effect::FreeEnv);
    CutoffTracking: "performance.cutoff_tracking", Some(Effect::Filter);
    VelCutoffOctaves: "performance.vel_cutoff_octaves", Some(Effect::Filter);
    VelFmIndex: "performance.vel_fm_index", None;
    VelModAmount: "performance.vel_mod_amount", Some(Effect::FreeEnv);
    LfoStart: "performance.lfo_start", Some(Effect::Lfo);
    DuckDropDb: "duck.drop_db", Some(Effect::Duck);
    DuckAttackMs: "duck.attack_ms", Some(Effect::Duck);
    DuckReleaseMs: "duck.release_ms", Some(Effect::Duck);
    DuckLengthMs: "duck.length_ms", Some(Effect::Duck);
}

fn synth(layer: &Layer) -> Option<Synth> {
    layer.synth.or_else(|| Synth::for_voice(&layer.voice))
}

fn drum(layer: &Layer) -> Option<Drum> {
    layer.drum.or_else(|| Drum::for_voice(&layer.voice))
}

// Where each is kept: in the layer, in its synth, in its synth when somebody
// asked for it, in its drum, or in its performance.
macro_rules! places {
    (layer: [$($a:pat => $af:ident,)+] synth: [$($b:pat => $bf:ident,)+]
     asked: [$($c:pat => $cf:ident,)+] drum: [$($d:pat => $df:ident,)+]
     played: [$($e:pat => $ef:ident,)+] geared: [$($g:pat => $gf:ident,)+]) => {
        fn field(self, layer: &Layer) -> Option<Option<f64>> {
            Some(match self {
                $($a => Some(layer.$af),)+
                $($b => synth(layer).map(|s| s.$bf),)+
                $($c => synth(layer).and_then(|s| s.$cf),)+
                $($d => drum(layer).map(|d| d.$df),)+
                $($e => ANALOG.contains(&layer.voice.as_str())
                    .then(|| layer.performance.unwrap_or_default().$ef),)+
                $($g => ANALOG.contains(&layer.voice.as_str())
                    .then(|| layer.performance.unwrap_or_default().$gf.into()),)+
                F(Field::DuckDropDb) => layer.duck.as_ref().map(|d| d.drop_db),
                F(Field::DuckAttackMs) => layer.duck.as_ref().map(|d| d.attack_ms),
                F(Field::DuckReleaseMs) => layer.duck.as_ref().map(|d| d.release_ms),
                F(Field::DuckLengthMs) => layer.duck.as_ref().and_then(|d| d.length_ms),
                L(_) => return None,
            })
        }

        /// Puts it into the field a score keeps it in. A setting that has none,
        /// or not on this voice, changes nothing. Allocates nothing.
        pub(super) fn put(self, layer: &mut Layer, value: f64) {
            let (own, struck) = (synth(layer), drum(layer));
            let analog = ANALOG.contains(&layer.voice.as_str());
            if let (F(field), Some(d)) = (self, &mut layer.duck) {
                match field {
                    Field::DuckDropDb => d.drop_db = value,
                    Field::DuckAttackMs => d.attack_ms = value,
                    Field::DuckReleaseMs => d.release_ms = value,
                    Field::DuckLengthMs => d.length_ms = d.length_ms.and(Some(value)),
                    _ => {}
                }
            }
            match self {
                $($a => layer.$af = value,)+
                $($b => layer.synth = own.map(|s| Synth { $bf: value, ..s }),)+
                $($c => layer.synth = own.map(|s| Synth { $cf: Some(value), ..s }),)+
                $($d => layer.drum = struck.map(|d| Drum { $df: value, ..d }),)+
                $($e if analog => {
                    let p = layer.performance.unwrap_or_default();
                    layer.performance = Some(Performance { $ef: value, ..p });
                })+
                $($g if analog => {
                    let p = layer.performance.unwrap_or_default();
                    layer.performance = Some(Performance { $gf: value.round() as u8, ..p });
                })+
                _ => {}
            }
        }
    };
}

impl Setting {
    /// Every one, each at its [`Self::place`].
    pub fn all() -> impl ExactSizeIterator<Item = Setting> {
        (0..Self::COUNT).map(|i| match i.checked_sub(Param::ALL.len()) {
            None => L(Param::ALL[i]),
            Some(i) => F(Field::ALL[i]),
        })
    }

    pub const COUNT: usize = Param::ALL.len() + Field::ALL.len();

    pub fn place(self) -> usize {
        match self {
            L(p) => p as usize,
            F(f) => Param::ALL.len() + f as usize,
        }
    }

    /// Its name in a score and in an edit; one of the performance has
    /// `performance.` before it, one of the duck `duck.`.
    pub fn id(self) -> &'static str {
        match self {
            L(p) => p.id(),
            F(f) => f.id(),
        }
    }

    /// Whether to go to a new value at once instead of easing there: what lies
    /// in between is another rhythm or another ratio, and the voice takes the
    /// step without a click by itself.
    pub fn jumps(self) -> bool {
        matches!(
            self,
            L(Param::DelayMs | Param::DelaySyncBeats | Param::LfoSyncBeats)
                | F(Field::GearNum | Field::GearDen)
        )
    }

    /// The effect it belongs to, which a score can switch off.
    pub(super) fn effect(self) -> Option<Effect> {
        match self {
            L(p) => Effect::of(p),
            F(f) => f.effect(),
        }
    }

    /// What this layer has for it: the number in its field, or that of a lane
    /// which stays put, or else what is heard without one. `None` when the voice
    /// has no such setting or chooses for itself, when the score moves it, and
    /// when another name for the same thing is the one that is heard.
    pub fn read(self, layer: &Layer) -> Option<f64> {
        if self.is_moved(layer) || !self.fits(layer) || self.gives_way(layer) {
            return None;
        }
        let L(param) = self else {
            return self.field(layer)?;
        };
        if let Some(field) = self.field(layer) {
            // The width is there without having been asked for: ease from it.
            if param == Param::PulseWidth {
                return synth(layer).map(|s| s.own_width());
            }
            return field;
        }
        // A lane or a gesture with one point says the same all along.
        let written = crate::control::follow(layer, param).map(|mut value| value(0.));
        written.or(param.fixed())
    }

    /// Writes it into a score's layer, as an edit does: into its field, or as a
    /// lane with one point if it has none. For what plays in no
    /// [`super::LayerVoice`] and is rendered again. As with
    /// [`super::LayerVoice::set`] the value is kept within the limits, and what
    /// the voice does not have or the score moves is left alone. A `bass_mono_hz`
    /// between off and 40 becomes the nearer of the two. The FM
    /// amount has two names, and in a score its lane wins: write only the one
    /// that was turned last. A new lane allocates, so this is not for the audio
    /// callback.
    pub fn write(self, layer: &mut Layer, value: f64) {
        if value.is_nan() || !self.fits(layer) || self.is_moved(layer) {
            return;
        }
        let (min, max) = self.limits();
        let mut value = value.clamp(min, max);
        // A hand passes between off and the least there is, a score cannot stay.
        let least = model::BASS_MONO_HZ[0];
        if self == F(Field::BassMonoHz) && value < least {
            value = if value < least / 2. { 0. } else { least };
        }
        let L(param) = self else {
            return self.put(layer, value);
        };
        if self.field(layer).is_some() {
            return self.put(layer, value);
        }
        // A score has one writer for it: this lane takes it over from another, and
        // from a gesture that stays put.
        layer.lanes.retain(|l| l.param != param);
        layer.gestures.retain_mut(|g| {
            let links = g.links.len();
            g.links.retain(|l| l.param != param);
            g.links.len() == links || !g.links.is_empty()
        });
        layer.lanes.push(Lane {
            param,
            points: vec![Point {
                beat: 0.,
                value,
                curve: Curve::default(),
                c1: None,
                c2: None,
            }],
        });
    }

    /// Whether another name for the same thing is what is heard: a cycle in beats
    /// wins over the time or rate beside it, and a line of `fm_index` over the
    /// field. With no line the field is the one that has the number.
    pub(super) fn gives_way(self, layer: &Layer) -> bool {
        let beats = |param| {
            let mut lanes = layer.lanes.iter().filter(|l| l.param == param);
            let all = |l: &Lane| l.points.iter().all(|p| p.value > 0.);
            // Through its link: one that starts at zero need not be there.
            let holds = |g: &Gesture| {
                let links = g.links.iter().filter(|l| l.param == param);
                let at = |l: &Link, v: f64| l.from + (l.to - l.from) * v;
                let mut on = links.map(|l| g.points.iter().all(|p| at(l, p.value) > 0.));
                on.any(|on| on)
            };
            lanes.any(all) || layer.gestures.iter().any(holds)
        };
        let line = || {
            let links = layer.gestures.iter().flat_map(|g| &g.links);
            let lanes = layer.lanes.iter().map(|l| l.param);
            lanes
                .chain(links.map(|l| l.param))
                .any(|p| p == Param::FmIndex)
        };
        match self {
            L(Param::LfoHz) => beats(Param::LfoSyncBeats),
            L(Param::DelayMs) => beats(Param::DelaySyncBeats),
            L(Param::FmIndex) => !line(),
            F(Field::FmIndex) => line(),
            _ => false,
        }
    }

    /// Whether the voice can have it at all.
    pub(super) fn fits(self, layer: &Layer) -> bool {
        match self {
            // The lane is for the synths alone, the setting for every voice.
            L(Param::Tone) => true,
            L(p) => p.spec().voices.contains(&layer.voice.as_str()),
            F(Field::Space | Field::BassMonoHz) => true,
            F(Field::Stack) => ["poly", "velvet"].contains(&layer.voice.as_str()),
            // Only joined notes glide.
            F(Field::GlideMs) => layer.performance.is_some_and(|p| p.legato),
            F(Field::LfoStart) => layer.performance.is_some_and(|p| p.lfo_restart),
            // What an edit has to put in first is not there: a duck, its length.
            F(_) => self.field(layer).flatten().is_some(),
        }
    }

    /// Whether the score writes it. A setting without a field of its own is kept
    /// as a lane with one point: that is not moved.
    pub(super) fn is_moved(self, layer: &Layer) -> bool {
        let L(param) = self else { return false };
        let moves = |points: usize| points > 1 || param.fixed().is_none();
        let lanes = &layer.lanes;
        let links = |g: &Gesture| g.links.iter().any(|l| l.param == param);
        lanes
            .iter()
            .any(|l| l.param == param && moves(l.points.len()))
            || layer
                .gestures
                .iter()
                .any(|g| links(g) && moves(g.points.len()))
    }

    pub(super) fn limits(self) -> (f64, f64) {
        match self {
            L(p) => (p.spec().min, p.spec().max),
            // Zero is off, and a hand passes through all that is in between.
            F(Field::BassMonoHz) => (0., model::BASS_MONO_HZ[1]),
            F(f) => {
                let id = f.id();
                let voice = [model::LAYER_LIMITS, model::SYNTH_LIMITS, model::DRUM_LIMITS];
                let (tables, id): (&[_], _) = match id.strip_prefix("duck.") {
                    Some(id) => (&[model::DUCK_LIMITS], id),
                    None => (&voice, id),
                };
                let known = tables
                    .iter()
                    .copied()
                    .flatten()
                    .find(|(name, ..)| *name == id);
                known.map_or_else(
                    || Performance::limit(&id["performance.".len()..]),
                    |&(_, min, max)| (min, max),
                )
            }
        }
    }

    places! {
        layer: [
            L(Param::Tone) => tone,
            L(Param::Gain) => gain,
            L(Param::Pan) => pan,
            L(Param::Width) => width,
            F(Field::Space) => space,
            F(Field::BassMonoHz) => bass_mono_hz,
        ]
        synth: [
            L(Param::Drive) => drive,
            L(Param::DetuneCents) => detune_cents,
            L(Param::LfoDepth) => lfo_depth,
            L(Param::LfoHz) => lfo_hz,
            F(Field::AttackMs) => attack_ms,
            F(Field::ReleaseMs) => release_ms,
            F(Field::Lfo2Depth) => lfo2_depth,
            F(Field::Lfo2Hz) => lfo2_hz,
        ]
        asked: [
            L(Param::Thickness) => thickness,
            L(Param::Pwm) => pwm,
            L(Param::CutoffHz) => cutoff_hz,
            L(Param::Resonance) => resonance,
            L(Param::PulseWidth) => pulse_width,
        ]
        drum: [
            L(Param::Strike) => strike,
            L(Param::Damping) => damping,
            L(Param::Noise) => noise,
            L(Param::Body) => body,
            L(Param::DecayMs) => decay_ms,
            L(Param::TuneSemitones) => tune_semitones,
            F(Field::SweepSemitones) => sweep_semitones,
            F(Field::SweepMs) => sweep_ms,
        ]
        played: [
            F(Field::DecayMs) => decay_ms,
            F(Field::Sustain) => sustain,
            F(Field::FilterAttackMs) => filter_attack_ms,
            F(Field::FilterDecayMs) => filter_decay_ms,
            F(Field::FilterSustain) => filter_sustain,
            F(Field::FilterReleaseMs) => filter_release_ms,
            F(Field::FilterOctaves) => filter_octaves,
            F(Field::ModAttackMs) => mod_attack_ms,
            F(Field::ModDecayMs) => mod_decay_ms,
            F(Field::ModSustain) => mod_sustain,
            F(Field::ModReleaseMs) => mod_release_ms,
            F(Field::ModPitchSemitones) => mod_pitch_semitones,
            F(Field::ModCutoffOctaves) => mod_cutoff_octaves,
            F(Field::ModResonance) => mod_resonance,
            F(Field::ModLevelDb) => mod_level_db,
            F(Field::ModFmIndex) => mod_fm_index,
            F(Field::NoiseAttackMs) => noise_attack_ms,
            F(Field::NoiseDecayMs) => noise_decay_ms,
            F(Field::NoiseLevel) => noise_level,
            F(Field::GlideMs) => glide_ms,
            F(Field::Drift) => drift,
            F(Field::Scoop) => scoop,
            F(Field::Stack) => stack,
            F(Field::GearPhase) => gear_phase,
            F(Field::GearMix) => gear_mix,
            F(Field::FmIndex) => fm_index,
            F(Field::ModFilter) => mod_filter,
            F(Field::CutoffTracking) => cutoff_tracking,
            F(Field::VelCutoffOctaves) => vel_cutoff_octaves,
            F(Field::VelFmIndex) => vel_fm_index,
            F(Field::VelModAmount) => vel_mod_amount,
            F(Field::LfoStart) => lfo_start,
        ]
        geared: [
            F(Field::GearNum) => gear_num,
            F(Field::GearDen) => gear_den,
        ]
    }
}
