use super::{Layer, RATE, Stereo};
use crate::control::{Cursor, Param};
use crate::model::Note;
use std::f32::consts::TAU;

mod analog;
mod classic;
mod continuous;
mod kit;
mod strikes;
pub(super) use analog::{Scheduler, chorus, chorus_tick, needs_scheduler};
pub(super) use strikes::Strikes;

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
    let mut cursor = Cursor::new(layer, beat).follow_only(|p| !Cursor::effect(p));
    let p = layer.performance.unwrap_or_default();
    if needs_scheduler(layer) {
        return analog::perform(audio, cc, layer, beat, seed, cursor);
    }

    // Snapshot each hit once, even for unsorted scores. Preserve the original
    // summation order, and don't advance an FX-only cursor through the score.
    let mut hits = Vec::new();
    if kit::moved(&cursor) {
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
            hits[index] = kit::struck(base, &cursor);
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
            cursor.get(Param::NoiseResonance).unwrap_or(0.),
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

#[derive(Default, Clone)]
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
    classic::sound(audio, cc, layer, note, gate, seed);
}
