//! Effects that are switched off but keep their settings. A layer with one off
//! sounds as if those settings were not in the score: they are taken out of the
//! copy that is rendered, so an effect that is off costs nothing either.
use crate::control::Param;
use crate::model::{FilterMode, Layer, Project, Synth};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;

// Wire names, order in the score, and the lanes and gesture links of each.
macro_rules! effects {
    ($($key:ident: $id:literal, [$($param:ident),*];)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
        pub enum Effect {
            $(#[serde(rename = $id)] $key,)+
        }

        impl Effect {
            pub const ALL: &[Self] = &[$(Self::$key),+];

            pub fn id(self) -> &'static str {
                match self {
                    $(Self::$key => $id,)+
                }
            }

            /// The one a lane of this param belongs to.
            pub(crate) fn of(param: Param) -> Option<Self> {
                match param {
                    $($(Param::$param => Some(Self::$key),)*)+
                    _ => None,
                }
            }

            fn params(self) -> &'static [Param] {
                match self {
                    $(Self::$key => &[$(Param::$param),*],)+
                }
            }
        }
    };
}

effects! {
    Space: "space", [];
    Delay: "delay", [DelaySend, DelayMs, DelaySyncBeats, DelayFeedback, DelayHz, PingPong, DelayLevel];
    Room: "room", [RoomSend, RoomDecay, RoomDamping, RoomLevel];
    Chorus: "chorus", [ChorusSend];
    Cuts: "cuts", [HighPassHz, LowPassHz, PassResonance];
    Eq: "eq", [EqDb, EqHz, EqQ];
    Vowel: "vowel", [VowelMix, VowelSound];
    Comp: "comp", [CompMix, ThresholdDb, Ratio, CompAttackMs, CompReleaseMs, MakeupDb];
    Color: "color", [Color];
    Crush: "crush", [Crush];
    Fold: "fold", [Fold];
    HardClip: "hard_clip", [HardClip];
    Duck: "duck", [];
    Filter: "filter", [CutoffHz, Resonance];
    FilterEnv: "filter_env", [];
    FreeEnv: "free_env", [];
    Lfo: "lfo", [LfoDepth, LfoHz, LfoSyncBeats];
    Lfo2: "lfo2", [];
    Drive: "drive", [Drive];
    Noise: "noise", [];
}

pub(crate) fn names() -> Vec<&'static str> {
    Effect::ALL.iter().map(|e| e.id()).collect()
}

/// The `off` list of a layer: each name once, kept in the order of `ALL`.
pub(crate) fn list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Effect>, D::Error> {
    let mut off = Vec::<Effect>::deserialize(d)?;
    off.sort_unstable();
    if let Some(twice) = off.windows(2).find(|pair| pair[0] == pair[1]) {
        let twice = twice[0].id();
        return Err(serde::de::Error::custom(format!("{twice} is listed twice")));
    }
    Ok(off)
}

impl Effect {
    /// Takes every setting of this effect out of the layer: its lanes and
    /// gesture links, and its fields, which go back to doing nothing.
    pub(crate) fn take_out(self, layer: &mut Layer) {
        let mine = |param| self.params().contains(&param);
        layer.lanes.retain(|lane| !mine(lane.param));
        layer.gestures.retain_mut(|gesture| {
            let had = gesture.links.len();
            gesture.links.retain(|link| !mine(link.param));
            // Only a gesture that this left without a link goes.
            had == 0 || !gesture.links.is_empty()
        });
        match self {
            Self::Space => layer.space = 0.,
            Self::Duck => layer.duck = None,
            _ => (),
        }
        if let Some(synth) = &mut layer.synth {
            match self {
                Self::Filter => {
                    synth.cutoff_hz = None;
                    synth.resonance = None;
                    synth.filter_mode = FilterMode::default();
                }
                Self::Lfo => synth.lfo_depth = 0.,
                Self::Lfo2 => synth.lfo2_depth = 0.,
                Self::Drive => synth.drive = 0.,
                _ => (),
            }
        }
        if let Some(p) = &mut layer.performance {
            match self {
                Self::Filter => {
                    p.cutoff_tracking = 0.;
                    p.vel_cutoff_octaves = 0.;
                }
                Self::FilterEnv => p.filter_octaves = 0.,
                Self::FreeEnv => {
                    p.mod_cutoff_octaves = 0.;
                    p.mod_level_db = 0.;
                    p.mod_pitch_semitones = 0.;
                    p.mod_fm_index = 0.;
                    p.mod_resonance = 0.;
                    p.mod_filter = 0.;
                }
                Self::Noise => p.noise_level = 0.,
                _ => (),
            }
            if *p == Default::default() {
                layer.performance = None;
            }
        }
    }

