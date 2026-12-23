//! **Experimental.** Driving one prepared layer block by block.
//!
//! Unstable: no compatibility promise. This module may change shape or be
//! removed in any release, including a patch release. Nothing in the CLI, the
//! command contract or the score format depends on it, and it adds no
//! dependency. It exists so a player outside this crate can produce a layer's
//! samples a few hundred frames at a time, on its own clock, instead of asking
//! for a whole file.
//!
//! It is a façade over code this crate already runs: it calls the same
//! preparation and the same per-frame tick, in the same order, as
//! [`super::layer_audio`] does for a performed layer. No arithmetic is
//! duplicated or rewritten here, and no internal type is published.
//!
//! What it deliberately does not do: open a device, keep time, loop, mix
//! layers, apply the common trim or write a file. Those stay with the caller or
//! with the offline renderer. Only [`layer`] ducks; [`LayerVoice`] refuses a
//! layer that is ducked by another.
//!
//! # Example
//!
//! ```no_run
//! # use phyzome::audio::live::LayerVoice;
//! # fn f(project: &phyzome::model::Project) -> Result<(), String> {
//! let mut voice = LayerVoice::prepare(project, "lead")?;
//! let mut block = [[0f32; 2]; 128];
//! while voice.remaining() > 0 {
//!     let n = voice.process(&mut block);
//!     // hand `&block[..n]` to a device, a file, or a test
//! }
//! # Ok(())
//! # }
//! ```

use super::effects::{Finish, open_gently};
use super::voices::{Bed, Scheduler, Strikes, chorus_tick};
use super::{Stems, Stereo, grid, layer_seed};
use crate::control::{Cursor, Param};
use crate::model::{Layer, Project};
use crate::switches::Effect;
use std::path::Path;

/// One layer's whole audio, computed in one piece by the offline renderer's own
/// code: after its effects and its ducking, before the common trim and before
/// rounding to PCM words. For layers [`LayerVoice`] cannot produce in blocks.
/// A layer with voice `group` includes the layers inside it. A layer in a group
/// is given as its group hears it: leave it out when you add up the mix.
///
/// Takes a moment and allocates: never call it where audio is produced.
pub fn layer(project: &Project, layer_id: &str) -> Result<Vec<[f32; 2]>, String> {
    project.validate()?;
    let (beat, frames) = grid(project);
    let scheduled = project.scheduled();
    let find = |id: &str| {
        let found = scheduled.layers.iter().find(|l| l.id == id);
        found.ok_or_else(|| format!("no layer with id {id}"))
    };
    let loaded = |layer: &Layer| {
        if layer.clips.iter().any(|c| c.bounds(0.).2 > c.samples.len()) {
            return Err(format!(
                "the recordings of layer {} are not loaded",
                layer.id
            ));
        }
        Ok(())
    };
    // The layer, those inside it if it is a group, and what ducks any of them.
    let layer = find(layer_id)?;
    let inside = |l: &&Layer| l.id == layer.id || l.group.as_ref() == Some(&layer.id);
    for part in scheduled.layers.iter().filter(inside) {
        loaded(part)?;
        if let Some(d) = &part.duck {
            for id in d.triggers() {
                loaded(find(id)?)?;
            }
        }
    }
    super::ducked(&scheduled, &mut Stems::off(), layer, frames, beat, 1)
        .map(|(audio, _)| audio)
        .map_err(|e| e.to_string())
}

/// What a new part of this voice starts with, as `add_layer` makes it: what a
/// control goes back to. `None` for a voice there is not.
pub fn starting_layer(voice: &str) -> Option<Layer> {
    let spec = serde_json::json!({"id": "new", "voice": voice});
    let spec: crate::new::LayerSpec = serde_json::from_value(spec).ok()?;
    spec.layer().ok()
}

/// Reads the recordings that a project's clips name, from the folder that
/// belongs to its score file, and checks them as every command does. A project
/// that was parsed from the file's text has none until then, and [`layer`]
/// refuses a part that needs them. Clones of the project share them.
pub fn load_recordings(project: &mut Project, score: &Path) -> Result<(), String> {
    project.validate()?;
    crate::media::resolve(score, project)
}

/// A setting [`LayerVoice::set`] can change while the layer plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Tone,
    DetuneCents,
    Drive,
    LfoDepth,
    LfoHz,
    AttackMs,
    ReleaseMs,
    Space,
    /// Takes the place of the cutoff the voice chooses for itself.
    CutoffHz,
    Resonance,
    /// A score keeps it as a `pitch_semitones` lane with one point.
    PitchSemitones,
}

