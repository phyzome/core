//! The noise inside each note, a breath or a hammer beside the oscillators.
use super::{Controls, Noise, RATE, smooth};

// Keeps a note's noise apart from the draws that start its oscillators.
const SEED: u64 = 0x6e6f_6973_6551_7e2b;
// Uniform white at this height is about as loud as a voice's oscillators.
const LOUDNESS: f32 = 1.4;

pub(super) fn stream(seed: u64) -> Noise {
    Noise(seed ^ SEED)
}

impl Controls {
    /// Up over the attack and down to nothing over the decay, `i` frames after
    /// the strike.
    #[inline(never)]
    pub(super) fn hiss(&self, i: usize, noise: &mut Noise) -> f32 {
        let frames = |ms: f64| ms as f32 * RATE as f32 / 1000.;
        let rise = frames(self.p.noise_attack_ms);
        let fall = frames(self.p.noise_decay_ms);
        let left = rise + fall - i as f32;
        if left <= 0. || self.p.noise_level == 0. {
            return 0.;
        }
        let shape = smooth(i as f32 / rise) * smooth(left / fall);
        LOUDNESS * self.p.noise_level as f32 * shape * noise.next()
    }
}
