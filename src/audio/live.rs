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
//! with the offline renderer.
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
use super::{Gate, Hold, Stems, Stereo, grid, layer_seed};
use crate::control::{Cursor, Param};
use crate::model::{Duck, Layer, Project};
use crate::switches::Effect;
pub use settings::{Field, Setting};
use std::path::Path;
use std::sync::Arc;

mod settings;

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

fn loaded(layer: &Layer) -> Result<(), String> {
    if layer.clips.iter().any(|c| c.bounds(0.).2 > c.samples.len()) {
        let id = &layer.id;
        return Err(format!("the recordings of layer {id} are not loaded"));
    }
    Ok(())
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

/// Where the filter of the newest sounding note stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Filter {
    /// Its cutoff, with everything that moves it, within the filter's limits.
    pub hz: f32,
    /// How far the LFOs ask to move it, in octaves, before the filter's limits:
    /// near a limit `hz` moves less than this.
    pub lfo_octaves: f32,
}

/// What a layer plays, before its effects.
#[derive(Clone)]
enum Source {
    Held(Box<Scheduler>),
    Struck(Strikes),
    /// The clips of the whole layer, added up. Copies share them.
    Recorded(Arc<[Stereo]>),
    /// The layers inside a group, in the order of the score.
    Group(Vec<LayerVoice>),
}

/// How another layer holds this one down.
#[derive(Clone)]
enum Ducking {
    /// While they sound: the triggers, played along unheard.
    Gated(Gate, Vec<LayerVoice>),
    /// For a while from each of these frames, by the trigger in that place.
    Timed(Hold, Arc<[(usize, u8)]>, Vec<Trigger>),
}

/// A trigger that is known by its notes alone.
#[derive(Clone)]
struct Trigger {
    id: String,
    muted: bool,
    /// At no gain, and the score does not move it.
    quiet: bool,
    moved: bool,
}

fn open(keys: &[Trigger]) -> impl Fn(u8) -> bool {
    |key| !keys[key as usize].muted && !keys[key as usize].quiet
}

impl Ducking {
    fn follow(&mut self, d: &Duck, started: bool) {
        match self {
            Self::Gated(gate, _) => gate.follow(d),
            Self::Timed(hold, strikes, keys) => {
                let ms = d.length_ms.unwrap_or_default();
                if started {
                    hold.follow(ms, d);
                } else {
                    *hold = Hold::new(strikes, open(keys), ms, d);
                }
            }
        }
    }
}

/// One layer of a score, prepared once and then produced in blocks.
///
/// **Experimental**: see the module documentation.
///
/// The samples [`Self::process`] writes are the layer's own, after this layer's
/// effects and its ducking, before any mixing, before the common trim and before rounding to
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
    curve: Arc<[f32]>,
    /// The scheduler's own control cursor.
    cursor: Cursor,
    source: Source,
    /// The low part of recordings and groups, for their `tone`.
    low: Stereo,
    ducking: Option<Ducking>,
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
    muted: bool,
    /// On the way to being muted, or back: 1 is all of it.
    level: f32,
}

