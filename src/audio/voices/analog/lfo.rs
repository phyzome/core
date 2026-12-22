//! The LFOs: where each stands, its shape, and what all movement adds up to.
use super::{Noise, SLEW, Stereo, smooth};
use crate::audio::effects::pan_gains;
use crate::model::{Target, Wave};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

/// Where an LFO is: whole cycles since the song began, how far into this one,
/// and the frames since it last passed a half cycle, where a shape may jump.
/// They are counted, so a rate that moves can't replay a jump or shorten it.
#[derive(Clone)]
pub(super) struct Clock {
    cycle: u64,
    phase: f64,
    since: usize,
}

impl Clock {
    /// The end of the cycle before the first, which so begins like any other.
    pub(super) const START: Self = Self {
        cycle: u64::MAX,
        phase: 1.,
        since: 0,
    };

    /// Once a frame, in rests too.
    pub(super) fn follow(&mut self, phase: f64) {
        let wrapped = phase < self.phase;
        let halfway = self.phase < 0.5 && phase >= 0.5;
        self.cycle = self.cycle.wrapping_add(u64::from(wrapped));
        self.since = if wrapped || halfway {
            0
        } else {
            self.since + 1
        };
        self.phase = phase;
    }
}

// Each LFO of a layer draws its own levels, apart from the notes' draws.
const SEEDS: [u64; 2] = [0x6c66_6f31_9d2c_5681, 0x6c66_6f32_43a9_b5f7];

// The random level of one cycle, evenly over -1..1.
fn level(seed: u64, cycle: u64) -> f32 {
    Noise(seed.wrapping_add(cycle.wrapping_mul(0x9e37_79b9_7f4a_7c15))).next()
}

/// The two shapes that need no more than a phase, -1..1.
#[inline(always)]
pub(super) fn turning(shape: Wave, p: f32) -> f32 {
    if shape == Wave::Triangle {
        1. - 4. * (p - 0.5).abs()
    } else {
        (TAU * p).sin()
    }
}

/// Any shape, -1..1. `which` LFO of the layer this is decides its levels.
pub(super) fn value(shape: Wave, clock: &Clock, seed: u64, which: usize) -> f32 {
    let p = clock.phase as f32;
    let level = |cycle| level(seed ^ SEEDS[which], cycle);
    // A jump takes 3 ms at any rate, so that level and filter don't click.
    let jump = |from: f32, to: f32| from + (to - from) * smooth(clock.since as f32 / SLEW as f32);
    let first_half = clock.phase < 0.5;
    match shape {
        Wave::Sine | Wave::Triangle => turning(shape, p),
        Wave::Square if first_half => jump(-1., 1.),
        Wave::Square => jump(1., -1.),
        Wave::SampleHold if first_half => {
            jump(level(clock.cycle.wrapping_sub(1)), level(clock.cycle))
        }
        Wave::SampleHold => level(clock.cycle),
        Wave::SmoothRandom => {
            let from = level(clock.cycle);
            from + (level(clock.cycle + 1) - from) * smooth(p)
        }
    }
}

/// What every source together asks of each target: sources add up, and
/// levels multiply.
pub(super) struct Moves {
    pub(super) pitch: f32,
    pub(super) filter: f32,
    pub(super) width: f32,
    level: f32,
    pan: f32,
}

impl Moves {
    pub(super) const NONE: Self = Self {
        pitch: 0.,
        filter: 0.,
        width: 0.,
        level: 1.,
        pan: 0.,
    };

    #[inline(always)]
    pub(super) fn add(&mut self, target: Target, value: f32, depth: f32) {
        let swing = value * depth;
        match target {
            Target::Pitch => self.pitch += swing,
            Target::Filter => self.filter += swing,
            // Only ever quieter: 1 at the top, 1 - depth at the bottom.
            Target::Level => self.level *= 1. - depth * (1. - value) * 0.5,
            Target::Pan => self.pan += swing,
            Target::PulseWidth => self.width += swing * 0.45,
        }
    }

    /// What each side of a note is multiplied by, if anything moves it.
    pub(super) fn gains(&self) -> Option<Stereo> {
        (self.level != 1. || self.pan != 0.).then(|| {
            // The pan law, made 1 at the centre.
            pan_gains(f64::from(self.pan.clamp(-1., 1.)))
                .map(|gain| self.level * (gain / FRAC_1_SQRT_2))
        })
    }
}

/// The ratio of frequency for an LFO on pitch, and on the filter.
pub(super) fn cents(value: f32) -> f32 {
    (value * 45. / 1200.).exp2()
}

pub(super) fn octaves(value: f32) -> f32 {
    (value * 1.65).exp2()
}
