//! The LFOs: where each stands, its shape and how far it reaches.
use super::{Noise, SLEW, smooth};
use crate::model::Wave;
use std::f32::consts::TAU;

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

    /// So many cycles on, with no jump due.
    pub(super) fn at(cycles: f64) -> Self {
        Self {
            cycle: cycles as u64,
            phase: cycles.fract(),
            since: SLEW,
        }
    }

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

    /// Begins a new cycle here. `Slip` rounds the jump, so none is due here.
    pub(super) fn restart(&mut self, phase: f64) {
        self.cycle = self.cycle.wrapping_add(1);
        self.phase = phase;
        self.since = SLEW;
    }
}

/// An LFO that starts again under notes still ringing: they are led from where
/// it stood to where it begins, in 3 ms.
#[derive(Clone)]
pub(super) struct Slip {
    last: f32,
    from: Option<f32>,
    frames: usize,
}

impl Slip {
    pub(super) const NONE: Self = Self {
        last: 0.,
        from: None,
        frames: SLEW,
    };

    /// Once a frame. Without a note `sounding` there is nothing to lead.
    #[inline(always)]
    pub(super) fn advance(&mut self, restarted: bool, sounding: bool) {
        if restarted {
            self.from = sounding.then_some(self.last);
            self.frames = 0;
        } else if self.from.is_some() {
            self.frames += 1;
            if self.frames >= SLEW {
                self.from = None;
            }
        }
    }

    #[inline(always)]
    pub(super) fn lead(&mut self, value: f32) -> f32 {
        let value = match self.from {
            Some(from) => from + (value - from) * smooth(self.frames as f32 / SLEW as f32),
            None => value,
        };
        self.last = value;
        value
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

/// How far an LFO moves the pitch, and the cutoff, in octaves.
pub(super) fn pitch(value: f32) -> f32 {
    value * 45. / 1200.
}

pub(super) fn cutoff(value: f32) -> f32 {
    value * 1.65
}