impl Setting {
    pub const ALL: [Setting; 11] = [
        Setting::Tone,
        Setting::DetuneCents,
        Setting::Drive,
        Setting::LfoDepth,
        Setting::LfoHz,
        Setting::AttackMs,
        Setting::ReleaseMs,
        Setting::Space,
        Setting::CutoffHz,
        Setting::Resonance,
        Setting::PitchSemitones,
    ];

    /// The effect it belongs to, which a score can switch off.
    fn effect(self) -> Option<Effect> {
        match self {
            Setting::Drive => Some(Effect::Drive),
            Setting::LfoDepth | Setting::LfoHz => Some(Effect::Lfo),
            Setting::Space => Some(Effect::Space),
            Setting::CutoffHz | Setting::Resonance => Some(Effect::Filter),
            _ => None,
        }
    }

    /// Its name in a score and in an edit.
    pub fn id(self) -> &'static str {
        match self {
            Setting::Tone => "tone",
            Setting::DetuneCents => "detune_cents",
            Setting::Drive => "drive",
            Setting::LfoDepth => "lfo_depth",
            Setting::LfoHz => "lfo_hz",
            Setting::AttackMs => "attack_ms",
            Setting::ReleaseMs => "release_ms",
            Setting::Space => "space",
            Setting::CutoffHz => "cutoff_hz",
            Setting::Resonance => "resonance",
            Setting::PitchSemitones => "pitch_semitones",
        }
    }

    /// The control a lane would write; the others are fixed for a whole score.
    fn param(self) -> Option<Param> {
        match self {
            Setting::Tone => Some(Param::Tone),
            Setting::DetuneCents => Some(Param::DetuneCents),
            Setting::Drive => Some(Param::Drive),
            Setting::LfoDepth => Some(Param::LfoDepth),
            Setting::LfoHz => Some(Param::LfoHz),
            Setting::CutoffHz => Some(Param::CutoffHz),
            Setting::Resonance => Some(Param::Resonance),
            Setting::PitchSemitones => Some(Param::PitchSemitones),
            Setting::AttackMs | Setting::ReleaseMs | Setting::Space => None,
        }
    }
}

/// Where the filter of the newest sounding note stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    /// Its cutoff, with everything that moves it, within the filter's limits.
    pub hz: f32,
    /// How far the LFOs ask to move it, in octaves, before the filter's limits:
    /// near a limit `hz` moves less than this.
    pub lfo_octaves: f32,
}

#[derive(Clone)]
enum Notes {
    Held(Box<Scheduler>),
    Struck(Strikes),
}

/// One layer of a score, prepared once and then produced in blocks.
///
/// **Experimental**: see the module documentation.
///
/// The samples [`Self::process`] writes are the layer's own, after this layer's
/// effects, before any mixing, before the common trim and before rounding to
/// PCM words. For a project where no stem and no mix word exceeds 0.94 of full
/// scale, the renderer's stem file holds exactly `round(x * 8_388_608.)` of each
/// sample `x` this produces; above that threshold the renderer rescales every
/// layer by a factor it can only know from the whole mix, which a block driver
/// cannot see.
///
/// Preparation allocates. [`Self::process`] does not: it writes into the
/// caller's buffer and touches only state allocated in [`Self::prepare`].
///
/// # One difference worth knowing
///
/// This always goes frame by frame. The offline renderer does so only for a
/// synth layer that needs it, and otherwise renders each note into the layer's
/// buffer in one piece. The two agree sample for sample on everything tested
/// here: every voice, and on the synths every kind of setting. That is a
/// measurement on those fixtures, not a proof for every score. Treat a
/// difference as a bug in this module, and compare against the renderer when in
/// doubt.
///
/// A copy goes on from where the original is, on its own: a player that keeps
/// some along the way can start in the middle without running up to it.
pub struct LayerVoice {
    layer: Layer,
    frames: usize,
    /// This layer's automation curve for the whole length, read per frame.
    curve: std::sync::Arc<[f32]>,
    /// The scheduler's own control cursor.
    cursor: Cursor,
    notes: Notes,
    bed: Option<Bed>,
    /// Only `poly` has one, heard as far as `space` is up.
    chorus: Option<Box<[Stereo; 1024]>>,
    /// Below 1 while the chorus opens under a sounding note.
    chorus_open: f32,
    /// The effects stage's control cursor, which the renderer keeps separate.
    finish_cursor: Cursor,
    finish: Finish,
    /// The next absolute frame, counted from the layer's start. Never reset.
    at: usize,
    /// Effects the score has switched off; `layer` no longer has them.
    off: Vec<Effect>,
}

