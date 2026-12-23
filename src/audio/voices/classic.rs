//! The seven original voices, one note at a time.
use super::{DT, Layer, Noise, Note, Phase, RATE, Stereo, bandwidth, decay, smooth};
use std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Kick,
    Snare,
    Hat,
    Bass,
    Pad,
    Lead,
    Pluck,
}

// Sine recurrence for a gently tilted eight-partial string oscillator.
fn string(phase: f32, slope: f32, weights: &[f32; 7]) -> f32 {
    let (mut current, cos) = phase.sin_cos();
    let mut previous = 0.;
    let mut result = current;
    let mut level = slope;
    for &weight in weights {
        let next = 2. * cos * current - previous;
        result += next * level * weight;
        level *= slope;
        previous = current;
        current = next;
    }
    result
}

/// One strike and all that carries over from frame to frame.
#[derive(Clone)]
pub(super) struct Voice {
    kind: Kind,
    attack: f32,
    release: usize,
    /// The frame its release ends at.
    pub(super) stop: usize,
    hz: f32,
    velocity: f32,
    amp: f32,
    noise: Noise,
    phases: [Phase; 4],
    lfo: f32,
    low: f32,
    high: f32,
    soft: f32,
    weights: [f32; 7],
    open: f32,
}

impl Voice {
    pub(super) fn new(voice: &str, note: &Note, gate: usize, seed: u64) -> Self {
        // Attack, maximum hold, release (seconds), voice calibration.
        let (kind, attack, cap, release, level) = match voice {
            "kick" => (Kind::Kick, 0.001, 0.38, 0.125, 0.84),
            "snare" => (Kind::Snare, 0.0012, 0.36, 0.14, 0.75),
            "hat" => (Kind::Hat, 0.0008, 0.52, 0.055, 0.65),
            "bass" => (Kind::Bass, 0.012, 120., 0.082, 0.48),
            "pad" => (Kind::Pad, 0.33, 120., 1.24, 0.134),
            "lead" => (Kind::Lead, 0.032, 120., 0.32, 0.32),
            "pluck" => (Kind::Pluck, 0.002, 1.5, 0.69, 0.44),
            _ => unreachable!("validated voice"),
        };
        let off = gate.min((cap * RATE as f32) as usize);
        let release = (release * RATE as f32) as usize;
        let hz = 440. * ((note.key as f32 - 69.) / 12.).exp2();
        let velocity = note.vel as f32 / 127.;
        let mut noise = Noise(seed);
        let phases = std::array::from_fn(|_| {
            if kind == Kind::Pad {
                Phase(noise.next().abs())
            } else {
                Phase::default()
            }
        });
        Self {
            kind,
            attack: (attack * RATE as f32).min(off as f32).max(1.),
            release,
            stop: off + release,
            hz,
            velocity,
            amp: level * velocity * (0.8 + 0.2 * velocity),
            phases,
            lfo: noise.next() * TAU,
            noise,
            low: 0.,
            high: 0.,
            soft: 0.,
            weights: std::array::from_fn(|i| {
                let n = (i + 2) as f32;
                bandwidth(hz * n) / n
            }),
            open: gate as f32 * DT,
        }
    }

