use super::{Layer, RATE, Stereo};
use crate::control::{Cursor, Param};
use crate::model::Note;
use std::f32::consts::TAU;

mod analog;
mod continuous;
mod kit;
pub(super) use analog::{Scheduler, chorus, chorus_tick};

const DT: f32 = 1. / RATE as f32;

fn variation(seed: u64, note: &Note, start: usize, stable: bool) -> u64 {
    let time = if stable { 0 } else { start as u64 * 128 };
    seed ^ (time + u64::from(note.key))
}

// Kept out of line: when the compiler inlined this into its caller, every
// render got about a tenth slower. The attribute
// changes code layout only, never a sample.
#[inline(never)]
pub(super) fn perform(audio: &mut [Stereo], cc: &[f32], layer: &Layer, beat: f64, seed: u64) {
    let mut cursor = Cursor::new(layer, beat);
    let p = layer.performance.unwrap_or_default();
    if matches!(layer.voice.as_str(), "poly" | "round" | "velvet")
        && (layer.performance.is_some() || analog::HELD.iter().any(|&k| cursor.active(k)))
    {
        return analog::perform(audio, cc, layer, beat, seed, cursor);
    }

    // Snapshot each hit once, even for unsorted scores. Preserve the original
    // summation order, and don't advance an FX-only cursor through the score.
    let mut hits = Vec::new();
    if [
        Param::Strike,
        Param::Damping,
        Param::Noise,
        Param::Body,
        Param::DecayMs,
        Param::TuneSemitones,
    ]
    .iter()
    .any(|&k| cursor.active(k))
    {
        let base = kit::patch(layer);
        hits.resize(layer.notes.len(), base);
        let mut order: Vec<_> = layer.notes.iter().enumerate().collect();
        order.sort_by_key(|(_, n)| (n.beat * beat).round() as usize);
        let mut frame = 0;
        for (index, n) in order {
            while frame <= (n.beat * beat).round() as usize {
                cursor.advance();
                frame += 1;
            }
            let get = |key, fallback| cursor.get(key).map_or(fallback, f64::from);
            hits[index] = crate::model::Drum {
                strike: get(Param::Strike, base.strike),
                damping: get(Param::Damping, base.damping),
                noise: get(Param::Noise, base.noise),
                body: get(Param::Body, base.body),
                decay_ms: get(Param::DecayMs, base.decay_ms),
                tune_semitones: get(Param::TuneSemitones, base.tune_semitones),
            };
        }
    }
    for (index, note) in layer.notes.iter().enumerate() {
        let start = (note.beat * beat).round() as usize;
        let end = ((note.beat + note.len) * beat).round() as usize;
        let seed = variation(seed, note, start, p.stable);
        if let Some(&drum) = hits.get(index) {
            kit::sound(
                &mut audio[start..],
                &cc[start..],
                layer,
                note,
                end - start,
                seed,
                drum,
            );
        } else {
            sound(
                &mut audio[start..],
                &cc[start..],
                layer,
                note,
                end - start,
                seed,
                start,
            );
        }
    }
}

/// One stream per score, before the layer's chorus and effects. Preview
/// clones this state after pre-roll rather than restarting at the loop.
#[derive(Clone)]
pub(super) struct Bed {
    source: continuous::Generator,
    pub(super) end: usize,
}

impl Bed {
    pub(super) fn new(layer: &Layer, frames: usize) -> Option<Self> {
        Some(Self {
            source: continuous::Generator::new(layer.continuous?),
            // Analog layers always have an instrument tail. Let only FX ring there.
            end: frames - super::INSTRUMENT_TAIL_SECONDS * RATE,
        })
    }

    pub(super) fn tick(&mut self, frame: &mut Stereo, i: usize, cursor: &Cursor) {
        if i >= self.end {
            return;
        }
        let x = self.source.filtered(
            cursor.get(Param::NoiseLowpassHz).unwrap_or(0.),
            cursor.get(Param::NoiseHighpassHz).unwrap_or(0.),
            cursor.noise_wet(),
        );
        let fade = smooth(i.min(self.end - 1 - i) as f32 / (0.005 * RATE as f32));
        for channel in frame {
            *channel += x * fade;
        }
    }
}

#[derive(Clone)]
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f32 {
        // SplitMix64; also use it to vary the starting phase of the pad.
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) as i64 >> 40) as f32 / 8388608.
    }
}

#[derive(Default)]
struct Phase(f32);

impl Phase {
    fn step(&mut self, hz: f32) -> f32 {
        self.0 += hz * DT;
        self.0 -= self.0.floor();
        TAU * self.0
    }
}

fn smooth(u: f32) -> f32 {
    let x = u.clamp(0., 1.);
    x * x * (3. - 2. * x)
}

fn decay(t: f32, rate: f32) -> f32 {
    (-rate * t).max(-50.).exp()
}