impl Clone for LayerVoice {
    /// With the original's room for every note: a copy has none to spare, and
    /// [`LayerVoice::process`] must not allocate.
    fn clone(&self) -> Self {
        let mut source = self.source.clone();
        match &mut source {
            Source::Held(s) => s.reserve(self.layer.notes.len()),
            Source::Struck(s) => s.reserve(self.layer.notes.len()),
            Source::Recorded(_) | Source::Group(_) => (),
        }
        Self {
            layer: self.layer.clone(),
            frames: self.frames,
            curve: self.curve.clone(),
            cursor: self.cursor.clone(),
            source,
            low: self.low,
            ducking: self.ducking.clone(),
            bed: self.bed.clone(),
            chorus: self.chorus.clone(),
            chorus_open: self.chorus_open,
            finish_cursor: self.finish_cursor.clone(),
            finish: self.finish.clone(),
            off: self.off.clone(),
            muted: self.muted,
            level: self.level,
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
    /// - a layer that plays through a group: prepare the group, which has it
    ///   inside (see [`Self::set_in`]);
    /// - a layer that is muted or has nothing to play (one at zero gain is
    ///   taken, since a hand can turn it up);
    /// - recordings that are not loaded (see [`load_recordings`]);
    /// - voice processing, also on a layer inside the group or on a trigger.
    ///
    /// A refusal is a plain sentence, suitable to show a person.
    pub fn prepare(project: &Project, layer_id: &str) -> Result<Self, String> {
        project.validate()?;
        let (beat, frames) = grid(project);
        // The renderer maps a variable tempo before it renders; do the same, and
        // read the layer out of the mapped score, not the original.
        let scheduled = project.scheduled();
        let make = Preparation {
            written: project,
            scheduled: &scheduled,
            beat,
            frames,
        };
        let layer = make.find(layer_id)?;
        if let Some(group) = &layer.group {
            return Err(format!("layer {layer_id} plays through the group {group}"));
        }
        if super::idle(layer) {
            return Err(format!("layer {layer_id} makes no sound"));
        }
        make.ducked(layer)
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

    /// The ids of every part in this voice, each at the number that
    /// [`Self::set_in`] knows it by: this layer is 0, then come those inside it
    /// if it is a group, and what ducks any of them. A layer that is in here more
    /// than once has several numbers: turn them all. The numbers stay the same
    /// for the life of the voice and of its copies. Allocates nothing.
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        (0..).map_while(|index| Some(self.part(&mut { index }, true)?.0))
    }

    /// Whether the part with this number is heard in this voice. If not, it is
    /// only what ducks another, or inside of that. A layer can be in one voice as
    /// both: to silence it and leave the ducking as it is, mute the heard one.
    /// Of a number there is not, `false`. Allocates nothing.
    pub fn is_heard(&self, part: usize) -> bool {
        self.part(&mut { part }, true)
            .is_some_and(|(_, heard)| heard)
    }

    fn part(&self, left: &mut usize, heard: bool) -> Option<(&str, bool)> {
        if *left == 0 {
            return Some((&self.layer.id, heard));
        }
        *left -= 1;
        if let Source::Group(layers) = &self.source
            && let Some(part) = layers.iter().find_map(|v| v.part(left, heard))
        {
            return Some(part);
        }
        match &self.ducking {
            Some(Ducking::Gated(_, keys)) => keys.iter().find_map(|v| v.part(left, false)),
            Some(Ducking::Timed(.., keys)) => {
                let key = keys.get(*left);
                *left = left.saturating_sub(keys.len());
                key.map(|key| (key.id.as_str(), false))
            }
            None => None,
        }
    }

    /// Calls `change` for the part with this number: with its voice, or with the
    /// voice it ducks and its place among the triggers there.
    fn reach(
        &mut self,
        left: &mut usize,
        change: &mut impl FnMut(&mut LayerVoice, Option<usize>),
    ) -> bool {
        if *left == 0 {
            change(self, None);
            return true;
        }
        *left -= 1;
        if let Source::Group(layers) = &mut self.source
            && layers.iter_mut().any(|v| v.reach(left, change))
        {
            return true;
        }
        let keys = match &mut self.ducking {
            Some(Ducking::Gated(_, keys)) => return keys.iter_mut().any(|v| v.reach(left, change)),
            Some(Ducking::Timed(.., keys)) => keys.len(),
            None => 0,
        };
        if *left < keys {
            change(self, Some(*left));
            return true;
        }
        *left -= keys;
        false
    }

    /// Changes a trigger that is known by its notes alone.
    fn retrigger(&mut self, place: usize, change: impl FnOnce(&mut Trigger)) {
        if let (Some(ducking), Some(d)) = (&mut self.ducking, &self.layer.duck) {
            if let Ducking::Timed(.., keys) = ducking {
                change(&mut keys[place]);
            }
            if self.at == 0 {
                ducking.follow(d, false);
            }
        }
    }

    /// [`Self::set`] for the part with this number in [`Self::parts`]. What a
    /// turned layer ducks follows it at once. A number there is not is ignored.
    pub fn set_in(&mut self, part: usize, setting: Setting, value: f32) {
        self.reach(&mut { part }, &mut |voice, key| match key {
            None => voice.set(setting, value),
            // All that its notes do not say is whether it is heard.
            Some(place) => {
                if setting == Setting::Lane(Param::Gain) && value.is_finite() {
                    voice.retrigger(place, |key| key.quiet = !key.moved && value <= 0.);
                }
            }
        });
    }

    /// [`Self::shift`] for the part with this number, in the same way.
    pub fn shift_in(&mut self, part: usize, param: Param, by: f32, times: bool) {
        self.reach(&mut { part }, &mut |voice, key| {
            if key.is_none() {
                voice.shift(param, by, times);
            }
        });
    }

    /// Mutes the part with this number, or lets it be heard again, over 10 ms.
    /// It plays on unheard. A layer muted as a trigger ducks nothing, as in a
    /// render of a score that mutes it; muted only where it is heard, it still
    /// does. A layer that the score itself mutes is not in here and has no
    /// number. Allocates nothing.
    pub fn mute_in(&mut self, part: usize, muted: bool) {
        self.reach(&mut { part }, &mut |voice, key| match key {
            None => {
                voice.muted = muted;
                if voice.at == 0 {
                    voice.level = if muted { 0. } else { 1. };
                }
            }
            Some(place) => voice.retrigger(place, |key| key.muted = muted),
        });
    }

    /// Changes a setting from the next frame on, notes already sounding
    /// included; a drum takes its own from the next hit on, as it does from a
    /// lane. A control the score itself moves is left alone (see
    /// [`Self::shift`]), and so is one of an effect that the score has switched
    /// off, and one the voice does not have. Echo, room and chorus can be turned
    /// when the score has them, not put in.
    /// The caller eases: a large step in one call can be heard as a click. A
    /// release is for notes that have not been let go yet.
    ///
    /// What is heard after a change is not, sample for sample, the edited score:
    /// the oscillators, the filter and the LFO carry on from where they are.
    ///
    /// Values outside the score's own range are brought into it; one that is not
    /// a number, or is infinite, is ignored. Allocates nothing and cannot block.
    pub fn set(&mut self, setting: Setting, value: f32) {
        let layer = &mut self.layer;
        let off = setting.effect().is_some_and(|e| self.off.contains(&e));
        let paced = setting == Setting::Lane(Param::LfoSyncBeats) && self.cursor.paced();
        let moved = setting.is_moved(layer) && !paced;
        if !value.is_finite() || off || !setting.fits(layer) || moved {
            return;
        }
        let (min, max) = setting.limits();
        let value = value.clamp(min as f32, max as f32);
        let held = matches!(self.source, Source::Held(_));
        match setting {
            Setting::Field(Field::Space) => self.raise_space(value),
            Setting::Field(Field::BassMonoHz) => self.finish.set_bass_mono(value.into()),
            _ if setting.effect() == Some(Effect::Duck) => {
                setting.put(layer, value.into());
                if let (Some(ducking), Some(d)) = (&mut self.ducking, &layer.duck) {
                    ducking.follow(d, self.at > 0);
                }
            }
            Setting::Lane(param) if Cursor::effect(param) => {
                self.finish_cursor.hold(param, value);
                self.finish.wake(param, self.at > 0);
            }
            // What a synth reads in every frame, or takes from a lane alone.
            Setting::Lane(param)
                if held && !matches!(param, Param::PulseWidth | Param::Thickness | Param::Pwm) =>
            {
                if let Source::Held(s) = &mut self.source
                    && param == Param::LfoDepth
                    && value > 0.
                {
                    s.wake_lfo();
                }
                self.cursor.hold(param, value);
            }
            _ => {
                // One amount with two names: the one turned last is heard, unless
                // the score has a line for the other.
                if setting == Setting::Field(Field::FmIndex) && !setting.gives_way(layer) {
                    self.cursor.free(Param::FmIndex);
                }
                setting.put(layer, value.into());
                match &mut self.source {
                    Source::Held(s) => s.follow(layer, self.at),
                    Source::Struck(s) => s.follow(layer),
                    // The rest read the layer in every frame.
                    Source::Recorded(_) | Source::Group(_) => (),
                }
            }
        }
    }

    /// Shifts a control that the score moves, from the next frame on: adds `by`
    /// to what the score says, or with `times` multiplies it, within the control's
    /// limits, and before a line is smoothed. 0, or 1 with `times`, is the score
    /// again. It is the score with every point shifted so, except between two
    /// points where one meets a limit, or where `by` is added on a log scale.
    ///
    /// A line with one point is shifted too if the setting has a field, over which
    /// the line wins. Does nothing to any other control that stays put: that one
    /// is [`Self::set`]. The caller eases here too. Allocates nothing and cannot
    /// block.
    pub fn shift(&mut self, param: Param, by: f32, times: bool) {
        if by.is_finite() {
            self.cursor.shift(param, by, times);
            self.finish_cursor.shift(param, by, times);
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
        let Source::Held(scheduler) = &self.source else {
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
        out[..n].iter_mut().for_each(|frame| *frame = self.tick());
        n
    }

    fn tick(&mut self) -> Stereo {
        let now = self.at;
        self.at += 1;
        // The renderer starts from a zeroed layer buffer and adds into it.
        let mut frame = [0.; 2];
        self.cursor.advance();
        let cc = self.curve[now];
        match &mut self.source {
            Source::Held(s) => s.tick(&mut frame, now, cc, &self.layer, &self.cursor, 0.),
            Source::Struck(s) => s.tick(&mut frame, now, cc, &self.layer, &self.cursor),
            Source::Recorded(clips) => {
                frame = clips[now];
                super::tilt_frame(&mut frame, &self.layer, cc, &mut self.low);
            }
            Source::Group(layers) => {
                for layer in layers {
                    let x = layer.tick();
                    frame = [frame[0] + x[0], frame[1] + x[1]];
                }
                super::tilt_frame(&mut frame, &self.layer, cc, &mut self.low);
            }
        }
        if let Some(bed) = &mut self.bed {
            bed.tick(&mut frame, now, &self.cursor);
        }
        if let Some(line) = &mut self.chorus {
            if self.layer.space > 0. {
                let mut amount = self.layer.space as f32;
                if self.chorus_open < 1. {
                    amount *= open_gently(&mut self.chorus_open);
                }
                chorus_tick(line, &mut frame, now, amount);
            } else {
                // It listens on, so that it can be raised under a note.
                line[now % 1024] = frame;
            }
        }
        self.finish_cursor.advance();
        self.finish
            .tick(&mut frame, now, &self.layer, &self.finish_cursor);
        if let Some(ducking) = &mut self.ducking {
            let gain = match ducking {
                Ducking::Timed(hold, strikes, keys) => hold.tick(strikes, open(keys), now),
                Ducking::Gated(gate, keys) => gate.tick(keys.iter_mut().fold(0., |top, key| {
                    let x = key.tick();
                    top.max(x[0].abs()).max(x[1].abs())
                })),
            };
            frame = frame.map(|x| x * gain);
        }
        if self.muted || self.level < 1. {
            let step = if self.muted { -1. / 480. } else { 1. / 480. };
            self.level = (self.level + step).clamp(0., 1.);
            let gain = self.level * self.level * (3. - 2. * self.level);
            frame = frame.map(|x| x * gain);
        }
        frame
    }
}

/// What every voice of one score is made from.
struct Preparation<'a> {
    written: &'a Project,
    scheduled: &'a Project,
    beat: f64,
    frames: usize,
}

impl Preparation<'_> {
    fn find(&self, id: &str) -> Result<&Layer, String> {
        let found = self.scheduled.layers.iter().find(|l| l.id == id);
        found.ok_or_else(|| format!("no layer with id {id}"))
    }

    /// A layer as the mix, or its group, hears it.
    fn ducked(&self, layer: &Layer) -> Result<LayerVoice, String> {
        let mut voice = self.voice(layer)?;
        let Some(d) = &layer.duck else {
            return Ok(voice);
        };
        let mut keys: Vec<&Layer> = d
            .triggers()
            .map(|id| self.find(id))
            .collect::<Result<_, _>>()?;
        keys.retain(|k| !super::idle(k));
        voice.ducking = Some(if let Some(ms) = d.length_ms {
            let strikes = super::strikes(&keys, self.beat, |_| true);
            let trigger = |key: &&Layer| {
                let moved = Cursor::new(key, self.beat).active(Param::Gain);
                Trigger {
                    id: key.id.clone(),
                    muted: false,
                    quiet: key.gain == 0. && !moved,
                    moved,
                }
            };
            let keys: Vec<_> = keys.iter().map(trigger).collect();
            let hold = Hold::new(&strikes, open(&keys), ms, d);
            Ducking::Timed(hold, strikes.into(), keys)
        } else {
            // A trigger is heard before its own duck, and without its group.
            let keys = keys.iter().map(|k| self.voice(k));
            let keys = keys.collect::<Result<_, _>>()?;
            Ducking::Gated(Gate::new(d), keys)
        });
        Ok(voice)
    }

    /// A layer before its own duck.
    fn voice(&self, layer: &Layer) -> Result<LayerVoice, String> {
        let (beat, frames, id) = (self.beat, self.frames, &layer.id);
        // The de-esser and the limiter read a whole buffer, so they cannot be
        // produced a block at a time.
        if layer.voice_processing.is_some() {
            return Err(format!("layer {id} has voice processing"));
        }
        loaded(layer)?;
        let written = self.written.layers.iter().find(|l| l.id == *id);
        let off = written.map_or_else(Vec::new, |l| l.off.clone());
        let seed = layer_seed(layer, self.scheduled.seed);
        let source = match layer.voice.as_str() {
            "round" | "poly" | "velvet" => {
                Source::Held(Box::new(Scheduler::new(layer, beat, seed)))
            }
            "audio" => {
                let mut audio = vec![[0.; 2]; frames];
                super::recordings(&mut audio, layer, beat);
                Source::Recorded(audio.into())
            }
            "group" => {
                let inside = self
                    .scheduled
                    .layers
                    .iter()
                    .filter(|l| l.group.as_ref() == Some(id) && !super::idle(l));
                Source::Group(inside.map(|l| self.ducked(l)).collect::<Result<_, _>>()?)
            }
            _ => Source::Struck(Strikes::new(layer, beat, seed)),
        };
        // Each follows what its stage reads, as in a render.
        let mut cursor = Cursor::new(layer, beat).follow_only(|p| !Cursor::effect(p));
        if let Some(written) = written
            && matches!(source, Source::Held(_))
            && let Some(pace) = self.written.lfo_pace(written)
        {
            let sync = Setting::Lane(Param::LfoSyncBeats);
            let has = cursor.active(Param::LfoSyncBeats);
            let line = has && sync.is_moved(written);
            let held = sync.read(written).filter(|_| has);
            cursor.keep_pace(&pace, beat, held, line);
        }
        let finish_cursor = Cursor::new(layer, beat).follow_only(Cursor::effect);
        // The effects stage is given the layer's true total length, never a
        // block length: its ending depends on it.
        let mut finish = Finish::new(layer, beat, &finish_cursor, frames);
        finish.spare_space(beat, super::tail_seconds(self.written) > 0);
        Ok(LayerVoice {
            layer: layer.clone(),
            frames,
            curve: super::automation(layer, frames, beat).into(),
            cursor,
            source,
            low: [0.; 2],
            ducking: None,
            bed: Bed::new(layer, frames),
            chorus: (layer.voice == "poly").then(|| Box::new([[0.; 2]; 1024])),
            chorus_open: 1.,
            finish_cursor,
            finish,
            at: 0,
            off,
            muted: false,
            level: 1.,
        })
    }
}

#[cfg(test)]
mod tests;