    /// Adds frame `i` of the note, before `stop`.
    #[inline(always)]
    pub(super) fn tick(&mut self, frame: &mut Stereo, i: usize, m: f32, tone: f32) {
        let Self {
            hz,
            velocity,
            lfo,
            open,
            ..
        } = *self;
        let (weights, noise) = (&self.weights, &mut self.noise);
        let (low, high, soft) = (&mut self.low, &mut self.high, &mut self.soft);
        let t = i as f32 * DT;
        let env =
            smooth(i as f32 / self.attack) * smooth((self.stop - i) as f32 / self.release as f32);
        let color = tone * 0.55 + m * 0.35 + velocity * 0.10;
        let [a, b, c, d] = &mut self.phases;
        let sample = match self.kind {
            Kind::Kick => {
                let pitch =
                    (hz + 0.8 * hz * decay(t, 36.) + (170. + 1180. * color) * decay(t, 520.))
                        .min(17_000.);
                let p = a.step(pitch);
                let tap = noise.next() * decay(t, 375.) * 0.18 * color;
                let punch =
                    (0.11 + color * 0.17) * bandwidth(pitch * 2.) * (2. * p).sin() * decay(t, 32.);
                [(p.sin() + punch) * decay(t, 7.3 - m) + tap; 2]
            }
            Kind::Bass => {
                let p = a.step(hz * (1. + 0.035 * decay(t, 47.)));
                let edge = color * (0.70 + 0.62 * decay(t, 6.));
                let buzz = (2. * p).sin() * weights[0]
                    + (3. * p).sin() * weights[1]
                    + (4. * p).sin() * weights[2] * 0.66
                    + (5. * p).sin() * weights[3] * 0.86
                    + (7. * p).sin() * weights[5] * 0.46;
                [(p.sin() + edge * buzz) * (0.77 + 0.23 * decay(t, 4.)); 2]
            }
            Kind::Hat => {
                let n = noise.next();
                *low += (0.26 + 0.36 * color) * (n - *low);
                *high += 0.66 * ((n - *low) - *high);
                *soft += 0.73 * (*high - *soft);
                let metal = (a.step((6.41 * hz).min(14_100.)).sin()
                    + b.step((8.17 * hz).min(16_300.)).sin()
                    + c.step((11.09 * hz).min(17_100.)).sin())
                    * 0.048;
                let rate = 11. + 54. * decay(open, 21.);
                [(*soft * (0.98 + color) + metal) * decay(t, rate); 2]
            }
            Kind::Snare => {
                let pitch = hz * (1. + 0.19 * decay(t, 87.));
                let body = a.step(pitch).sin() * decay(t, 26.) * 0.52
                    + b.step((pitch * 1.76).min(17_000.)).sin() * decay(t, 40.) * 0.31;
                let n = noise.next();
                *low += 0.14 * (n - *low);
                *high += (0.26 + 0.59 * color) * (n - *low - *high);
                *soft += 0.65 * (*high - *soft);
                // Two soft delayed attacks turn the noise burst into a loose clap.
                let snap =
                    |start: f32| smooth((t - start) * 800.) * decay((t - start).max(0.), 102.);
                let rattle = 0.72 * decay(t, 15.) + 0.54 * (snap(0.009) + snap(0.021));
                [body + 1.37 * *soft * rattle; 2]
            }
            Kind::Pad => {
                let drift = (t * 2.04 + lfo).sin();
                let spread = 0.0025 + 0.002 * m;
                let slope = 0.33 + 0.59 * color + 0.072 * drift;
                let center = string(a.step(hz * (1. + 0.0009 * drift)), slope, weights) * 0.57;
                let left = string(b.step(hz * (1. - spread + 0.0007 * drift)), slope, weights);
                let right = string(
                    c.step(hz * (1. + spread + 0.0007 * (t * 1.32 + lfo).cos())),
                    slope,
                    weights,
                );
                let swell = 0.77 + 0.30 * m + 0.08 * drift;
                [
                    (center + 0.73 * left) * swell,
                    (center + 0.73 * right) * swell,
                ]
            }
            Kind::Lead => {
                let vibrato = (t * TAU * 4.85 + lfo).sin() * (0.001 + 0.005 * m) * smooth(t * 3.);
                let pitch = hz * (1. + vibrato - 0.017 * decay(t, 33.));
                let p = a.step(pitch);
                let reed = color
                    * (0.78 + 0.32 * decay(t, 5.))
                    * (weights[0] * (2. * p).sin() * 1.03
                        + weights[1] * (3. * p).sin() * 1.66
                        + weights[2] * (4. * p).sin() * 0.51
                        + weights[3] * (5. * p).sin() * 1.30
                        + weights[5] * (7. * p).sin() * 0.76);
                *low += 0.27 * (noise.next() - *low);
                let air = *low * (0.031 + 0.17 * decay(t, 30.)) * color;
                let core = p.sin() * 0.76 + reed + air;
                [
                    core + 0.19 * b.step(pitch * 0.996).sin(),
                    core + 0.19 * c.step(pitch * 1.004).sin(),
                ]
            }
            Kind::Pluck => {
                let bell = a.step(hz).sin() * decay(t, 5.3)
                    + color
                        * (0.64 * b.step(hz * 2.006).sin() * bandwidth(hz * 2.006) * decay(t, 8.)
                            + 0.40
                                * c.step(hz * 3.013).sin()
                                * bandwidth(hz * 3.013)
                                * decay(t, 12.)
                            + 0.46
                                * d.step(hz * 5.41).sin()
                                * bandwidth(hz * 5.41)
                                * decay(t, 18.));
                [bell; 2]
            }
        };
        for ch in 0..2 {
            frame[ch] += sample[ch] * self.amp * env;
        }
    }
}

pub(super) fn sound(
    audio: &mut [Stereo],
    cc: &[f32],
    layer: &Layer,
    note: &Note,
    gate: usize,
    seed: u64,
) {
    let mut voice = Voice::new(&layer.voice, note, gate, seed);
    let tone = layer.tone as f32;
    for (i, frame) in audio.iter_mut().take(voice.stop).enumerate() {
        voice.tick(frame, i, cc[i], tone);
    }
}