    /// What the layer sets of this effect, to see whether an edit wrote to it:
    /// all that `take_out` takes, and the speeds and times that it leaves.
    fn settings(self, layer: &Layer) -> Value {
        let mine = |param| self.params().contains(&param);
        let lanes: Vec<_> = layer.lanes.iter().filter(|l| mine(l.param)).collect();
        let links: Vec<_> = layer
            .gestures
            .iter()
            .flat_map(|g| g.links.iter().map(move |link| (g, link)))
            .filter(|(_, link)| mine(link.param))
            .map(|(g, link)| json!([g.points, link]))
            .collect();
        let s = layer.synth;
        let p = layer.performance.unwrap_or_default();
        let fields = match self {
            Self::Space => json!(layer.space),
            Self::Duck => json!(layer.duck),
            Self::Filter => json!([
                s.map(|s| (s.cutoff_hz, s.resonance, s.filter_mode)),
                p.cutoff_tracking,
                p.vel_cutoff_octaves
            ]),
            Self::FilterEnv => json!([
                p.filter_octaves,
                p.filter_attack_ms,
                p.filter_decay_ms,
                p.filter_sustain,
                p.filter_release_ms
            ]),
            Self::FreeEnv => json!([
                p.mod_cutoff_octaves,
                p.mod_level_db,
                p.mod_pitch_semitones,
                p.mod_fm_index,
                p.mod_resonance,
                p.mod_filter,
                p.mod_attack_ms,
                p.mod_decay_ms,
                p.mod_sustain,
                p.mod_release_ms
            ]),
            Self::Lfo => json!(s.map(|s| (s.lfo_depth, s.lfo_hz, s.lfo_wave, s.lfo_target))),
            Self::Lfo2 => {
                json!(s.map(|s| (s.lfo2_depth, s.lfo2_hz, s.lfo2_wave, s.lfo2_target)))
            }
            Self::Drive => json!(s.map(|s| s.drive)),
            Self::Noise => json!([p.noise_level, p.noise_attack_ms, p.noise_decay_ms]),
            _ => Value::Null,
        };
        json!([lanes, links, fields])
    }
}

/// The layer as it sounds.
pub(crate) fn sounding(layer: &mut Layer) {
    // A score that was not read by `store` can lack the patch, and the voice's
    // own has an LFO and drive.
    if layer.synth.is_none() && !layer.off.is_empty() {
        layer.synth = Synth::for_voice(&layer.voice);
    }
    for effect in std::mem::take(&mut layer.off) {
        effect.take_out(layer);
    }
}

impl Project {
    /// The score as it sounds, without the effects that are off.
    pub(crate) fn sounding(&self) -> Cow<'_, Self> {
        if self.layers.iter().all(|l| l.off.is_empty()) {
            return Cow::Borrowed(self);
        }
        let mut score = self.clone();
        score.layers.iter_mut().for_each(sounding);
        Cow::Owned(score)
    }
}

/// The `effects` op.
pub(crate) fn switch(
    layer: &mut Layer,
    off: &[Effect],
    on: &[Effect],
    remove: &[Effect],
) -> Result<(), String> {
    let mut named: Vec<Effect> = [off, on, remove].concat();
    if named.is_empty() {
        return Err("name at least one effect in off, on or remove".into());
    }
    named.sort_unstable();
    if let Some(twice) = named.windows(2).find(|pair| pair[0] == pair[1]) {
        return Err(format!("{} is named twice", twice[0].id()));
    }
    for &effect in remove {
        effect.take_out(layer);
    }
    layer.off.retain(|e| !on.contains(e) && !remove.contains(e));
    layer.off.extend(off);
    layer.off.sort_unstable();
    layer.off.dedup();
    Ok(())
}

/// Effects that are off and whose settings an edit changed: it is not heard.
pub(crate) fn unheard(before: Option<&Layer>, after: &Layer) -> Vec<Effect> {
    let written = |e: &&Effect| before.is_none_or(|b| e.settings(b) != e.settings(after));
    after.off.iter().filter(written).copied().collect()
}

/// Whether the layer is silent because its dry sound is down and nothing it
/// is sent to is left.
pub(crate) fn silenced(layer: &Layer) -> bool {
    let mut layer = layer.clone();
    sounding(&mut layer);
    let moves = |p| {
        let linked = |g: &crate::control::Gesture| g.links.iter().any(|link| link.param == p);
        layer.gestures.iter().any(linked)
    };
    let lane = |p| layer.lanes.iter().find(|l| l.param == p);
    let zero = |p| lane(p).is_none_or(|l| l.points.iter().all(|point| point.value == 0.));
    layer.space == 0.
        && lane(Param::Dry).is_some()
        && zero(Param::Dry)
        && [Param::DelaySend, Param::RoomSend, Param::ChorusSend]
            .into_iter()
            .all(|p| zero(p) && !moves(p))
}
