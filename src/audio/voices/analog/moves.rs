//! What everything that moves a note adds up to: the LFOs, once for the whole
//! layer, and on top of them each note's own envelopes and velocity.
use super::{Controls, Performance, Stereo, lfo};
use crate::audio::effects::pan_gains;
use crate::model::Target;
use std::f32::consts::{FRAC_1_SQRT_2, LOG2_10};

/// Sources add up, and levels multiply.
#[derive(Clone, Copy)]
pub(super) struct Moves {
    /// Both in octaves.
    pub(super) pitch: f32,
    pub(super) cutoff: f32,
    pub(super) width: f32,
    pub(super) index: f32,
    resonance: f32,
    level: f32,
    pan: f32,
}

impl Moves {
    pub(super) const NONE: Self = Self {
        pitch: 0.,
        cutoff: 0.,
        width: 0.,
        index: 0.,
        resonance: 0.,
        level: 1.,
        pan: 0.,
    };

    #[inline(always)]
    pub(super) fn add_lfo(&mut self, target: Target, value: f32, depth: f32) {
        let swing = value * depth;
        match target {
            Target::Pitch => self.pitch += lfo::pitch(swing),
            Target::Filter => self.cutoff += lfo::cutoff(swing),
            // Only ever quieter: 1 at the top, 1 - depth at the bottom.
            Target::Level => self.level *= 1. - depth * (1. - value) * 0.5,
            Target::Pan => self.pan += swing,
            Target::PulseWidth => self.width += swing * 0.45,
        }
    }

    /// The damping once the resonance has moved. It keeps the range of a set
    /// resonance, 0..1, so that nothing rings for ever.
    pub(super) fn damping(&self, damping: f32) -> f32 {
        if self.resonance == 0. {
            return damping;
        }
        (damping - 1.35 * self.resonance).clamp(0.25, 1.6)
    }

    /// What each side of a note is multiplied by, if anything moves it.
    pub(super) fn gains(&self) -> Option<Stereo> {
        if self.pan == 0. {
            return (self.level != 1.).then_some([self.level; 2]);
        }
        // The pan law, made 1 at the centre.
        let sides = pan_gains(f64::from(self.pan.clamp(-1., 1.)));
        Some(sides.map(|gain| self.level * (gain / FRAC_1_SQRT_2)))
    }
}

/// Whether the modulation envelope or velocity moves anything, so that each
/// note has moves of its own.
pub(super) fn routed(p: &Performance) -> bool {
    [
        p.mod_pitch_semitones,
        p.mod_cutoff_octaves,
        p.mod_resonance,
        p.mod_level_db,
        p.mod_fm_index,
        p.vel_cutoff_octaves,
        p.vel_fm_index,
    ]
    .iter()
    .any(|&amount| amount != 0.)
}

impl Controls {
    /// The layer's moves and those of one note, `i` frames after its strike.
    #[inline(never)]
    pub(super) fn note_moves(
        &self,
        i: usize,
        gate: usize,
        tails: [usize; 3],
        velocity: f32,
    ) -> Moves {
        let p = &self.p;
        // Velocity can have a say in how far the envelope reaches.
        let say = p.vel_mod_amount as f32;
        let e = self.contour.at(i, gate, tails[2]) * (1. - say + say * velocity);
        let mut moves = self.moves;
        moves.pitch += p.mod_pitch_semitones as f32 * e / 12.;
        moves.cutoff += p.mod_cutoff_octaves as f32 * e + p.vel_cutoff_octaves as f32 * velocity;
        if p.filter_octaves != 0. {
            moves.cutoff += p.filter_octaves as f32 * self.filter.at(i, gate, tails[1]);
        }
        moves.index += p.mod_fm_index as f32 * e + p.vel_fm_index as f32 * velocity;
        moves.resonance += p.mod_resonance as f32 * e;
        if p.mod_level_db != 0. {
            moves.level *= (p.mod_level_db as f32 * e * (LOG2_10 / 20.)).exp2();
        }
        moves
    }
}