impl Clone for LayerVoice {
    /// With the original's room for every note: a copy has none to spare, and
    /// [`LayerVoice::process`] must not allocate.
    fn clone(&self) -> Self {
        let mut notes = self.notes.clone();
        match &mut notes {
            Notes::Held(s) => s.reserve(self.layer.notes.len()),
            Notes::Struck(s) => s.reserve(self.layer.notes.len()),
        }
        Self {
            layer: self.layer.clone(),
            frames: self.frames,
            curve: self.curve.clone(),
            cursor: self.cursor.clone(),
            notes,
            bed: self.bed.clone(),
            chorus: self.chorus.clone(),
            chorus_open: self.chorus_open,
            finish_cursor: self.finish_cursor.clone(),
            finish: self.finish.clone(),
            off: self.off.clone(),
            at: self.at,
        }
    }
}

impl LayerVoice {
    /// Prepares the layer with this id.
    ///
    /// Does all the allocation and all the score reading, so [`Self::process`]
    /// does neither. Call it off whatever thread produces audio.
    ///
    /// Refuses, with a reason, anything this cannot yet produce one frame at a
    /// time in the same way the offline renderer does:
    ///
    /// - an unknown layer id;
    /// - a layer of recordings;
    /// - a group, and a layer that plays through one;
    /// - a layer that makes no sound at all (muted, empty, or at zero gain);
    /// - ducking by another layer, or voice processing.
    ///
    /// A refusal is a plain sentence, suitable to show a person.
    pub fn prepare(project: &Project, layer_id: &str) -> Result<Self, String> {
        project.validate()?;
        let (beat, frames) = grid(project);
        // The renderer maps a variable tempo before it renders; do the same, and
        // read the layer out of the mapped score, not the original.
        let scheduled = project.scheduled();
        let layer = scheduled
            .layers
            .iter()
            .find(|l| l.id == layer_id)
            .ok_or_else(|| format!("no layer with id {layer_id}"))?;

        if layer.voice == "audio" {
            return Err(format!("layer {layer_id} plays recordings"));
        }
        if layer.voice == "group" {
            return Err(format!("layer {layer_id} is a group of other layers"));
        }
        if let Some(group) = &layer.group {
            return Err(format!("layer {layer_id} plays through the group {group}"));
        }
        if super::silent(layer, beat) {
            return Err(format!("layer {layer_id} makes no sound"));
        }
        if layer.duck.is_some() {
            return Err(format!("layer {layer_id} is ducked by another layer"));
        }
        // Voice processing — the de-esser and the limiter — reads a whole
        // buffer and so cannot be produced a block at a time. A score carrying
        // it on a layer with this voice is already rejected by
        // `Project::validate` above ("voice_processing requires voice audio"),
        // so this check cannot fire today. It is here so that relaxing that
        // rule produces a refusal rather than wrong audio.
        if layer.voice_processing.is_some() {
            return Err(format!("layer {layer_id} has voice processing"));
        }

        let written = project.layers.iter().find(|l| l.id == layer_id);
        let off = written.map_or_else(Vec::new, |l| l.off.clone());
        let seed = layer_seed(layer, scheduled.seed);
        let curve = super::automation(layer, frames, beat).into();
        let cursor = Cursor::new(layer, beat);
        let notes = if matches!(layer.voice.as_str(), "round" | "poly" | "velvet") {
            Notes::Held(Box::new(Scheduler::new(layer, beat, seed)))
        } else {
            Notes::Struck(Strikes::new(layer, beat, seed))
        };
        let finish_cursor = Cursor::new(layer, beat);
        // The effects stage is given the layer's true total length, never a
        // block length: its ending depends on it.
        let mut finish = Finish::new(layer, beat, &finish_cursor, frames);
        finish.spare_space(beat);
        Ok(LayerVoice {
            layer: layer.clone(),
            frames,
            curve,
            cursor,
            notes,
            bed: Bed::new(layer, frames),
            chorus: (layer.voice == "poly").then(|| Box::new([[0.; 2]; 1024])),
            chorus_open: 1.,
            finish_cursor,
            finish,
            at: 0,
            off,
        })
    }

    /// The layer's whole length in frames at 48 kHz, the instrument tail
    /// included. The same length the renderer writes.
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// Frames not yet produced.
    pub fn remaining(&self) -> usize {
        self.frames - self.at
    }