// Roll the top partials out between 15 and 19 kHz, leaving room for vibrato.
fn bandwidth(hz: f32) -> f32 {
    smooth((19_000. - hz) * 0.00025)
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

pub(super) fn sound(
    audio: &mut [Stereo],
    cc: &[f32],
    layer: &Layer,
    note: &Note,
    gate: usize,
    seed: u64,
    start: usize,
) {
    let voice = layer.voice.as_str();
    if matches!(voice, "poly" | "round" | "velvet") {
        return analog::sound(audio, cc, layer, note, gate, seed, start);
    }
    if matches!(voice, "thump" | "rim" | "tick") {
        return kit::sound(audio, cc, layer, note, gate, seed, kit::patch(layer));
    }
    // Attack, maximum hold, release (seconds), voice calibration.
    let (attack, cap, release, level) = match voice {
        "kick" => (0.001, 0.38, 0.125, 0.84),
        "snare" => (0.0012, 0.36, 0.14, 0.75),
        "hat" => (0.0008, 0.52, 0.055, 0.65),
        "bass" => (0.012, 120., 0.082, 0.48),
        "pad" => (0.33, 120., 1.24, 0.134),
        "lead" => (0.032, 120., 0.32, 0.32),
        "pluck" => (0.002, 1.5, 0.69, 0.44),
        _ => unreachable!("validated voice"),
    };
    let off = gate.min((cap * RATE as f32) as usize);
    let attack = (attack * RATE as f32).min(off as f32).max(1.);
    let release = (release * RATE as f32) as usize;
    let hz = 440. * ((note.key as f32 - 69.) / 12.).exp2();
    let velocity = note.vel as f32 / 127.;
    let amp = level * velocity * (0.8 + 0.2 * velocity);
    let tone = layer.tone as f32;
    let mut noise = Noise(seed);
    let mut phases: [Phase; 4] = std::array::from_fn(|_| {
        if voice == "pad" {
            Phase(noise.next().abs())
        } else {
            Phase::default()
        }
    });
    let lfo = noise.next() * TAU;
    let mut low = 0.;
    let mut high = 0.;
    let mut soft = 0.;
    let weights = std::array::from_fn(|i| {
        let n = (i + 2) as f32;
        bandwidth(hz * n) / n
    });
    let open = gate as f32 * DT;
    for (i, frame) in audio.iter_mut().take(off + release).enumerate() {
        let t = i as f32 * DT;
        let env = smooth(i as f32 / attack) * smooth((off + release - i) as f32 / release as f32);
        let m = cc[i];
        let color = tone * 0.55 + m * 0.35 + velocity * 0.10;
        let [a, b, c, d] = &mut phases;
        let sample = match voice {
            "kick" => {
                let pitch =
                    (hz + 0.8 * hz * decay(t, 36.) + (170. + 1180. * color) * decay(t, 520.))
                        .min(17_000.);
                let p = a.step(pitch);
                let tap = noise.next() * decay(t, 375.) * 0.18 * color;
                let punch =
                    (0.11 + color * 0.17) * bandwidth(pitch * 2.) * (2. * p).sin() * decay(t, 32.);
                [(p.sin() + punch) * decay(t, 7.3 - m) + tap; 2]
            }
            "bass" => {
                let p = a.step(hz * (1. + 0.035 * decay(t, 47.)));
                let edge = color * (0.70 + 0.62 * decay(t, 6.));
                let buzz = (2. * p).sin() * weights[0]
                    + (3. * p).sin() * weights[1]
                    + (4. * p).sin() * weights[2] * 0.66
                    + (5. * p).sin() * weights[3] * 0.86
                    + (7. * p).sin() * weights[5] * 0.46;
                [(p.sin() + edge * buzz) * (0.77 + 0.23 * decay(t, 4.)); 2]
            }
            "hat" => {
                let n = noise.next();
                low += (0.26 + 0.36 * color) * (n - low);
                high += 0.66 * ((n - low) - high);
                soft += 0.73 * (high - soft);
                let metal = (a.step((6.41 * hz).min(14_100.)).sin()
                    + b.step((8.17 * hz).min(16_300.)).sin()
                    + c.step((11.09 * hz).min(17_100.)).sin())
                    * 0.048;
                let rate = 11. + 54. * decay(open, 21.);
                [(soft * (0.98 + color) + metal) * decay(t, rate); 2]
            }
            "snare" => {
                let pitch = hz * (1. + 0.19 * decay(t, 87.));
                let body = a.step(pitch).sin() * decay(t, 26.) * 0.52
                    + b.step((pitch * 1.76).min(17_000.)).sin() * decay(t, 40.) * 0.31;
                let n = noise.next();
                low += 0.14 * (n - low);
                high += (0.26 + 0.59 * color) * (n - low - high);
                soft += 0.65 * (high - soft);
                // Two soft delayed attacks turn the noise burst into a loose clap.
                let snap =
                    |start: f32| smooth((t - start) * 800.) * decay((t - start).max(0.), 102.);
                let rattle = 0.72 * decay(t, 15.) + 0.54 * (snap(0.009) + snap(0.021));
                [body + 1.37 * soft * rattle; 2]
            }
            "pad" => {
                let drift = (t * 2.04 + lfo).sin();
                let spread = 0.0025 + 0.002 * m;
                let slope = 0.33 + 0.59 * color + 0.072 * drift;
                let center = string(a.step(hz * (1. + 0.0009 * drift)), slope, &weights) * 0.57;
                let left = string(b.step(hz * (1. - spread + 0.0007 * drift)), slope, &weights);
                let right = string(
                    c.step(hz * (1. + spread + 0.0007 * (t * 1.32 + lfo).cos())),
                    slope,
                    &weights,
                );
                let swell = 0.77 + 0.30 * m + 0.08 * drift;
                [
                    (center + 0.73 * left) * swell,
                    (center + 0.73 * right) * swell,
                ]
            }
            "lead" => {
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
                low += 0.27 * (noise.next() - low);
                let air = low * (0.031 + 0.17 * decay(t, 30.)) * color;
                let core = p.sin() * 0.76 + reed + air;
                [
                    core + 0.19 * b.step(pitch * 0.996).sin(),
                    core + 0.19 * c.step(pitch * 1.004).sin(),
                ]
            }
            "pluck" => {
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
            _ => unreachable!(),
        };
        for ch in 0..2 {
            frame[ch] += sample[ch] * amp * env;
        }
    }
}
