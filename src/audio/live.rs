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
//! layers, duck, apply the common trim or write a file. Those stay with the
//! caller or with the offline renderer.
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

use super::effects::Finish;
use super::voices::Scheduler;
use super::{grid, layer_seed};
use crate::control::Cursor;
use crate::model::{Layer, Project};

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
/// This always drives the frame-by-frame note scheduler. The offline renderer
/// uses that scheduler only when a layer carries a performance block or a lane
/// or gesture on one of the parameters held across a note; otherwise — plain
/// notes, or a lane on a mixing parameter such as `gain` — it renders each note
/// into the layer's buffer in one piece instead. The two agree sample for
/// sample on every fixture tested here: plain notes, a performance block, a
/// lane the renderer schedules and a lane it does not, two voices, held and
/// overlapping notes, rests and the tail. That is a measurement on those
/// fixtures, not a proof for every score. Treat a difference as a bug in this
/// module, and compare against the renderer when in doubt.
pub struct LayerVoice {
    layer: Layer,
    frames: usize,
    /// This layer's automation curve for the whole length, read per frame.
    curve: Vec<f32>,
    /// The scheduler's own control cursor.
    cursor: Cursor,
    scheduler: Scheduler,
    /// The effects stage's control cursor, which the renderer keeps separate.
    finish_cursor: Cursor,
    finish: Finish,
    /// The next absolute frame, counted from the layer's start. Never reset.
    at: usize,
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
    /// - a voice other than `round` or `velvet`;
    /// - a layer that makes no sound at all (muted, empty, or at zero gain);
    /// - audio clips, a continuous bed, ducking by another layer, or voice
    ///   processing.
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

        if layer.voice != "round" && layer.voice != "velvet" {
            return Err(format!(
                "live block playing covers the round and velvet voices so far, not {}",
                layer.voice
            ));
        }
        if super::silent(layer, beat) {
            return Err(format!("layer {layer_id} makes no sound"));
        }
        if !layer.clips.is_empty() {
            return Err(format!("layer {layer_id} has audio clips"));
        }
        if layer.continuous.is_some() {
            return Err(format!("layer {layer_id} has a continuous bed"));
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

        let seed = layer_seed(layer, scheduled.seed);
        let curve = super::automation(layer, frames, beat);
        let cursor = Cursor::new(layer, beat);
        let scheduler = Scheduler::new(layer, beat, seed);
        let finish_cursor = Cursor::new(layer, beat);
        // The effects stage is given the layer's true total length, never a
        // block length: its ending depends on it.
        let finish = Finish::new(layer, beat, &finish_cursor, frames);
        Ok(LayerVoice {
            layer: layer.clone(),
            frames,
            curve,
            cursor,
            scheduler,
            finish_cursor,
            finish,
            at: 0,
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
            self.scheduler
                .tick(frame, now, self.curve[now], &self.layer, &self.cursor, 0.);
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