    /// Changes a setting from the next frame on, notes already sounding
    /// included. A control the score itself moves is left alone, and so is one
    /// of an effect that the score has switched off, and one the voice does not
    /// have: the drums and the classic voices have only the tone and the space.
    /// The caller eases: a large step in one call can be heard as a click.
    ///
    /// What is heard after a change is not, sample for sample, the edited score:
    /// the oscillators, the filter and the LFO carry on from where they are.
    ///
    /// Values outside the score's own range are brought into it; one that is not
    /// a number, or is infinite, is ignored. Allocates nothing and cannot block.
    pub fn set(&mut self, setting: Setting, value: f32) {
        let off = |effect| self.off.contains(&effect);
        if !value.is_finite() || setting.effect().is_some_and(off) {
            return;
        }
        let Notes::Held(scheduler) = &mut self.notes else {
            // The other voices have only these two, which no lane can move.
            match setting {
                Setting::Tone => self.layer.tone = f64::from(value.clamp(0., 1.)),
                Setting::Space => self.raise_space(value),
                _ => {}
            }
            return;
        };
        if let Some(param) = setting.param() {
            // The pitch has no field: a lane that stays put is its setting.
            let fixed = |points: usize| param == Param::PitchSemitones && points == 1;
            let written = |p: Param, points: usize| p == param && !fixed(points);
            let gestures = &self.layer.gestures;
            if self
                .layer
                .lanes
                .iter()
                .any(|l| written(l.param, l.points.len()))
                || gestures
                    .iter()
                    .any(|g| g.links.iter().any(|l| written(l.param, g.points.len())))
            {
                return;
            }
            if param == Param::LfoDepth && value > 0. {
                scheduler.wake_lfo();
            }
            let spec = param.spec();
            self.cursor
                .hold(param, value.clamp(spec.min as f32, spec.max as f32));
            return;
        }
        let (attack, release) = scheduler.shaped();
        match setting {
            Setting::AttackMs => scheduler.shape(value.clamp(1., 2500.), release),
            Setting::ReleaseMs => scheduler.shape(attack, value.clamp(10., 3000.)),
            _ => self.raise_space(value),
        }
    }

    fn raise_space(&mut self, value: f32) {
        let closed = self.layer.space == 0.;
        self.layer.space = f64::from(value.clamp(0., 1.));
        if self.layer.space > 0. {
            if closed && self.at > 0 {
                self.chorus_open = 0.;
            }
            self.finish.open_space(self.at > 0);
        }
    }

    /// Where the filter stood in the last frame produced; `None` while no note
    /// sounds, and for a voice without one. Allocates nothing and changes nothing.
    pub fn filter(&self) -> Option<Filter> {
        let Notes::Held(scheduler) = &self.notes else {
            return None;
        };
        let (hz, lfo_octaves) = scheduler.filter()?;
        Some(Filter { hz, lfo_octaves })
    }

    /// Fills `out` with the next frames and returns how many were written.
    ///
    /// Writes fewer than `out.len()` only at the end of the layer, and zero
    /// once the layer is finished; it never wraps or repeats. Each frame is
    /// stereo, at 48 kHz, in the order the renderer writes it.
    ///
    /// Partitioning does not change a sample: the same layer produced in blocks
    /// of 1, 64, 128, 256 or any irregular mixture is bit for bit the buffer the
    /// offline renderer produces in one piece.
    ///
    /// Allocates nothing, locks nothing, reads no file and cannot block.
    pub fn process(&mut self, out: &mut [[f32; 2]]) -> usize {
        let n = out.len().min(self.remaining());
        for (j, frame) in out[..n].iter_mut().enumerate() {
            let now = self.at + j;
            // The renderer starts from a zeroed layer buffer and adds into it.
            *frame = [0.; 2];
            self.cursor.advance();
            let cc = self.curve[now];
            match &mut self.notes {
                Notes::Held(s) => s.tick(frame, now, cc, &self.layer, &self.cursor, 0.),
                Notes::Struck(s) => s.tick(frame, now, cc, &self.layer, &self.cursor),
            }
            if let Some(bed) = &mut self.bed {
                bed.tick(frame, now, &self.cursor);
            }
            if let Some(line) = &mut self.chorus {
                if self.layer.space > 0. {
                    let mut amount = self.layer.space as f32;
                    if self.chorus_open < 1. {
                        amount *= open_gently(&mut self.chorus_open);
                    }
                    chorus_tick(line, frame, now, amount);
                } else {
                    // It listens on, so that it can be raised under a note.
                    line[now % 1024] = *frame;
                }
            }
            self.finish_cursor.advance();
            self.finish
                .tick(frame, now, &self.layer, &self.finish_cursor);
        }
        self.at += n;
        n
    }
}

#[cfg(test)]
mod tests;
